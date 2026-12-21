use gpui::{
    App, AppContext, Bounds, Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, PathBuilder, Render, StatefulInteractiveElement, Styled, Task, Window,
    WindowBounds, WindowOptions, canvas, div, point, px, rgb, size,
};

pub const WIDTH: f32 = 800.;
pub const HEIGHT: f32 = 600.;

struct Demo {
    focus: FocusHandle,
    clicks: usize,
    keys: String,
}

impl Render for Demo {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("root")
            .track_focus(&self.focus)
            .on_click(cx.listener(|this, _, _, cx| {
                this.clicks += 1;
                cx.notify();
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.keys.push_str(&event.keystroke.key);
                cx.notify();
            }))
            .child(div().text_color(rgb(0xffffff)).child(format!("clicks {} keys {}", self.clicks, self.keys)))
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
    }
}

pub fn open(cx: &mut App) -> Task<()> {
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(WIDTH), px(HEIGHT)));
    let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() };
    let opening = cx.open_window(options, |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        cx.new(|_| Demo { focus, clicks: 0, keys: String::new() })
    });
    cx.foreground_executor().spawn(async move {
        if let Err(error) = opening.await {
            eprintln!("The demo window did not open: {error:#}");
            std::process::exit(1);
        }
    })
}
