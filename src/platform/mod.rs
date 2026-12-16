#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "windows")]
pub use windows::create_window;

#[cfg(target_os = "macos")]
pub use macos::create_window;

#[cfg(target_os = "linux")]
pub use linux::create_window;

/// 窗口尺寸（逻辑像素）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowSize {
    pub width: u32,
    pub height: u32,
}

impl WindowSize {
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }
}

impl std::fmt::Display for WindowSize {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}x{}", self.width, self.height)
    }
}

/// 窗口图标（64x64 RGBA，由 `icons/screen.png` 生成）。
///
/// Windows / Linux 用于任务栏与 Alt-Tab；macOS 忽略窗口图标（Dock 图标由 .app 包提供）。
pub fn app_icon() -> Option<winit::window::Icon> {
    const SIZE: u32 = 64;
    static RGBA: &[u8] = include_bytes!("../../icons/screen_64.rgba");
    debug_assert_eq!(RGBA.len(), (SIZE * SIZE * 4) as usize);
    winit::window::Icon::from_rgba(RGBA.to_vec(), SIZE, SIZE).ok()
}

/// 窗口形态：全屏（core 大屏必须全屏）或可调大小的普通窗口（设计软件 / 调试）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowMode {
    Fullscreen,
    Windowed(WindowSize),
}
