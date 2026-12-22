pub mod bytes;
mod logging;
pub mod path;

use std::borrow::Cow;
use std::collections::HashMap;
use std::mem::{align_of, offset_of, size_of};

use fk_remote_protocol::{
    Batch, BatchKind, Binary, Frame, FrameHeader, SIZES, TextureKind, Tile, decode, frame_seq,
    unpack,
};
use gpui::{
    AtlasKey, AtlasTile, DevicePixels, FontId, GlyphId, ImageId, MonochromeSprite, PaintedPath,
    PathCurve, PathPaint, PlatformAtlas, Point, PolychromeSprite, Primitive, Quad, RenderGlyphParams,
    RenderImageParams, Scene, Shadow, Size, Underline, px,
};
use gpui_renderer_wgpu::{
    PreparedWebGraphics, WebBackendPreference, WgpuBackend, WgpuContext, WgpuRenderer,
    WgpuSurfaceConfig,
};
use wasm_bindgen::prelude::*;
use web_sys::HtmlCanvasElement;

use crate::bytes::read_vec;

const _: () = {
    assert!(size_of::<Quad>() == SIZES.quad as usize);
    assert!(size_of::<Shadow>() == SIZES.shadow as usize);
    assert!(size_of::<Underline>() == SIZES.underline as usize);
    assert!(size_of::<MonochromeSprite>() == SIZES.mono as usize);
    assert!(size_of::<PolychromeSprite>() == SIZES.poly as usize);
    assert!(size_of::<PathCurve>() == SIZES.path_curve as usize);
    assert!(size_of::<PathPaint>() == SIZES.path_paint as usize);
    assert!(size_of::<AtlasTile>() == 32);
    assert!(align_of::<Quad>() == 4);
    assert!(align_of::<MonochromeSprite>() == 4);
    assert!(offset_of!(Quad, bounds) == 8);
    assert!(offset_of!(Quad, background) == 40);
    assert!(offset_of!(Quad, border_widths) == 144);
    assert!(offset_of!(MonochromeSprite, tile) == 8);
    assert!(offset_of!(MonochromeSprite, transformation) == 88);
    assert!(offset_of!(PolychromeSprite, tile) == 8);
    assert!(offset_of!(PolychromeSprite, bounds) == 48);
};

const DRAW_ATTEMPTS: u32 = 30;
const FRESH_STARTS: u32 = 3;

type DeviceSize = Size<DevicePixels>;

struct KnownTile {
    key: AtlasKey,
    tile: AtlasTile,
}

struct Pending {
    bytes: Vec<u8>,
    seq: u32,
    attempts: u32,
}

enum Shapes {
    Shadows(Vec<Shadow>),
    Quads(Vec<Quad>),
    Paths(Vec<PaintedPath>),
    Underlines(Vec<Underline>),
    Monochrome(Vec<MonochromeSprite>),
    Polychrome(Vec<PolychromeSprite>),
}

#[wasm_bindgen]
#[derive(Clone, Copy, Default)]
pub struct Totals {
    pub seq: u32,
    pub frame_bytes: u32,
    pub tiles: u32,
    pub tile_bytes: f64,
    pub stale: u32,
    pub skipped_paths: u32,
}

#[wasm_bindgen]
pub struct Client {
    context: WgpuContext,
    renderer: WgpuRenderer,
    canvas: HtmlCanvasElement,
    size: DeviceSize,
    scene: Scene,
    tiles: HashMap<u32, Option<KnownTile>>,
    pending: Option<Pending>,
    totals: Totals,
    emptied: bool,
    fresh_starts: u32,
    largest_picture: usize,
}

fn device_size(width: i32, height: i32) -> DeviceSize {
    Size { width: DevicePixels(width), height: DevicePixels(height) }
}

fn area(size: DeviceSize) -> usize {
    size.width.0.max(0) as usize * size.height.0.max(0) as usize
}

fn error_text(error: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&format!("{error:#}"))
}

fn key(tile: &Tile) -> AtlasKey {
    if tile.is_image {
        return AtlasKey::Image(RenderImageParams { image_id: ImageId(tile.id as usize), frame_index: 0 });
    }
    AtlasKey::Glyph(RenderGlyphParams {
        font_id: FontId(0),
        glyph_id: GlyphId(tile.id),
        font_size: px(0.),
        subpixel_variant: Point { x: 0, y: 0 },
        scale_factor: 1.,
        is_emoji: tile.kind == TextureKind::Polychrome,
        subpixel_rendering: false,
        dilation: 0,
    })
}

fn covers(header: &FrameHeader, size: DeviceSize) -> bool {
    let device = |length: f32| (length * header.scale).round() as i32;
    device(header.width) == size.width.0 && device(header.height) == size.height.0
}

