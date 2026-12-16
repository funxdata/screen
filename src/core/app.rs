use crate::application::browser;
use crate::clis::{channel, window as clis_window};
use crate::core::config::{self, Startup};
use crate::core::logging;
use crate::core::net;
use crate::core::paths;
use crate::core::pid::{self, CyctronEvent, PidManager};
use crate::core::static_server::{self, StaticServer};
use crate::core::web_watch::WebWatch;
use crate::platform::{self, WindowMode};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::keyboard::{Key, ModifiersState};
use winit::window::{Fullscreen, Window, WindowId, WindowLevel};
use wry::WebView;

/// 运行中调试命令的轮询间隔。
const CLIS_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// 子进程状态轮询间隔。事件循环本身以约 60Hz 唤醒，轮询做节流。
const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// 等待本地服务就绪的上限。
const READY_TIMEOUT: Duration = Duration::from_secs(10);

/// 本地服务探测间隔。
const READY_INTERVAL: Duration = Duration::from_millis(100);

/// 等待本地 cyctron 就绪后再加载的页面。
struct PendingLoad {
    url: String,
    deadline: Instant,
    next_probe: Instant,
    /// 是否需要确认 cyctron 返回了 screen 生成的入口。
    verify_entry: bool,
    started: Instant,
}

pub struct App {
    window: Option<Window>,
    webview: Option<WebView>,
    debug: bool,
    startup: Startup,
    pending: Option<PendingLoad>,
    pid: PidManager,
    work_dir: PathBuf,
    /// 强制使用内置静态服务（`--static` / `SCREEN_STATIC`），不启动 cyctron。
    static_serve: bool,
    /// 本进程启动的内置静态服务；shutdown 时停止。
    static_server: Option<StaticServer>,
    runtime_error: Option<String>,
    /// 启动后仍有几帧需要主动聚焦（只做一次，帮助窗口拿到键盘焦点）。
    focus_frames: u32,
    last_poll: Instant,
    /// 当前修饰键状态，用于识别 Ctrl+Q 退出快捷键。
    modifiers: ModifiersState,
    /// 当前窗口形态；clis 调试命令可实时调整。
    window_mode: WindowMode,
    /// core 大屏全屏锁定：隐藏光标、置顶并忽略关闭请求，clis 不允许退出全屏。
    kiosk: bool,
    webview_options: browser::WebViewOptions,
    last_clis_poll: Instant,
    last_window_size: Option<(u32, u32)>,
    /// 本地 web 目录的代码文件监视器；文件变动后自动刷新页面。
    web_watch: Option<WebWatch>,
}

impl App {
    pub fn new(
        debug: bool,
        startup: Startup,
        pid: PidManager,
        work_dir: PathBuf,
        static_serve: bool,
        window_mode: WindowMode,
        watch: bool,
    ) -> Self {
        // 只有 core 的 start 形态进入 kiosk；设计软件窗口与 debug 均可关闭。
        let kiosk = !debug && window_mode == WindowMode::Fullscreen;
        // 本地项目模式：监视 `<work-dir>/web` 下的代码文件，变动后自动刷新页面。
        let web_watch = if startup.local {
            Some(WebWatch::new(paths::web_root(&work_dir)))
        } else {
            None
        };
        Self {
            window: None,
            webview: None,
            debug,
            startup,
            pending: None,
            pid,
            work_dir,
            static_serve,
            static_server: None,
            runtime_error: None,
            focus_frames: 5,
            last_poll: Instant::now(),
            modifiers: ModifiersState::empty(),
            window_mode,
            kiosk,
            webview_options: browser::WebViewOptions {
                enable_devtools: debug || watch,
                monitor: watch,
            },
            last_clis_poll: Instant::now(),
            last_window_size: None,
            web_watch,
        }
    }

    /// 启动本地运行时。失败时记录错误，窗口仍会打开并显示错误页。
    ///
    /// 本地页面优先使用 cyctron；以下情况改用内置静态服务直接托管
    /// `<work-dir>/web`（不启动 cyctron 进程）：
    /// - 显式 `--static` / `SCREEN_STATIC`；
    /// - 工作目录与可执行文件目录均找不到 cyctron（兼容当前系统/调试场景）。
    pub fn start_runtime(&mut self) -> Result<(), String> {
        if self.startup.local {
            let no_cyctron = paths::find_cyctron(&self.work_dir).is_none();
            if self.static_serve || no_cyctron {
                if no_cyctron && !self.static_serve {
                    logging::warn("未找到 cyctron，回退到内置静态服务");
                }
                logging::info(format!(
                    "使用内置静态服务: http://127.0.0.1:{}/index.html（不启动 cyctron）",
                    self.startup.port
                ));
                let server = static_server::start(&self.work_dir, self.startup.port)?;
                self.static_server = Some(server);
                return Ok(());
            }
        }
        self.pid.start_cyctron()
    }

