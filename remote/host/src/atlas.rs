use std::borrow::Cow;

use gpui::{
    AtlasBackend, AtlasInvalidationFlag, AtlasKey, AtlasState, AtlasTextureId, AtlasTextureKind,
    AtlasTile, Bounds, DevicePixels, PlatformAtlas, Point, Size, TileId,
};

pub struct Tile {
    pub id: u32,
    pub kind: AtlasTextureKind,
    pub is_image: bool,
    pub size: Size<DevicePixels>,
    pub bytes: Vec<u8>,
}

#[derive(Default)]
pub struct Backend {
    next: u32,
    pub tiles: Vec<Tile>,
}

impl AtlasBackend for Backend {
    fn insert(
        &mut self,
        kind: AtlasTextureKind,
        is_image: bool,
        size: Size<DevicePixels>,
        bytes: &[u8],
    ) -> anyhow::Result<AtlasTile> {
        self.next += 1;
        let id = self.next;
        self.tiles.push(Tile { id, kind, is_image, size, bytes: bytes.to_vec() });
        Ok(AtlasTile {
            texture_id: AtlasTextureId { index: 0, kind },
            tile_id: TileId(id),
            padding: 0,
            bounds: Bounds { origin: Point::default(), size },
        })
    }

    fn remove(&mut self, tile: AtlasTile) {
        self.tiles.retain(|kept| kept.id != tile.tile_id.0);
    }

    fn texture_bytes(&self, _texture_id: AtlasTextureId) -> usize {
        self.tiles.iter().map(|tile| tile.bytes.len()).sum()
    }
}

pub struct RemoteAtlas {
    pub state: parking_lot::Mutex<AtlasState<Backend>>,
    invalidated: AtlasInvalidationFlag,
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
