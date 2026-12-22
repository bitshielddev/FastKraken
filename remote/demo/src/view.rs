use std::io::Write;
use std::ops::Range;
use std::sync::Arc;

use gpui::{
    App, AppContext, Bounds, Context, Div, Entity, FocusHandle, InteractiveElement,
    IntoElement, KeyBinding, KeyDownEvent, MouseButton, ParentElement, PathBuilder, Render,
    StatefulInteractiveElement, Styled, Task, TitlebarOptions, UniformListScrollHandle, Window,
    WindowBounds, WindowOptions, actions, canvas, div, point, px, rgb, size, uniform_list,
};
use parking_lot::Mutex;

use crate::field::{self, Field};

pub const WIDTH: f32 = 800.;
pub const HEIGHT: f32 = 600.;
pub const TITLE: &str = "Remote demo";
pub const LINK: &str = "https://example.com/";
pub const ROWS: usize = 200;
pub const ROW_HEIGHT: f32 = 28.;
pub const HOVER_COLOR: u32 = 0x2f6f4f;

pub const GOODBYE: &str = "The demo has finished its work.";

const TARGET_COLOR: u32 = 0x33333b;

actions!(demo, [Quit]);

#[derive(Clone, Copy, Debug)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Place {
    pub const fn center(self) -> (f32, f32) {
        (self.x + self.width / 2., self.y + self.height / 2.)
    }

    fn element(self) -> Div {
        div().absolute().left(px(self.x)).top(px(self.y)).w(px(self.width)).h(px(self.height))
    }
}

pub const TARGET_PLACE: Place = Place { x: 16., y: 232., width: 200., height: 56. };
pub const LINK_PLACE: Place = Place { x: 232., y: 232., width: 104., height: 56. };
pub const FIELD_PLACE: Place = Place { x: 16., y: 304., width: 320., height: 36. };
pub const COUNTS_PLACE: Place = Place { x: 16., y: 352., width: 408., height: 28. };
pub const LIST_PLACE: Place = Place { x: 440., y: 152., width: 344., height: 352. };

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    pub clicks: usize,
    pub right_clicks: usize,
    pub links: usize,
    pub enters: usize,
    pub keys: String,
    pub text: String,
    pub hovered: bool,
    pub active: bool,
    pub scrolled: f32,
}

pub type Watch = Arc<Mutex<Seen>>;

struct Demo {
    focus: FocusHandle,
    field: Entity<Field>,
    rows: UniformListScrollHandle,
    seen: Seen,
    watch: Watch,
}

impl Demo {
    fn rows(&mut self, range: Range<usize>, _: &mut Window, _: &mut Context<Self>) -> Vec<Div> {
        self.seen.scrolled = -f32::from(self.rows.0.borrow().base_handle.offset().y);
        self.watch.lock().scrolled = self.seen.scrolled;
        range
            .map(|row| {
                let shade = if row % 2 == 0 { 0x222227 } else { 0x2a2a30 };
                div().h(px(ROW_HEIGHT)).w_full().px_2().bg(rgb(shade)).child(format!("Row {row}"))
            })
            .collect()
    }
}

impl Render for Demo {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let field = self.field.read(cx);
        self.seen.text = field.content.to_string();
        self.seen.enters = field.enters;
        self.watch.lock().clone_from(&self.seen);
        let seen = &self.seen;
        div()
            .id("root")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.focus.is_focused(window) {
                    this.seen.keys.push_str(&event.keystroke.key);
                    cx.notify();
                }
            }))
            .child(div().text_color(rgb(0xffffff)).child(format!("clicks {} keys {}", seen.clicks, seen.keys)))
            .size_full()
            .bg(rgb(0x1b1b1f))
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(0xffd400))
                    .shadow_md()
                    .p_2()
                    .text_color(rgb(0xffffff))
                    .child("The quick brown fox jumps over the lazy dog 0123456789"),
            )
            .child(div().text_color(rgb(0x9aa0a6)).underline().child("A second line, underlined, with an emoji 🙂"))
            .child(
                canvas(
                    |_, _, _| {},
                    |bounds, _, window, _| {
                        let mut path = PathBuilder::stroke(px(2.));
                        path.move_to(bounds.origin);
                        path.cubic_bezier_to(
                            bounds.origin + point(px(120.), px(60.)),
                            bounds.origin + point(px(40.), px(0.)),
                            bounds.origin + point(px(80.), px(60.)),
                        );
                        if let Ok(path) = path.build() {
                            window.paint_path(path, rgb(0x39d353));
                        }
                    },
                )
                .w(px(160.))
                .h(px(80.)),
            )
            .child(
                TARGET_PLACE
                    .element()
                    .id("target")
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(TARGET_COLOR))
                    .hover(|style| style.bg(rgb(HOVER_COLOR)))
                    .text_color(rgb(0xffffff))
                    .child("Click target")
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        this.seen.hovered = *hovered;
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, _, cx| {
                            this.seen.right_clicks += 1;
                            cx.notify();
                        }),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.seen.clicks += 1;
                        window.set_window_title(&format!("{TITLE}, clicks {}", this.seen.clicks));
                        cx.notify();
                    })),
            )
            .child(
                LINK_PLACE
                    .element()
                    .id("link")
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(TARGET_COLOR))
                    .text_color(rgb(0x8ab4f8))
                    .cursor_pointer()
                    .child("Open link")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.seen.links += 1;
                        cx.open_url(LINK);
                        cx.notify();
                    })),
            )
            .child(FIELD_PLACE.element().child(self.field.clone()))
            .child(COUNTS_PLACE.element().text_color(rgb(0x9aa0a6)).child(format!(
                "right clicks {} enters {} links {}",
                seen.right_clicks, seen.enters, seen.links
            )))
            .child(
                LIST_PLACE.element().border_1().border_color(rgb(0x5f6368)).text_color(rgb(0xe8eaed)).child(
                    uniform_list("rows", ROWS, cx.processor(Self::rows)).track_scroll(&self.rows).size_full(),
                ),
            )
    }
}

pub fn open(cx: &mut App, watch: Watch) -> Task<()> {
    field::bind_keys(cx);
    cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_app_quit(|_| async {
        writeln!(std::io::stderr(), "{GOODBYE}").ok();
    })
    .detach();
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(WIDTH), px(HEIGHT)));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(TITLE.into()), ..Default::default() }),
        ..Default::default()
    };
    let opening = cx.open_window(options, |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        cx.new(|cx| {
            let field = cx.new(Field::new);
            cx.observe(&field, |_, _, cx| cx.notify()).detach();
            cx.observe_window_activation(window, |this: &mut Demo, window, cx| {
                this.seen.active = window.is_window_active();
                this.watch.lock().active = this.seen.active;
                cx.notify();
            })
            .detach();
            Demo { focus, field, rows: UniformListScrollHandle::new(), seen: Seen::default(), watch }
        })
    });
    cx.foreground_executor().spawn(async move {
        if let Err(error) = opening.await {
            eprintln!("The demo window did not open: {error:#}");
            std::process::exit(1);
        }
    })
}