    pub fn has_startup_error(&self) -> bool {
        self.startup.error.is_some()
    }

    /// 当前页面是否由本地 cyctron 提供。
    pub fn is_local(&self) -> bool {
        self.startup.local
    }

    pub fn set_runtime_error(&mut self, message: String) {
        self.runtime_error = Some(message);
    }

    /// 统一退出清理，幂等。
    pub fn shutdown(&mut self) {
        if let Some(mut server) = self.static_server.take() {
            server.shutdown();
        }
        self.pid.shutdown();
    }

    /// 是否为退出快捷键（Ctrl+Q，兼容 macOS 的 Command+Q）。
    fn is_quit_shortcut(&self, event: &KeyEvent) -> bool {
        if event.state != ElementState::Pressed || event.repeat {
            return false;
        }
        let ctrl_or_cmd = self.modifiers.control_key() || self.modifiers.super_key();
        if !ctrl_or_cmd {
            return false;
        }
        matches!(&event.logical_key, Key::Character(ch)
            if ch.as_str().eq_ignore_ascii_case("q"))
    }

    fn sync_bounds(&self) {
        let (Some(window), Some(webview)) = (self.window.as_ref(), self.webview.as_ref()) else {
            return;
        };

        let want = browser::window_rect(window);
        match webview.bounds() {
            Ok(current) if current == want => {}
            _ => {
                let _ = webview.set_bounds(want);
            }
        }
    }

    fn show_error(&mut self, message: &str) {
        self.pending = None;
        let Some(window) = self.window.as_ref() else {
            return;
        };

        match browser::create_error_webview(Some(window), message, self.webview_options) {
            Ok(view) => self.webview = Some(view),
            Err(err) => logging::error(err),
        }
    }

    /// 开始等待本地服务就绪。
    fn arm_pending(&mut self) {
        if !self.startup.local {
            return;
        }
        let now = Instant::now();
        self.pending = Some(PendingLoad {
            url: self.startup.url.clone(),
            deadline: now + READY_TIMEOUT,
            next_probe: now,
            verify_entry: self.startup.verify_entry,
            started: now,
        });
    }

    /// 轮询本地服务；就绪后加载页面，超时/自检失败显示错误页。
    fn poll_pending(&mut self, now: Instant) {
        let Some(mut pending) = self.pending.take() else {
            return;
        };

        if now < pending.next_probe {
            self.pending = Some(pending);
            return;
        }

        let port = self.startup.port;
        if !net::port_ready(port) {
            if now >= pending.deadline {
                let message = format!(
                    "本地服务在 {} 秒内未就绪（127.0.0.1:{port}），请检查 cyctron/内置静态服务与 logs/screen.log。",
                    READY_TIMEOUT.as_secs()
                );
                logging::error(&message);
                self.show_error(&message);
                return;
            }
            pending.next_probe = now + READY_INTERVAL;
            self.pending = Some(pending);
            return;
        }

        if pending.verify_entry {
            match net::http_contains(port, "/index.html", config::INDEX_MARKER) {
                Ok(true) => {}
                Ok(false) => {
                    let message = format!(
                        "cyctron 未返回 screen 生成的 web/index.html（127.0.0.1:{port}）。\
                         请升级到支持磁盘入口的 cyctron 版本。"
                    );
                    logging::error(&message);
                    self.show_error(&message);
                    return;
                }
                Err(err) => {
                    // 端口刚就绪时偶尔读不到响应，继续在超时窗口内重试。
                    if now >= pending.deadline {
                        logging::error(format!("本地入口自检失败: {err}"));
                        self.show_error(&format!("本地入口自检失败: {err}"));
                        return;
                    }
                    logging::warn(format!("本地入口自检重试: {err}"));
                    pending.next_probe = now + READY_INTERVAL;
                    self.pending = Some(pending);
                    return;
                }
            }
        }

        let elapsed = now.saturating_duration_since(pending.started);
        logging::info(format!(
            "本地服务就绪（{} ms），加载 {}",
            elapsed.as_millis(),
            pending.url
        ));

        let Some(webview) = self.webview.as_ref() else {
            return;
        };
        if let Err(err) = webview.load_url(&pending.url) {
            let message = format!("加载页面失败: {err}");
            logging::error(&message);
            self.show_error(&message);
        }
    }

