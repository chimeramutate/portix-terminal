//! One window running `$SHELL`, for manual checks.

use portix_terminal::portix::view::TerminalView;
use portix_ui::{self as ui, gpui};
use gpui::{App, AppContext, Bounds, WindowBounds, WindowOptions, px, size};

fn main() {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    ui::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(900.), px(560.)), cx);
        let opts = WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() };
        cx.open_window(opts, |window, cx| {
            cx.new(|cx| TerminalView::new(&shell, &["-l".into()], 13., window, cx).expect("spawn shell"))
        })
        .expect("open window");
        cx.activate(true);
    });
}
