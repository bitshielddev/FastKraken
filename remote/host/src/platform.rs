use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use futures::channel::oneshot;
use futures::future::{Either, select};
use gpui::{
    Action, ActivityGuard, AnyWindowHandle, BackgroundExecutor, ClipboardItem, CursorStyle,
    ForegroundExecutor, Keymap, Menu, MenuItem, OwnedMenu, PathPromptOptions, Platform,
    PlatformDisplay, PlatformInfo, PlatformKeyboardLayout, PlatformKeyboardMapper,
    PlatformTextSystem, PlatformWindow, Task, ThermalState, WindowAppearance, WindowParams,
};

use crate::server::{Event, HAS_QUIT, Server};
use crate::session::{Session, TICK};
use crate::window::RemoteWindow;

const FIRST_SCALE: f32 = 2.;
const FAREWELL: Duration = Duration::from_millis(100);

type QuitCallback = Rc<RefCell<Option<Box<dyn FnMut() -> bool>>>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum News {
    Connected,
    Disconnected,
    Stopping,
}

pub struct RemotePlatform {
    inner: Rc<dyn Platform>,
    session: Rc<Session>,
    server: RefCell<Option<Server>>,
    handle: RefCell<Option<AnyWindowHandle>>,
    menus: RefCell<Option<Vec<OwnedMenu>>>,
    find_text: RefCell<Option<ClipboardItem>>,
    quit: QuitCallback,
    tell: Rc<dyn Fn(News)>,
}

impl RemotePlatform {
    pub fn new() -> Self {
        Self {
            inner: gpui_platform::current_platform(true),
            session: Rc::new(Session::default()),
            server: RefCell::new(None),
            handle: RefCell::new(None),
            menus: RefCell::new(None),
            find_text: RefCell::new(None),
            quit: QuitCallback::default(),
            tell: Rc::new(|_| {}),
        }
    }

    pub fn serving(server: Server) -> Self {
        let platform = Self::new();
        *platform.server.borrow_mut() = Some(server);
        platform
    }

    pub fn telling(mut self, tell: impl Fn(News) + 'static) -> Self {
        self.tell = Rc::new(tell);
        self
    }

    pub fn session(&self) -> Rc<Session> {
        self.session.clone()
    }

    fn start_serving(&self, server: Server) {
        let timer = self.inner.background_executor();
        let session = self.session.clone();
        let quit = self.quit.clone();
        let tell = self.tell.clone();
        let mut was_attended = false;
        let serving = async move {
            loop {
                let pause = timer.timer(session.next_tick_in(Instant::now()));
                let mut event = match select(pin!(server.events.recv()), pause).await {
                    Either::Left((Ok(event), _)) => Some(event),
                    Either::Left((Err(_), _)) => return,
                    Either::Right(_) => None,
                };
                while let Some(received) = event {
                    match received {
                        Event::Connected { id, sink } => session.connect(id, Rc::new(sink)),
                        Event::Message { id, message } => session.receive(id, message, Instant::now()),
                        Event::Disconnected { id } => session.disconnect(id),
                        Event::Stop { reason } => return leave(reason, session, quit, tell, timer).await,
                    }
                    let must_draw = session.next_tick_in(Instant::now()).is_zero();
                    event = if must_draw { None } else { server.events.try_recv().ok() };
                }
                let is_attended = session.is_attended();
                if std::mem::replace(&mut was_attended, is_attended) != is_attended && quit.borrow().is_some() {
                    tell(if is_attended { News::Connected } else { News::Disconnected });
                }
                session.advance(Instant::now());
            }
        };
        self.inner.foreground_executor().spawn(serving).detach();
    }
}

impl Default for RemotePlatform {
    fn default() -> Self {
        Self::new()
    }
}

async fn leave(
    reason: &'static str,
    session: Rc<Session>,
    quit: QuitCallback,
    tell: Rc<dyn Fn(News)>,
    timer: BackgroundExecutor,
) {
    let Some(mut callback) = quit.take() else { return };
    tell(News::Stopping);
    session.leave(reason);
    while !callback() {
        timer.timer(TICK).await;
    }
    timer.timer(FAREWELL).await;
    std::process::exit(0);
}