    /// 轮询 web 目录的代码文件变动；检测到变化后自动重新加载页面。
    fn poll_web_watch(&mut self, now: Instant) {
        if self.pending.is_some() || self.startup.error.is_some() || self.startup.url.is_empty() {
            return;
        }
        let Some(watcher) = self.web_watch.as_mut() else {
            return;
        };
        if !watcher.poll(now) {
            return;
        }
        let Some(webview) = self.webview.as_ref() else {
            return;
        };
        match webview.load_url(&self.startup.url) {
            Ok(()) => logging::info(format!(
                "[watch] 检测到 web 代码变动，自动刷新页面: {}",
                self.startup.url
            )),
            Err(err) => logging::error(format!("[watch] 自动刷新页面失败: {err}")),
        }
    }

    /// 消费运行中实例的调试命令（`screen clis ...`）。
    fn poll_clis_commands(&mut self, now: Instant) {
        if now.duration_since(self.last_clis_poll) < CLIS_POLL_INTERVAL {
            return;
        }
        self.last_clis_poll = now;

        for line in channel::drain(&self.work_dir) {
            match channel::parse(&line) {
                Ok(command) => self.apply_runtime_command(command),
                Err(err) => logging::warn(format!("[clis] 忽略无效命令 `{line}`: {err}")),
            }
        }
    }

