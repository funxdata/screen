use crate::platform::WindowMode;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

pub fn create_window(event_loop: &ActiveEventLoop, mode: WindowMode) -> Option<Window> {
    let mut attrs = Window::default_attributes()
        .with_title("Screen")
        .with_window_icon(crate::platform::app_icon())
        .with_inner_size(LogicalSize::new(1920.0, 1080.0));

    match mode {
        WindowMode::Fullscreen => {
            attrs = attrs
                .with_decorations(false)
                .with_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
        }
        WindowMode::Windowed(size) => {
            // 设计软件 / 调试形态：带边框、可缩放，尽量居中。
            let width = size.width.max(1) as f64;
            let height = size.height.max(1) as f64;
            attrs = attrs
                .with_inner_size(LogicalSize::new(width, height))
                .with_resizable(true);

            if let Some(monitor) = event_loop.primary_monitor() {
                let scale = monitor.scale_factor();
                let monitor_size = monitor.size();
                let monitor_pos = monitor.position();
                let width = (width * scale).round() as i32;
                let height = (height * scale).round() as i32;
                let x = monitor_pos.x + (monitor_size.width as i32 - width).max(0) / 2;
                let y = monitor_pos.y + (monitor_size.height as i32 - height).max(0) / 2;
                attrs = attrs.with_position(PhysicalPosition::new(x, y));
            }
        }
    }

    event_loop.create_window(attrs).ok()
}