#[wasm_bindgen]
impl Client {
    pub fn sizes(&self) -> Vec<u32> {
        [
            size_of::<Quad>(),
            size_of::<Shadow>(),
            size_of::<Underline>(),
            size_of::<MonochromeSprite>(),
            size_of::<PolychromeSprite>(),
            size_of::<PathCurve>(),
            size_of::<PathPaint>(),
        ]
        .map(|size| size as u32)
        .to_vec()
    }

    pub fn protocol(&self) -> u32 {
        fk_remote_protocol::PROTOCOL
    }

    pub fn gpui(&self) -> String {
        fk_remote_protocol::GPUI.into()
    }

    pub fn backend(&self) -> String {
        match self.context.backend() {
            WgpuBackend::BrowserWebGpu => "webgpu".into(),
            WgpuBackend::Gl => "webgl".into(),
            WgpuBackend::Native(backend) => format!("{backend:?}"),
        }
    }

    pub fn totals(&self) -> Totals {
        Totals { tiles: self.tiles.len() as u32, ..self.totals }
    }

    pub fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn take_emptied(&mut self) -> bool {
        std::mem::take(&mut self.emptied)
    }

    pub fn lost(&self) -> bool {
        self.renderer.device_lost()
    }

    pub fn resize(&mut self, width: i32, height: i32) {
        self.size = device_size(width, height);
    }

    pub fn reset(&mut self) {
        self.pending = None;
        self.tiles.clear();
        self.renderer.sprite_atlas().clear();
    }

    pub fn message(&mut self, bytes: Vec<u8>) -> Result<(), JsValue> {
        if let Some(seq) = frame_seq(&bytes) {
            let replaced = self.pending.as_ref().map_or(0, |pending| pending.seq);
            self.pending = Some(Pending { bytes, seq: seq.max(replaced), attempts: 0 });
            return Ok(());
        }
        match decode(&bytes).map_err(error_text)? {
            Binary::Tile(tile) => self.add_tile(&tile),
            Binary::RemoveTile(id) => {
                if let Some(known) = self.tiles.remove(&id).flatten() {
                    self.renderer.sprite_atlas().remove(&known.key);
                }
            }
            Binary::Frame(_) => {}
        }
        Ok(())
    }

    pub fn draw(&mut self) -> Result<Option<u32>, JsValue> {
        let Some(mut pending) = self.pending.take() else { return Ok(None) };
        let unpacked = unpack(&pending.bytes).map_err(error_text)?;
        let Binary::Frame(frame) = decode(&unpacked).map_err(error_text)? else { return Ok(None) };
        let number = frame.header.number;
        self.totals.seq = 0;
        self.totals.frame_bytes = pending.bytes.len() as u32;
        let Some(shapes) = covers(&frame.header, self.size).then(|| self.prepare(&frame)).flatten() else {
            self.totals.stale += 1;
            return Ok(Some(number));
        };
        self.scene.clear();
        for shapes in shapes {
            self.insert(shapes);
        }
        self.scene.finish();
        self.fit_canvas();
        self.renderer.sprite_atlas().take_glyphs_invalidated();
        let is_drawn = self.renderer.draw(&self.scene);
        if self.renderer.sprite_atlas().take_glyphs_invalidated() {
            return self.start_afresh();
        }
        if !is_drawn && !self.lost() {
            pending.attempts += 1;
            if pending.attempts >= DRAW_ATTEMPTS {
                return Err(JsValue::from_str("the browser refused to draw"));
            }
            self.pending = Some(pending);
            return Ok(None);
        }
        self.totals.seq = pending.seq;
        Ok(Some(number))
    }

    pub fn redraw(&mut self) -> bool {
        self.renderer.draw(&self.scene)
    }
}

impl Client {
    fn start_afresh(&mut self) -> Result<Option<u32>, JsValue> {
        let pictures = self.tiles.values().flatten().filter(|known| matches!(known.key, AtlasKey::Image(_)));
        let largest = pictures.map(|known| area(known.tile.bounds.size)).max();
        match largest {
            Some(largest) => {
                self.largest_picture = largest.saturating_sub(1);
                log::warn!("the graphics refuse a picture; pictures of {largest} pixels or more are left out");
            }
            None => self.fresh_starts += 1,
        }
        if self.fresh_starts > FRESH_STARTS {
            return Err(JsValue::from_str("the graphics refuse every picture"));
        }
        self.emptied = true;
        Ok(None)
    }

    fn add_tile(&mut self, tile: &Tile) {
        let key = key(tile);
        let size = device_size(tile.width, tile.height);
        if tile.is_image && area(size) > self.largest_picture {
            self.tiles.insert(tile.id, None);
            return;
        }
        let stored = self
            .renderer
            .sprite_atlas()
            .get_or_insert_with(key.clone(), &mut || Ok(Some((size, Cow::Borrowed(tile.pixels)))))
            .unwrap_or_else(|error| {
                log::warn!("a picture of {} x {} is left out: {error:#}", tile.width, tile.height);
                None
            });
        self.totals.tile_bytes += tile.pixels.len() as f64;
        self.tiles.insert(tile.id, stored.map(|tile| KnownTile { key, tile }));
    }

