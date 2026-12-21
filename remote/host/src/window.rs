use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use fk_remote_protocol::FrameHeader;
use gpui::{
    Bounds, Capslock, DispatchEventResult, GpuSpecs, Modifiers, Pixels, PlatformAtlas,
    PlatformDisplay, PlatformInput, PlatformInputHandler, PlatformWindow, Point, PromptButton,
    PromptLevel, RequestFrameOptions, Scene, Size, WindowAppearance,
    WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowParams, WindowVisibility,
};

use crate::atlas::RemoteAtlas;
use crate::encode::encode_frame;
use crate::sink::{Outgoing, Sink};

#[derive(Default)]
pub struct Callbacks {
    pub request_frame: Option<Box<dyn FnMut(RequestFrameOptions)>>,
    pub input: Option<Box<dyn FnMut(PlatformInput) -> DispatchEventResult>>,
    pub active: Option<Box<dyn FnMut(bool)>>,
    pub resize: Option<Box<dyn FnMut(Size<Pixels>, f32)>>,
    pub should_close: Option<Box<dyn FnMut() -> bool>>,
    pub close: Option<Box<dyn FnOnce()>>,
}

pub struct State {
    pub bounds: Bounds<Pixels>,
    pub scale_factor: f32,
    pub mouse_position: Point<Pixels>,
    pub modifiers: Modifiers,
    pub input_handler: Option<PlatformInputHandler>,
    pub title: String,
    pub active: bool,
    pub frames: u32,
    pub handled_seq: u32,
    pub skipped: Vec<&'static str>,
}

pub struct Shared {
    pub state: RefCell<State>,
    pub callbacks: RefCell<Callbacks>,
    pub atlas: Arc<RemoteAtlas>,
    sink: Rc<dyn Sink>,
}

impl Shared {
    pub fn with_callback<C, R>(
        &self,
        select: impl Fn(&mut Callbacks) -> &mut Option<C>,
        invoke: impl FnOnce(&mut C) -> R,
    ) -> Option<R> {
        let mut callback = select(&mut self.callbacks.borrow_mut()).take()?;
        let result = invoke(&mut callback);
        let mut callbacks = self.callbacks.borrow_mut();
        let slot = select(&mut callbacks);
        if slot.is_none() {
            *slot = Some(callback);
        }
        Some(result)
    }

    pub fn input(&self, event: PlatformInput) -> Option<DispatchEventResult> {
        self.with_callback(|callbacks| &mut callbacks.input, |callback| callback(event))
    }

    pub fn resize(&self, size: Size<Pixels>, scale_factor: f32) {
        {
            let mut state = self.state.borrow_mut();
            state.bounds.size = size;
            state.scale_factor = scale_factor;
        }
        self.with_callback(|callbacks| &mut callbacks.resize, |callback| callback(size, scale_factor));
    }

    pub fn request_frame(&self, force: bool) {
        self.with_callback(
            |callbacks| &mut callbacks.request_frame,
            |callback| {
                callback(RequestFrameOptions {
                    require_presentation: false,
                    force_render: force,
                    ..Default::default()
                })
            },
        );
    }

    fn send_frame(&self, scene: &Scene) {
        let header = {
            let mut state = self.state.borrow_mut();
            state.frames += 1;
            FrameHeader {
                number: state.frames,
                seq: std::mem::take(&mut state.handled_seq),
                width: state.bounds.size.width.into(),
                height: state.bounds.size.height.into(),
                scale: state.scale_factor,
            }
        };
        for message in self.atlas.take_messages() {
            self.sink.send(Outgoing::Binary(message));
        }
        let frame = encode_frame(scene, header);
        for (kind, count) in frame.skipped {
            let mut state = self.state.borrow_mut();
            if !state.skipped.contains(&kind) {
                state.skipped.push(kind);
                eprintln!("remote window: {count} {kind} primitives cannot be sent and are left out");
            }
        }
        self.sink.send(Outgoing::Binary(frame.bytes));
    }
}

pub struct RemoteWindow(pub Rc<Shared>);

impl RemoteWindow {
    pub fn new(params: WindowParams, scale_factor: f32, sink: Rc<dyn Sink>) -> Self {
        Self(Rc::new(Shared {
            state: RefCell::new(State {
                bounds: params.bounds,
                scale_factor,
                mouse_position: Point::default(),
                modifiers: Modifiers::default(),
                input_handler: None,
                title: String::new(),
                active: true,
                frames: 0,
                handled_seq: 0,
                skipped: Vec::new(),
            }),
            callbacks: RefCell::new(Callbacks::default()),
            atlas: Arc::new(RemoteAtlas::default()),
            sink,
        }))
    }
}

