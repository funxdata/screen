use crate::platform::WindowMode;
use winit::dpi::LogicalSize;
use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

pub fn create_window(event_loop: &ActiveEventLoop, mode: WindowMode) -> Option<Window> {
    let mut attrs = Window::default_attributes()
        .with_title("Screen")
        .with_window_icon(crate::platform::app_icon())
        .with_inner_size(LogicalSize::new(1280.0, 800.0));

    match mode {
        WindowMode::Fullscreen => {
            attrs = attrs
                .with_decorations(false)
                .with_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
        }
        WindowMode::Windowed(size) => {
            attrs = attrs
                .with_inner_size(LogicalSize::new(
                    size.width.max(1) as f64,
                    size.height.max(1) as f64,
                ))
                .with_resizable(true);
        }
    }

    event_loop.create_window(attrs).ok()
}