    fn fit_canvas(&mut self) {
        let (width, height) = (self.size.width.0 as u32, self.size.height.0 as u32);
        if self.canvas.width() != width || self.canvas.height() != height {
            self.canvas.set_width(width);
            self.canvas.set_height(height);
        }
        self.renderer.update_drawable_size(self.size);
    }

    fn prepare(&mut self, frame: &Frame) -> Option<Vec<Shapes>> {
        frame.batches.iter().map(|batch| self.shapes(batch)).collect()
    }

    fn shapes(&mut self, batch: &Batch) -> Option<Shapes> {
        Some(match batch.kind {
            BatchKind::Shadow => Shapes::Shadows(read_vec(batch.payload)),
            BatchKind::Quad => Shapes::Quads(read_vec(batch.payload)),
            BatchKind::Underline => Shapes::Underlines(read_vec(batch.payload)),
            BatchKind::MonochromeSprite => {
                let mut sprites = Vec::with_capacity(batch.count as usize);
                for mut sprite in read_vec::<MonochromeSprite>(batch.payload) {
                    if let Some(known) = self.tiles.get(&sprite.tile.tile_id.0)? {
                        sprite.tile = known.tile;
                        sprites.push(sprite);
                    }
                }
                Shapes::Monochrome(sprites)
            }
            BatchKind::PolychromeSprite => {
                let mut sprites = Vec::with_capacity(batch.count as usize);
                for mut sprite in read_vec::<PolychromeSprite>(batch.payload) {
                    if let Some(known) = self.tiles.get(&sprite.tile.tile_id.0)? {
                        sprite.tile = known.tile;
                        sprites.push(sprite);
                    }
                }
                Shapes::Polychrome(sprites)
            }
            BatchKind::Path => {
                let mut paths = Vec::new();
                for entry in batch.paths().ok()? {
                    let paint = read_vec::<PathPaint>(entry.paint);
                    match path::rebuild(paint.first()?, &read_vec(entry.curves)) {
                        Some(path) => paths.push(path),
                        None => self.totals.skipped_paths += 1,
                    }
                }
                Shapes::Paths(paths)
            }
        })
    }

    fn insert(&mut self, shapes: Shapes) {
        let scene = &mut self.scene;
        match shapes {
            Shapes::Shadows(items) => insert_layer(scene, items),
            Shapes::Quads(items) => insert_layer(scene, items),
            Shapes::Paths(items) => insert_layer(scene, items),
            Shapes::Underlines(items) => insert_layer(scene, items),
            Shapes::Monochrome(items) => {
                for items in items.chunk_by(|one, next| one.tile.texture_id == next.tile.texture_id) {
                    insert_layer(scene, items.iter().copied());
                }
            }
            Shapes::Polychrome(items) => {
                for items in items.chunk_by(|one, next| one.tile.texture_id == next.tile.texture_id) {
                    insert_layer(scene, items.iter().copied());
                }
            }
        }
    }
}

fn insert_layer(scene: &mut Scene, items: impl IntoIterator<Item = impl Into<Primitive>>) {
    scene.push_layer();
    for item in items {
        scene.insert_primitive(item);
    }
    scene.pop_layer();
}

#[wasm_bindgen(start)]
pub fn prepare() {
    logging::start();
}

#[wasm_bindgen]
pub fn host_proof(token: &str, number: &str, nonce: &str) -> String {
    fk_remote_protocol::host_proof(token, number, nonce)
}

#[wasm_bindgen]
pub fn page_proof(token: &str, path: &str, nonce: &str) -> String {
    fk_remote_protocol::page_proof(token, path, nonce)
}

#[wasm_bindgen]
pub async fn start(canvas: HtmlCanvasElement, backend: String) -> Result<Client, JsValue> {
    let preference = match backend.as_str() {
        "webgpu" => WebBackendPreference::WebGpu,
        "webgl" => WebBackendPreference::WebGl,
        _ => WebBackendPreference::Auto,
    };
    let size = device_size(canvas.width() as i32, canvas.height() as i32);
    let PreparedWebGraphics { context, surface } =
        WgpuContext::new_web(&canvas, preference).await.map_err(error_text)?;
    let config = WgpuSurfaceConfig { size, transparent: false, preferred_present_mode: None };
    let renderer = WgpuRenderer::new_from_surface(&context, surface, config).map_err(error_text)?;
    Ok(Client {
        context,
        renderer,
        canvas,
        size,
        scene: Scene::default(),
        tiles: HashMap::new(),
        pending: None,
        totals: Totals::default(),
        emptied: false,
        fresh_starts: 0,
        largest_picture: usize::MAX,
    })
}
