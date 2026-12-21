pub mod bytes;
pub mod path;

use std::mem::{align_of, offset_of, size_of};

use fk_remote_protocol::SIZES;
use gpui::{
    AtlasTile, DevicePixels, MonochromeSprite, PathCurve, PathPaint, PolychromeSprite, Quad, Scene,
    Shadow, Size, Underline,
};
use gpui_renderer_wgpu::{
    PreparedWebGraphics, WebBackendPreference, WgpuContext, WgpuRenderer, WgpuSurfaceConfig,
};
use wasm_bindgen::prelude::*;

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

#[wasm_bindgen]
pub struct Client {
    _context: WgpuContext,
    renderer: WgpuRenderer,
    scene: Scene,
}

#[wasm_bindgen]
impl Client {
    pub fn resize(&mut self, width: i32, height: i32) {
        self.renderer
            .update_drawable_size(Size { width: DevicePixels(width), height: DevicePixels(height) });
    }

    pub fn draw(&mut self) -> bool {
        self.scene.clear();
        self.scene.finish();
        self.renderer.draw(&self.scene)
    }
}

#[wasm_bindgen]
pub async fn start(canvas: web_sys::HtmlCanvasElement, backend: String) -> Result<Client, JsValue> {
    let preference = match backend.as_str() {
        "webgpu" => WebBackendPreference::WebGpu,
        "webgl" => WebBackendPreference::WebGl,
        _ => WebBackendPreference::Auto,
    };
    let PreparedWebGraphics { context, surface } = WgpuContext::new_web(&canvas, preference)
        .await
        .map_err(|error| JsValue::from_str(&format!("{error:#}")))?;
    let config = WgpuSurfaceConfig {
        size: Size { width: DevicePixels(canvas.width() as i32), height: DevicePixels(canvas.height() as i32) },
        transparent: false,
        preferred_present_mode: None,
    };
    let renderer = WgpuRenderer::new_from_surface(&context, surface, config)
        .map_err(|error| JsValue::from_str(&format!("{error:#}")))?;
    Ok(Client { _context: context, renderer, scene: Scene::default() })
}
