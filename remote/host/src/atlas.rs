use std::borrow::Cow;
use std::collections::BTreeMap;

use fk_remote_protocol::{TextureKind, Tile, encode_remove_tile, encode_tile};
use gpui::{
    AtlasBackend, AtlasInvalidationFlag, AtlasKey, AtlasState, AtlasTextureId, AtlasTextureKind,
    AtlasTile, Bounds, DevicePixels, PlatformAtlas, Point, Size, TileId,
};

struct StoredTile {
    kind: TextureKind,
    is_image: bool,
    size: Size<DevicePixels>,
    bytes: Vec<u8>,
}

impl StoredTile {
    fn message(&self, id: u32) -> Vec<u8> {
        encode_tile(&Tile {
            id,
            kind: self.kind,
            is_image: self.is_image,
            width: self.size.width.0,
            height: self.size.height.0,
            pixels: &self.bytes,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AtlasEvent {
    Added(u32),
    Removed(u32),
}

#[derive(Default)]
struct Backend {
    next: u32,
    tiles: BTreeMap<u32, StoredTile>,
    events: Vec<AtlasEvent>,
}

fn texture_kind(kind: AtlasTextureKind) -> anyhow::Result<TextureKind> {
    match kind {
        AtlasTextureKind::Monochrome => Ok(TextureKind::Monochrome),
        AtlasTextureKind::Polychrome => Ok(TextureKind::Polychrome),
        AtlasTextureKind::Subpixel => anyhow::bail!("subpixel tiles are not supported"),
    }
}

impl AtlasBackend for Backend {
    fn insert(
        &mut self,
        kind: AtlasTextureKind,
        is_image: bool,
        size: Size<DevicePixels>,
        bytes: &[u8],
    ) -> anyhow::Result<AtlasTile> {
        let stored = StoredTile { kind: texture_kind(kind)?, is_image, size, bytes: bytes.to_vec() };
        self.next += 1;
        let id = self.next;
        self.tiles.insert(id, stored);
        self.events.push(AtlasEvent::Added(id));
        Ok(AtlasTile {
            texture_id: AtlasTextureId { index: 0, kind },
            tile_id: TileId(id),
            padding: 0,
            bounds: Bounds { origin: Point::default(), size },
        })
    }

    fn remove(&mut self, tile: AtlasTile) {
        let id = tile.tile_id.0;
        if self.tiles.remove(&id).is_some() {
            self.events.push(AtlasEvent::Removed(id));
        }
    }

    fn texture_bytes(&self, texture_id: AtlasTextureId) -> usize {
        let Ok(kind) = texture_kind(texture_id.kind) else { return 0 };
        self.tiles.values().filter(|tile| tile.kind == kind).map(|tile| tile.bytes.len()).sum()
    }
}

pub struct RemoteAtlas {
    state: parking_lot::Mutex<AtlasState<Backend>>,
    invalidated: AtlasInvalidationFlag,
}

impl RemoteAtlas {
    pub fn tile_count(&self) -> usize {
        self.state.lock().backend.tiles.len()
    }

    pub fn every_message(&self) -> Vec<Vec<u8>> {
        let backend = &mut self.state.lock().backend;
        backend.events.clear();
        backend.tiles.iter().map(|(id, tile)| tile.message(*id)).collect()
    }

    pub fn forget_changes(&self) {
        self.state.lock().backend.events.clear();
    }

    pub fn take_messages(&self) -> Vec<Vec<u8>> {
        let backend = &mut self.state.lock().backend;
        let mut unsent = Vec::new();
        let mut messages = Vec::new();
        for event in std::mem::take(&mut backend.events) {
            match event {
                AtlasEvent::Added(id) => match backend.tiles.get(&id) {
                    Some(tile) => messages.push(tile.message(id)),
                    None => unsent.push(id),
                },
                AtlasEvent::Removed(id) if unsent.contains(&id) => {}
                AtlasEvent::Removed(id) => messages.push(encode_remove_tile(id)),
            }
        }
        messages
    }
}

impl Default for RemoteAtlas {
    fn default() -> Self {
        let state = AtlasState::default();
        let invalidated = state.glyphs_invalidated_flag();
        Self { state: parking_lot::Mutex::new(state), invalidated }
    }
}

impl PlatformAtlas for RemoteAtlas {
    fn get_or_insert_with<'a>(
        &self,
        key: AtlasKey,
        build: &mut dyn FnMut() -> anyhow::Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> anyhow::Result<Option<AtlasTile>> {
        self.state.lock().get_or_insert_with(key, build)
    }

    fn remove(&self, key: &AtlasKey) {
        self.state.lock().remove(key);
    }

    fn remove_where(&self, predicate: &mut dyn FnMut(&AtlasKey) -> bool) {
        self.state.lock().remove_where(predicate);
    }

    fn texture_bytes(&self, texture_id: AtlasTextureId) -> usize {
        self.state.lock().texture_bytes(texture_id)
    }

    fn take_glyphs_invalidated(&self) -> bool {
        self.invalidated.take()
    }
}

#[cfg(test)]
mod tests {
    use fk_remote_protocol::{Binary, decode};
    use gpui::{ImageId, RenderImageParams};

    use super::*;

    fn image(id: usize) -> AtlasKey {
        AtlasKey::Image(RenderImageParams { image_id: ImageId(id), frame_index: 0 })
    }

    fn insert(atlas: &RemoteAtlas, id: usize, value: u8) -> u32 {
        let size = Size { width: DevicePixels(2), height: DevicePixels(1) };
        let tile = atlas.get_or_insert_with(image(id), &mut || Ok(Some((size, Cow::Owned(vec![value; 8])))));
        tile.unwrap().unwrap().tile_id.0
    }

    fn summary(messages: &[Vec<u8>]) -> Vec<(&'static str, u32, u8)> {
        messages
            .iter()
            .map(|message| match decode(message).unwrap() {
                Binary::Tile(tile) => {
                    assert_eq!((tile.kind, tile.is_image), (TextureKind::Polychrome, true));
                    assert_eq!((tile.width, tile.height), (2, 1));
                    ("tile", tile.id, tile.pixels[0])
                }
                Binary::RemoveTile(id) => ("remove", id, 0),
                Binary::Frame(_) => panic!("not a tile message"),
            })
            .collect()
    }

    #[test]
    fn tiles_are_announced_once_in_the_order_they_were_made() {
        let atlas = RemoteAtlas::default();
        assert_eq!((insert(&atlas, 10, 1), insert(&atlas, 11, 2), insert(&atlas, 10, 3)), (1, 2, 1));
        assert_eq!(summary(&atlas.take_messages()), [("tile", 1, 1), ("tile", 2, 2)]);
        assert!(atlas.take_messages().is_empty());
        assert_eq!(atlas.tile_count(), 2);
    }

    #[test]
    fn a_tile_made_again_gets_a_new_id_after_the_old_one_is_removed() {
        let atlas = RemoteAtlas::default();
        insert(&atlas, 10, 1);
        atlas.take_messages();
        atlas.remove(&image(10));
        assert_eq!(insert(&atlas, 10, 4), 2);
        assert_eq!(summary(&atlas.take_messages()), [("remove", 1, 0), ("tile", 2, 4)]);
        assert_eq!(atlas.tile_count(), 1);
    }

    #[test]
    fn a_new_browser_gets_every_live_tile_and_no_old_news() {
        let atlas = RemoteAtlas::default();
        insert(&atlas, 10, 1);
        insert(&atlas, 11, 2);
        atlas.take_messages();
        insert(&atlas, 12, 3);
        atlas.remove(&image(10));
        assert_eq!(summary(&atlas.every_message()), [("tile", 2, 2), ("tile", 3, 3)]);
        assert!(atlas.take_messages().is_empty());
        insert(&atlas, 13, 4);
        atlas.forget_changes();
        assert!(atlas.take_messages().is_empty());
        assert_eq!(summary(&atlas.every_message()), [("tile", 2, 2), ("tile", 3, 3), ("tile", 4, 4)]);
    }

    #[test]
    fn a_tile_removed_before_it_was_sent_is_never_mentioned() {
        let atlas = RemoteAtlas::default();
        insert(&atlas, 10, 1);
        insert(&atlas, 11, 2);
        atlas.remove_where(&mut |key| *key == image(10));
        assert_eq!(summary(&atlas.take_messages()), [("tile", 2, 2)]);
    }
}