    fn apply_runtime_command(&mut self, command: channel::RuntimeCommand) {
        use channel::RuntimeCommand;

        match command {
            RuntimeCommand::Size(size) => {
                if self.kiosk {
                    logging::warn("[clis] 当前为 core 全屏形态，必须保持全屏，忽略尺寸调整");
                    return;
                }
                let Some(window) = self.window.as_ref() else {
                    return;
                };
                let _ = window
                    .request_inner_size(LogicalSize::new(size.width as f64, size.height as f64));
                self.window_mode = WindowMode::Windowed(size);
                logging::info(format!("[clis] 窗口大小调整为 {size}"));
            }
            RuntimeCommand::Fullscreen => {
                if self.window_mode == WindowMode::Fullscreen {
                    return;
                }
                let Some(window) = self.window.as_ref() else {
                    return;
                };
                window.set_fullscreen(Some(Fullscreen::Borderless(None)));
                self.window_mode = WindowMode::Fullscreen;
                logging::info("[clis] 已切换到全屏");
            }
            RuntimeCommand::Windowed(size) => {
                if self.kiosk {
                    logging::warn("[clis] 当前为 core 全屏形态，必须保持全屏，忽略退出全屏");
                    return;
                }
                let Some(window) = self.window.as_ref() else {
                    return;
                };
                let size = size.unwrap_or(clis_window::DEFAULT_SOFT_SIZE);
                window.set_fullscreen(None);
                let _ = window
                    .request_inner_size(LogicalSize::new(size.width as f64, size.height as f64));
                self.window_mode = WindowMode::Windowed(size);
                logging::info(format!("[clis] 已退出全屏，窗口大小 {size}"));
            }
            RuntimeCommand::Reload => {
                let Some(webview) = self.webview.as_ref() else {
                    return;
                };
                if self.startup.url.is_empty() {
                    logging::warn("[clis] 当前没有可加载的页面地址，忽略重新加载");
                    return;
                }
                match webview.load_url(&self.startup.url) {
                    Ok(()) => logging::info(format!("[clis] 重新加载页面: {}", self.startup.url)),
                    Err(err) => logging::error(format!("[clis] 重新加载页面失败: {err}")),
                }
            }
            RuntimeCommand::Devtools => {
                if !self.webview_options.enable_devtools {
                    logging::warn(
                        "[clis] 当前实例未启用 DevTools（请使用 debug 或 clis watch 启动）",
                    );
                    return;
                }
                if let Some(webview) = self.webview.as_ref() {
                    webview.open_devtools();
                    logging::info("[clis] 已打开 DevTools");
                }
            }
            RuntimeCommand::Eval(script) => {
                let Some(webview) = self.webview.as_ref() else {
                    return;
                };
                match webview.evaluate_script(&script) {
                    Ok(()) => logging::info(format!("[clis] 已执行脚本: {script}")),
                    Err(err) => logging::error(format!("[clis] 执行脚本失败: {err}")),
                }
            }
            RuntimeCommand::Quit => {
                logging::info("[clis] 收到退出命令，准备退出");
                pid::request_exit();
            }
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        self.window = platform::create_window(event_loop, self.window_mode);

        if self.kiosk {
            if let Some(window) = self.window.as_ref() {
                window.set_cursor_visible(false);
                window.set_window_level(WindowLevel::AlwaysOnTop);
            }
        }

        if let Some(error) = self
            .startup
            .error
            .clone()
            .or_else(|| self.runtime_error.clone())
        {
            self.show_error(&error);
        } else if self.startup.local {
            // 先显示占位页，等 cyctron 端口就绪后再加载真实页面。
            match browser::create_loading_webview(self.window.as_ref(), self.webview_options) {
                Ok(view) => self.webview = Some(view),
                Err(err) => {
                    logging::error(&err);
                    self.show_error(&err);
                }
            }
            self.arm_pending();
        } else {
            match browser::create_webview(
                self.window.as_ref(),
                &self.startup.url,
                self.webview_options,
            ) {
                Ok(view) => {
                    if self.debug {
                        view.open_devtools();
                    }
                    self.webview = Some(view);
                }
                Err(err) => {
                    logging::error(&err);
                    self.show_error(&err);
                }
            }
        }

        #[cfg(target_os = "linux")]
        {
            // Linux GTK 下 WebView 初始化必须 pump GTK 事件一次，避免闪烁
            while gtk::events_pending() {
                gtk::main_iteration_do(false);
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if Some(id) != self.window.as_ref().map(|window| window.id()) {
            return;
        }

        match event {
            WindowEvent::CloseRequested => {
                if self.kiosk {
                    logging::warn(
                        "忽略关闭请求：core 全屏形态请用 `screen stop`、Ctrl+Q 或退出信号",
                    );
                } else {
                    event_loop.exit();
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if self.is_quit_shortcut(&event) {
                    logging::info("收到 Ctrl+Q，准备退出");
                    event_loop.exit();
                }
            }
            WindowEvent::Resized(size) => {
                self.sync_bounds();
                if self.webview_options.monitor {
                    let key = (size.width, size.height);
                    if self.last_window_size != Some(key) {
                        self.last_window_size = Some(key);
                        logging::info(format!(
                            "[clis] 窗口尺寸变化: {}x{}",
                            size.width, size.height
                        ));
                    }
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        #[cfg(target_os = "linux")]
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }

        if pid::exit_requested() {
            logging::info("收到退出信号，准备退出");
            event_loop.exit();
            return;
        }

        self.sync_bounds();
        self.poll_clis_commands(Instant::now());

        if self.focus_frames > 0 {
            if let Some(window) = self.window.as_ref() {
                window.focus_window();
            }
            self.focus_frames -= 1;
        }

        let now = Instant::now();
        self.poll_pending(now);
        self.poll_web_watch(now);

        if now.duration_since(self.last_poll) >= POLL_INTERVAL {
            self.last_poll = now;
            match self.pid.poll(now) {
                CyctronEvent::Restarted => {
                    logging::info("cyctron 已恢复，等待端口就绪后重新加载页面");
                    if self.startup.local {
                        self.arm_pending();
                    } else if let Some(webview) = self.webview.as_ref() {
                        let _ = webview.load_url(&self.startup.url);
                    }
                }
                CyctronEvent::GaveUp => {
                    self.show_error(
                        "本地运行时 cyctron 多次启动失败，请检查安装与 logs/screen.log。",
                    );
                }
                CyctronEvent::None => {}
            }
        }

        // wry 在 Linux 下依赖 GTK 主循环推进 webkit 的帧时钟；若使用
        // `ControlFlow::Wait`，空闲时 `about_to_wait` 不再被调用，页面会
        // 卡住直到下一次输入。持续以 WaitUntil 唤醒保证空闲时也在 pump。
        event_loop.set_control_flow(ControlFlow::WaitUntil(
            Instant::now() + Duration::from_millis(16),
        ));
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.shutdown();
    }
}
