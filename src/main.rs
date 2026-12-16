#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod application;
mod clis;
mod core;
mod platform;

use clap::Parser;
use clis::{Args, ClisCommand, Commands, RuntimeOptions};
use core::app::App;
use core::pid::{self, PidManager};
use core::{config, logging, paths};
use platform::WindowMode;
use std::path::PathBuf;
use winit::event_loop::EventLoop;

/// 读取布尔环境变量（`1/true/yes/on` 为真）。
fn env_flag(name: &str) -> bool {
    std::env::var(name)
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

/// 解析显式页面地址；未提供时返回 `None`，交给 `screen.json` / 本地项目解析。
fn resolve_url(cli: Option<String>) -> Result<Option<String>, String> {
    let url = cli.or_else(|| {
        std::env::var("SCREEN_URL")
            .ok()
            .filter(|value| !value.trim().is_empty())
    });

    let Some(url) = url else {
        return Ok(None);
    };

    let url = url.trim().to_string();
    if !application::browser::is_supported_url(&url) {
        return Err(format!("不支持的页面地址: {url}（仅支持 http/https）"));
    }
    Ok(Some(url))
}

/// 决定本次启动的窗口形态并记录判定依据。
fn resolve_window_mode(
    work_dir: &std::path::Path,
    debug: bool,
    requested: Option<platform::WindowSize>,
) -> WindowMode {
    let package_type = clis::window::read_package_type(work_dir);
    let mode = clis::window::resolve_window_mode(package_type.as_deref(), debug, requested);

    if requested.is_some() && mode == WindowMode::Fullscreen {
        logging::warn("core 形态必须全屏，忽略 --size 指定的窗口大小");
    }

    match (&mode, package_type.as_deref()) {
        (WindowMode::Fullscreen, _) => logging::info("窗口形态: 全屏（core 必须全屏）"),
        (WindowMode::Windowed(size), Some(kind)) => {
            logging::info(format!("窗口形态: 窗口 {size}（dytes.json type={kind}）"))
        }
        (WindowMode::Windowed(size), None) => {
            logging::info(format!("窗口形态: 窗口 {size}（设计软件默认）"))
        }
    }

    mode
}

fn run_app(
    debug: bool,
    work_dir: PathBuf,
    url: Option<String>,
    static_serve: bool,
    options: RuntimeOptions,
) -> i32 {
    if let Err(err) = logging::init(&work_dir) {
        eprintln!("日志初始化失败: {err}");
    }
    logging::install_panic_hook();
    logging::info(format!(
        "screen {} 启动，形态={}",
        env!("CARGO_PKG_VERSION"),
        if debug { "debug" } else { "start" }
    ));
    logging::info("浏览器后端: WebKit");
    logging::info(format!("工作目录: {}", work_dir.display()));
    if options.watch {
        logging::info("WebView 实时监听已开启");
    }

    let window_mode = resolve_window_mode(&work_dir, debug, options.size);

    let startup = config::prepare(&work_dir, url);
    match (&startup.error, startup.url.is_empty()) {
        (Some(err), _) => logging::error(format!("启动配置不可用: {err}")),
        (None, false) => logging::info(format!("页面地址: {}", startup.url)),
        (None, true) => logging::warn("页面地址为空"),
    }

    let mut pid_manager = PidManager::new(work_dir.clone(), startup.port);
    if let Err(err) = pid_manager.acquire() {
        logging::error(err.to_string());
        eprintln!("{err}");
        return 1;
    }

    pid::install_exit_handler();

    #[cfg(target_os = "linux")]
    {
        if let Err(err) = gtk::init() {
            logging::error(format!("GTK 初始化失败: {err}"));
            pid_manager.shutdown();
            return 1;
        }
    }

    let event_loop = match EventLoop::new() {
        Ok(event_loop) => event_loop,
        Err(err) => {
            logging::error(format!("创建 EventLoop 失败: {err}"));
            pid_manager.shutdown();
            return 1;
        }
    };

    let mut app = App::new(
        debug,
        startup,
        pid_manager,
        work_dir,
        static_serve,
        window_mode,
        options.watch,
    );
    if !app.has_startup_error() {
        if let Err(err) = app.start_runtime() {
            logging::error(format!("启动本地服务失败: {err}"));
            // 显式指定外部页面时，cyctron 失败只告警，不阻断加载。
            if app.is_local() {
                app.set_runtime_error(err);
            }
        }
    }

    let code = match event_loop.run_app(&mut app) {
        Ok(()) => 0,
        Err(err) => {
            logging::error(format!("事件循环异常: {err}"));
            1
        }
    };

    app.shutdown();
    logging::info("已退出");
    code
}

/// 选择浏览器后端。
///
/// Linux ARM64 默认使用 Chromium（板厂 rkmpp 版本），以规避 WebKitGTK
/// 在 RK3588/Panfrost 上的 DMABUF 视频渲染问题；其他平台保持 WebKit。
/// `SCREEN_BROWSER=webkit` 可在 ARM64 上回退；带 clis 调试参数时也走 WebKit 路径。
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
fn run_platform(
    debug: bool,
    work_dir: PathBuf,
    url: Option<String>,
    static_serve: bool,
    options: RuntimeOptions,
) -> i32 {
    let backend = std::env::var("SCREEN_BROWSER").unwrap_or_default();
    if backend.eq_ignore_ascii_case("webkit") || options.watch || options.size.is_some() {
        return run_app(debug, work_dir, url, static_serve, options);
    }
    core::chromium::run(debug, work_dir, url, static_serve)
}

#[cfg(not(all(target_os = "linux", target_arch = "aarch64")))]
fn run_platform(
    debug: bool,
    work_dir: PathBuf,
    url: Option<String>,
    static_serve: bool,
    options: RuntimeOptions,
) -> i32 {
    run_app(debug, work_dir, url, static_serve, options)
}

/// 注册 Xlib 错误钩子，吞掉 webkit 与 winit 共用 GLX 时产生的 GLXBadWindow(170)。
///
/// 这类错误多为异步产生（窗口销毁/焦点切换时），会污染 winit 的下一次同步请求，
/// 表现为 `Failed to focus input context: XError { GLXBadWindow }` 并直接 panic。
/// wry 官方 winit 示例同样用该钩子忽略 170。
#[cfg(target_os = "linux")]
fn register_x11_error_hook() {
    /// Xlib 的 `XErrorEvent`（与 libX11 的 C 布局一致）。
    #[repr(C)]
    struct XErrorEvent {
        type_: std::ffi::c_int,
        display: *mut std::ffi::c_void,
        resourceid: std::ffi::c_ulong,
        serial: std::ffi::c_ulong,
        error_code: std::ffi::c_uchar,
        request_code: std::ffi::c_uchar,
        minor_code: std::ffi::c_uchar,
    }

    winit::platform::x11::register_xlib_error_hook(Box::new(|_display, event| {
        if event.is_null() {
            return false;
        }
        // GLXBadWindow = 170
        let code = unsafe { (*(event as *const XErrorEvent)).error_code };
        code == 170
    }));
}

fn main() {
    // 必须在任何 X11 / GLX 初始化之前注册。
    #[cfg(target_os = "linux")]
    register_x11_error_hook();

    let args = Args::parse();
    let Args {
        command,
        work_dir,
        url,
        static_serve,
        size,
        watch,
    } = args;

    let work_dir = paths::resolve_work_dir(work_dir.as_deref());

    if matches!(command, Some(Commands::Stop)) {
        if let Err(err) = logging::init(&work_dir) {
            eprintln!("日志初始化失败: {err}");
        }
        match pid::stop_running_instance(&work_dir) {
            Ok(true) => println!("已停止正在运行的实例"),
            Ok(false) => println!("没有正在运行的实例"),
            Err(err) => {
                eprintln!("停止失败: {err}");
                std::process::exit(1);
            }
        }
        return;
    }

    let mut debug = matches!(command, Some(Commands::Debug));
    let mut watch = watch || env_flag("SCREEN_WATCH");

    if let Some(Commands::Clis { command }) = command.as_ref() {
        match command {
            ClisCommand::Watch => {
                debug = true;
                watch = true;
            }
            other => {
                if let Err(err) = logging::init(&work_dir) {
                    eprintln!("日志初始化失败: {err}");
                }
                match clis::send_cli_command(&work_dir, other) {
                    Ok(message) => {
                        logging::info(&message);
                        println!("{message}");
                    }
                    Err(err) => {
                        logging::error(format!("调试命令失败: {err}"));
                        eprintln!("{err}");
                        std::process::exit(2);
                    }
                }
                return;
            }
        }
    }

    let url = match resolve_url(url) {
        Ok(url) => url,
        Err(err) => {
            eprintln!("{err}");
            std::process::exit(2);
        }
    };

    let requested_size = match clis::parse_requested_size(size.as_deref()) {
        Ok(size) => size,
        Err(err) => {
            eprintln!("{err}");
            std::process::exit(2);
        }
    };

    let static_serve = static_serve || env_flag("SCREEN_STATIC");
    let options = RuntimeOptions {
        size: requested_size,
        watch,
    };
    let code = run_platform(debug, work_dir, url, static_serve, options);
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_url() {
        assert!(resolve_url(Some("file:///etc/passwd".to_string())).is_err());
        assert!(resolve_url(Some("http://localhost:5173".to_string())).is_ok());
    }

    #[test]
    fn no_explicit_url_uses_local_config() {
        // 未传 --url / SCREEN_URL 时不回退到公网地址，交给 screen.json 解析。
        assert_eq!(resolve_url(None).unwrap(), None);
    }
}
