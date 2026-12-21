use std::rc::Rc;

use gpui::{
    App, AppContext, Application, Bounds, Context, FocusHandle, InteractiveElement, IntoElement,
    ParentElement, PathBuilder, Render, StatefulInteractiveElement, Styled, Window, WindowBounds,
    WindowOptions, canvas, div, point, px, rgb, size,
};
use fk_remote_host::platform::RemotePlatform;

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
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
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

fn main() {
    let platform = Rc::new(RemotePlatform::new());
    Application::with_platform(platform).run(|cx: &mut App| {
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.)));
        cx.open_window(
            WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
            |window, cx| {
                let focus = cx.focus_handle();
                window.focus(&focus, cx);
                cx.new(|_| Demo { focus, clicks: 0, keys: String::new() })
            },
        )
        .detach();
    });
}