impl raw_window_handle::HasWindowHandle for RemoteWindow {
    fn window_handle(&self) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        Err(raw_window_handle::HandleError::NotSupported)
    }
}

impl raw_window_handle::HasDisplayHandle for RemoteWindow {
    fn display_handle(&self) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        Err(raw_window_handle::HandleError::NotSupported)
    }
}

impl PlatformWindow for RemoteWindow {
    fn bounds(&self) -> Bounds<Pixels> {
        self.0.state.borrow().bounds
    }
    fn is_maximized(&self) -> bool {
        false
    }
    fn window_bounds(&self) -> WindowBounds {
        WindowBounds::Windowed(self.bounds())
    }
    fn content_size(&self) -> Size<Pixels> {
        self.bounds().size
    }
    fn resize(&mut self, size: Size<Pixels>) {
        self.0.state.borrow_mut().bounds.size = size;
    }
    fn scale_factor(&self) -> f32 {
        self.0.state.borrow().scale_factor
    }
    fn appearance(&self) -> WindowAppearance {
        WindowAppearance::Dark
    }
    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        None
    }
    fn mouse_position(&self) -> Point<Pixels> {
        self.0.state.borrow().mouse_position
    }
    fn modifiers(&self) -> Modifiers {
        self.0.state.borrow().modifiers
    }
    fn capslock(&self) -> Capslock {
        Capslock::default()
    }
    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        self.0.state.borrow_mut().input_handler = Some(input_handler);
    }
    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.0.state.borrow_mut().input_handler.take()
    }
    fn prompt(
        &self,
        _level: PromptLevel,
        _msg: &str,
        _detail: Option<&str>,
        _answers: &[PromptButton],
    ) -> Option<futures::channel::oneshot::Receiver<usize>> {
        None
    }
    fn activate(&self) {}
    fn is_active(&self) -> bool {
        self.0.state.borrow().active
    }
    fn visibility(&self) -> WindowVisibility {
        WindowVisibility::Visible
    }
    fn is_hovered(&self) -> bool {
        true
    }
    fn background_appearance(&self) -> WindowBackgroundAppearance {
        WindowBackgroundAppearance::Opaque
    }
    fn set_title(&mut self, title: &str) {
        self.0.state.borrow_mut().title = title.to_owned();
    }
    fn get_title(&self) -> String {
        self.0.state.borrow().title.clone()
    }
    fn set_background_appearance(&self, _background: WindowBackgroundAppearance) {}
    fn minimize(&self) {}
    fn zoom(&self) {}
    fn toggle_fullscreen(&self) {}
    fn is_fullscreen(&self) -> bool {
        false
    }
    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        self.0.callbacks.borrow_mut().request_frame = Some(callback);
    }
    fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        self.0.callbacks.borrow_mut().input = Some(callback);
    }
    fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.0.callbacks.borrow_mut().active = Some(callback);
    }
    fn on_visibility_change(&self, _callback: Box<dyn FnMut(WindowVisibility)>) {}
    fn on_hover_status_change(&self, _callback: Box<dyn FnMut(bool)>) {}
    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        self.0.callbacks.borrow_mut().resize = Some(callback);
    }
    fn on_moved(&self, _callback: Box<dyn FnMut()>) {}
    fn on_display_changed(&self, _callback: Box<dyn FnMut()>) {}
    fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>) {
        self.0.callbacks.borrow_mut().should_close = Some(callback);
    }
    fn on_close(&self, callback: Box<dyn FnOnce()>) {
        self.0.callbacks.borrow_mut().close = Some(callback);
    }
    fn on_hit_test_window_control(&self, _callback: Box<dyn FnMut() -> Option<WindowControlArea>>) {}
    fn on_appearance_changed(&self, _callback: Box<dyn FnMut()>) {}
    fn draw(&self, scene: &Scene) {
        self.0.send_frame(scene);
    }
    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.0.atlas.clone()
    }
    fn is_subpixel_rendering_supported(&self) -> bool {
        false
    }
    fn update_ime_position(&self, _bounds: Bounds<Pixels>) {}
    fn gpu_specs(&self) -> Option<GpuSpecs> {
        None
    }
}