impl Platform for RemotePlatform {
    fn platform_info(&self) -> PlatformInfo {
        self.inner.platform_info()
    }
    fn background_executor(&self) -> BackgroundExecutor {
        self.inner.background_executor()
    }
    fn foreground_executor(&self) -> ForegroundExecutor {
        self.inner.foreground_executor()
    }
    fn text_system(&self) -> Arc<dyn PlatformTextSystem> {
        self.inner.text_system()
    }
    fn run(&self, on_finish_launching: Box<dyn 'static + FnOnce()>) {
        self.inner.run(on_finish_launching)
    }
    fn quit(&self) {
        let timer = self.inner.background_executor();
        let leaving = leave(HAS_QUIT, self.session.clone(), self.quit.clone(), self.tell.clone(), timer);
        self.inner.foreground_executor().spawn(leaving).detach();
    }
    fn restart(&self, _binary_path: Option<PathBuf>, _arguments: Vec<std::ffi::OsString>) {}
    fn activate(&self, _ignoring_other_apps: bool) {}
    fn hide(&self) {}
    fn hide_other_apps(&self) {}
    fn unhide_other_apps(&self) {}
    fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>> {
        Vec::new()
    }
    fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        None
    }
    fn on_displays_changed(&self, _callback: Box<dyn FnMut()>) {}
    fn active_window(&self) -> Option<AnyWindowHandle> {
        *self.handle.borrow()
    }
    fn open_window(&self, handle: AnyWindowHandle, options: WindowParams) -> Result<Box<dyn PlatformWindow>> {
        if self.session.window().is_some() {
            anyhow::bail!("only one remote window is supported");
        }
        let window = RemoteWindow::new(options, FIRST_SCALE, self.session.clone());
        self.session.open(window.0.clone());
        *self.handle.borrow_mut() = Some(handle);
        if let Some(server) = self.server.take() {
            self.start_serving(server);
        }
        Ok(Box::new(window))
    }
    fn window_appearance(&self) -> WindowAppearance {
        WindowAppearance::Dark
    }
    fn open_url(&self, url: &str) {
        self.session.open_url(url);
    }
    fn on_open_urls(&self, _callback: Box<dyn FnMut(Vec<String>)>) {}
    fn register_url_scheme(&self, _url: &str) -> Task<Result<()>> {
        Task::ready(Ok(()))
    }
    fn prompt_for_paths(&self, _options: PathPromptOptions) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
        let (sender, receiver) = oneshot::channel();
        sender.send(Ok(None)).ok();
        receiver
    }
    fn prompt_for_new_path(&self, _directory: &Path, _suggested_name: Option<&str>) -> oneshot::Receiver<Result<Option<PathBuf>>> {
        let (sender, receiver) = oneshot::channel();
        sender.send(Ok(None)).ok();
        receiver
    }
    fn can_select_mixed_files_and_dirs(&self) -> bool {
        false
    }
    fn reveal_path(&self, _path: &Path) {}
    fn open_with_system(&self, _path: &Path) {}
    fn on_quit(&self, callback: Box<dyn FnMut() -> bool>) {
        *self.quit.borrow_mut() = Some(callback);
    }
    fn on_reopen(&self, _callback: Box<dyn FnMut()>) {}
    fn on_system_sleep(&self, _callback: Box<dyn FnMut()>) {}
    fn on_system_wake(&self, _callback: Box<dyn FnMut()>) {}
    fn set_menus(&self, menus: Vec<Menu>, _keymap: &Keymap) {
        *self.menus.borrow_mut() = Some(menus.into_iter().map(Menu::owned).collect());
    }
    fn get_menus(&self) -> Option<Vec<OwnedMenu>> {
        self.menus.borrow().clone()
    }
    fn set_dock_menu(&self, _menu: Vec<MenuItem>, _keymap: &Keymap) {}
    fn on_app_menu_action(&self, _callback: Box<dyn FnMut(&dyn Action)>) {}
    fn on_will_open_app_menu(&self, _callback: Box<dyn FnMut()>) {}
    fn on_validate_app_menu_command(&self, _callback: Box<dyn FnMut(&dyn Action) -> bool>) {}
    fn thermal_state(&self) -> ThermalState {
        ThermalState::Nominal
    }
    fn on_thermal_state_change(&self, _callback: Box<dyn FnMut()>) {}
    fn prevent_idle_sleep(&self, reason: &str) -> Task<Result<ActivityGuard>> {
        self.inner.prevent_idle_sleep(reason)
    }
    fn app_path(&self) -> Result<PathBuf> {
        self.inner.app_path()
    }
    fn path_for_auxiliary_executable(&self, name: &str) -> Result<PathBuf> {
        self.inner.path_for_auxiliary_executable(name)
    }
    fn set_cursor_style(&self, style: CursorStyle) {
        self.session.set_cursor(style);
    }
    fn hide_cursor_until_mouse_moves(&self) {}
    fn is_cursor_visible(&self) -> bool {
        true
    }
    fn should_auto_hide_scrollbars(&self) -> bool {
        false
    }
    fn read_from_clipboard(&self) -> Option<ClipboardItem> {
        self.session.read_clipboard()
    }
    fn write_to_clipboard(&self, item: ClipboardItem) {
        self.session.write_clipboard(item);
    }
    #[cfg(target_os = "macos")]
    fn read_from_find_pasteboard(&self) -> Option<ClipboardItem> {
        self.find_text.borrow().clone()
    }
    #[cfg(target_os = "macos")]
    fn write_to_find_pasteboard(&self, item: ClipboardItem) {
        *self.find_text.borrow_mut() = Some(item);
    }
    fn write_credentials(&self, url: &str, username: &str, password: &[u8]) -> Task<Result<()>> {
        self.inner.write_credentials(url, username, password)
    }
    fn read_credentials(&self, url: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
        self.inner.read_credentials(url)
    }
    fn delete_credentials(&self, url: &str) -> Task<Result<()>> {
        self.inner.delete_credentials(url)
    }
    fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout> {
        self.inner.keyboard_layout()
    }
    fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper> {
        self.inner.keyboard_mapper()
    }
    fn on_keyboard_layout_change(&self, _callback: Box<dyn FnMut()>) {}
}
