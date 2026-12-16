//! Linux ARM64 的 Chromium kiosk 启动器。
//!
//! RK3588 等板卡上 WebKitGTK 的 DMABUF 视频渲染与 Panfrost 驱动不兼容：
//! 禁用 DMABUF 画面正常但 CPU 合成占用很高，启用 DMABUF 则视频蓝屏/白屏。
//! 因此 ARM64 默认改用板厂预装的 Chromium（rkmpp 版本）承载页面，
//! `screen` 退化为启动器与守护进程：
//!
//! - 单实例与 `screen stop` 仍由 `PidManager` / `run.pid` 负责；
//! - 启动并托管 cyctron，等待本地端口与入口就绪；
//! - 启动 Chromium，异常退出按 1s / 5s / 30s 退避重启；
//! - Chromium 输出写入 `<work-dir>/logs/chromium.log`。
//!
//! 设置 `SCREEN_BROWSER=webkit` 可在 ARM64 上回退到原来的 WebKit 渲染。

use crate::core::config;
use crate::core::logging;
use crate::core::net;
use crate::core::paths;
use crate::core::pid::{self, CyctronEvent, PidManager};
use crate::core::static_server::{self, StaticServer};
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Chromium 可执行文件候选，按顺序查找 PATH。
const BROWSER_CANDIDATES: [&str; 4] = [
    "chromium-browser",
    "chromium",
    "google-chrome",
    "google-chrome-stable",
];

const POLL_INTERVAL: Duration = Duration::from_secs(2);
const READY_TIMEOUT: Duration = Duration::from_secs(10);
const READY_INTERVAL: Duration = Duration::from_millis(100);
const MAX_RESTARTS: u32 = 3;
const BACKOFF_SECS: [u64; MAX_RESTARTS as usize] = [1, 5, 30];

/// 查找 Chromium。`SCREEN_CHROMIUM` 可指定绝对路径或命令名。
pub fn find_browser() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("SCREEN_CHROMIUM") {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Some(path);
        }
        if let Some(found) = find_in_path(&path) {
            return Some(found);
        }
    }

    for name in BROWSER_CANDIDATES {
        if let Some(found) = find_in_path(Path::new(name)) {
            return Some(found);
        }
    }
    None
}

fn find_in_path(name: &Path) -> Option<PathBuf> {
    if name.components().count() > 1 {
        return name.is_file().then(|| name.to_path_buf());
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// 构造 Chromium 参数。独立成纯函数便于单元测试。
pub fn build_args(url: &str, work_dir: &Path, debug: bool) -> Vec<String> {
    let mut args = Vec::new();
    if !debug {
        args.push("--kiosk".to_string());
    }
    args.extend([
        format!("--app={url}"),
        format!("--user-data-dir={}", work_dir.join("chromium").display()),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
        "--disable-infobars".to_string(),
        "--disable-session-crashed-bubble".to_string(),
        "--disable-features=Translate".to_string(),
        "--disable-pinch".to_string(),
        "--overscroll-history-navigation=0".to_string(),
        "--disable-background-timer-throttling".to_string(),
        "--disable-renderer-backgrounding".to_string(),
        "--disable-backgrounding-occluded-windows".to_string(),
    ]);
    if debug {
        args.push("--window-size=1280,800".to_string());
        args.push("--auto-open-devtools-for-tabs".to_string());
    }
    args
}

/// 运行 ARM64 Chromium 模式。
pub fn run(debug: bool, work_dir: PathBuf, url: Option<String>, static_serve: bool) -> i32 {
    if let Err(err) = logging::init(&work_dir) {
        eprintln!("日志初始化失败: {err}");
    }
    logging::install_panic_hook();
    logging::info(format!(
        "screen {} 启动，形态={}，浏览器=Chromium（Linux ARM64）",
        env!("CARGO_PKG_VERSION"),
        if debug { "debug" } else { "start" }
    ));
    logging::info(format!("工作目录: {}", work_dir.display()));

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

    let browser = match find_browser() {
        Some(browser) => browser,
        None => {
            let message = "未找到 Chromium（候选: chromium-browser / chromium / google-chrome）。\
                           请安装板厂 chromium 或设置 SCREEN_CHROMIUM；\
                           也可设置 SCREEN_BROWSER=webkit 回退 WebKit。";
            logging::error(message);
            pid_manager.shutdown();
            return 1;
        }
    };
    logging::info(format!("Chromium 路径: {}", browser.display()));

    let mut startup_error = startup.error.clone();
    let mut static_server_handle: Option<StaticServer> = None;
    if startup_error.is_none() {
        let use_static =
            startup.local && (static_serve || paths::find_cyctron(&work_dir).is_none());
        if use_static {
            logging::info(format!(
                "使用内置静态服务: http://127.0.0.1:{}/index.html（不启动 cyctron）",
                startup.port
            ));
            match static_server::start(&work_dir, startup.port) {
                Ok(server) => static_server_handle = Some(server),
                Err(err) => {
                    logging::error(format!("启动内置静态服务失败: {err}"));
                    startup_error = Some(err);
                }
            }
        } else if let Err(err) = pid_manager.start_cyctron() {
            logging::error(format!("启动 cyctron 失败: {err}"));
            // 显式指定外部页面时，cyctron 失败只告警，不阻断加载。
            if startup.local {
                startup_error = Some(err);
            }
        }

        if startup.local && startup_error.is_none() {
            if let Err(err) = wait_ready(startup.port, startup.verify_entry, &mut pid_manager) {
                logging::error(&err);
                startup_error = Some(err);
            }
        }
    }

    let mut page_url = startup.url.clone();
    if let Some(err) = startup_error {
        match write_error_page(&work_dir, &err) {
            Ok(path) => {
                page_url = format!("file://{}", path.display());
                logging::warn(format!("加载错误页: {page_url}"));
            }
            Err(write_err) => {
                logging::error(format!("写入错误页失败: {write_err}"));
                pid_manager.shutdown();
                return 1;
            }
        }
    }
    if page_url.is_empty() {
        page_url = "about:blank".to_string();
    }

    let mut runner = ChromiumRunner::new(browser, work_dir, page_url, debug);
    if let Err(err) = runner.start() {
        logging::error(format!("启动 Chromium 失败: {err}"));
        pid_manager.shutdown();
        return 1;
    }

    while !pid::exit_requested() {
        for line in crate::clis::channel::drain(&runner.work_dir) {
            match crate::clis::channel::parse(&line) {
                Ok(crate::clis::channel::RuntimeCommand::Quit) => {
                    logging::info("[clis] 收到退出命令，准备退出");
                    pid::request_exit();
                }
                Ok(_) => logging::warn(format!("[clis] Chromium 模式暂不支持命令: {line}")),
                Err(err) => logging::warn(format!("[clis] 忽略无效命令 `{line}`: {err}")),
            }
        }
        if pid::exit_requested() {
            break;
        }

        let now = Instant::now();
        match pid_manager.poll(now) {
            CyctronEvent::Restarted => logging::info("cyctron 已恢复"),
            CyctronEvent::GaveUp => logging::error("cyctron 连续重启失败"),
            CyctronEvent::None => {}
        }
        runner.poll(now);
        std::thread::sleep(POLL_INTERVAL);
    }

    runner.stop();
    drop(static_server_handle);
    pid_manager.shutdown();
    logging::info("已退出");
    0
}

fn wait_ready(port: u16, verify_entry: bool, pid: &mut PidManager) -> Result<(), String> {
    let deadline = Instant::now() + READY_TIMEOUT;
    loop {
        if pid::exit_requested() {
            return Err("启动过程中收到退出信号".to_string());
        }
        let _ = pid.poll(Instant::now());

        if net::port_ready(port) {
            if !verify_entry {
                return Ok(());
            }
            match net::http_contains(port, "/index.html", config::INDEX_MARKER) {
                Ok(true) => return Ok(()),
                Ok(false) => {
                    return Err(format!(
                        "cyctron 未返回 screen 生成的 web/index.html（127.0.0.1:{port}）。\
                         请升级到支持磁盘入口的 cyctron 版本。"
                    ));
                }
                Err(err) => {
                    if Instant::now() >= deadline {
                        return Err(format!("本地入口自检失败: {err}"));
                    }
                }
            }
        }

        if Instant::now() >= deadline {
            return Err(format!(
                "本地服务在 {} 秒内未就绪（127.0.0.1:{port}），请检查 cyctron 与 logs/screen.log。",
                READY_TIMEOUT.as_secs()
            ));
        }
        std::thread::sleep(READY_INTERVAL);
    }
}

fn write_error_page(work_dir: &Path, message: &str) -> Result<PathBuf, String> {
    let path = work_dir.join("screen-error.html");
    let html = format!(
        "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\">\
         <title>Screen 启动失败</title>\
         <style>body{{background:#111;color:#eee;font-family:sans-serif;padding:2rem;line-height:1.6}}\
         pre{{white-space:pre-wrap;background:#222;padding:1rem;border-radius:6px}}</style></head>\
         <body><h1>Screen 启动失败</h1><pre>{}</pre>\
         <p>详见 <code>logs/screen.log</code> 与 <code>logs/chromium.log</code>。</p></body></html>",
        escape_html(message)
    );
    std::fs::write(&path, html).map_err(|err| format!("写入 {} 失败: {err}", path.display()))?;
    Ok(path)
}

fn escape_html(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\'' => output.push_str("&#39;"),
            other => output.push(other),
        }
    }
    output
}

struct ChromiumRunner {
    exe: PathBuf,
    work_dir: PathBuf,
    url: String,
    debug: bool,
    child: Option<Child>,
    restarts: u32,
    restart_at: Option<Instant>,
}

impl ChromiumRunner {
    fn new(exe: PathBuf, work_dir: PathBuf, url: String, debug: bool) -> Self {
        Self {
            exe,
            work_dir,
            url,
            debug,
            child: None,
            restarts: 0,
            restart_at: None,
        }
    }

    fn start(&mut self) -> Result<(), String> {
        let log_dir = self.work_dir.join("logs");
        std::fs::create_dir_all(&log_dir)
            .map_err(|err| format!("创建 {} 失败: {err}", log_dir.display()))?;
        let log_path = log_dir.join("chromium.log");
        let log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .map_err(|err| format!("打开 {} 失败: {err}", log_path.display()))?;
        let stderr = log
            .try_clone()
            .map_err(|err| format!("复制 {} 句柄失败: {err}", log_path.display()))?;

        let mut command = Command::new(&self.exe);
        command
            .args(build_args(&self.url, &self.work_dir, self.debug))
            .current_dir(&self.work_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(stderr));

        let child = command
            .spawn()
            .map_err(|err| format!("无法启动 {}: {err}", self.exe.display()))?;
        logging::info(format!(
            "Chromium 已启动，pid={}，url={}",
            child.id(),
            self.url
        ));
        self.child = Some(child);
        self.restarts = 0;
        self.restart_at = None;
        Ok(())
    }

    fn poll(&mut self, now: Instant) {
        if let Some(child) = self.child.as_mut() {
            match child.try_wait() {
                Ok(Some(status)) => {
                    logging::warn(format!("Chromium 已退出: {status}"));
                    self.child = None;
                    self.schedule_restart(now);
                }
                Ok(None) => {}
                Err(err) => logging::warn(format!("查询 Chromium 状态失败: {err}")),
            }
        }

        if let Some(at) = self.restart_at {
            if now < at {
                return;
            }
            self.restart_at = None;
            match self.start() {
                Ok(()) => logging::info("Chromium 已重启"),
                Err(err) => {
                    logging::error(format!("Chromium 重启失败: {err}"));
                    self.schedule_restart(now);
                }
            }
        }
    }

    fn schedule_restart(&mut self, now: Instant) {
        if self.restarts >= MAX_RESTARTS {
            logging::error(format!("Chromium 连续 {MAX_RESTARTS} 次异常退出，停止重启"));
            self.restart_at = None;
            return;
        }
        let secs = BACKOFF_SECS[self.restarts as usize];
        self.restarts += 1;
        self.restart_at = Some(now + Duration::from_secs(secs));
        logging::warn(format!(
            "Chromium 将在 {secs}s 后重启（第 {} 次）",
            self.restarts
        ));
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            logging::info("停止 Chromium");
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_mode_uses_kiosk_and_app() {
        let args = build_args(
            "http://127.0.0.1:44944/index.html",
            Path::new("/tmp/screen"),
            false,
        );
        assert!(args.iter().any(|arg| arg == "--kiosk"));
        assert!(args
            .iter()
            .any(|arg| arg == "--app=http://127.0.0.1:44944/index.html"));
        assert!(args
            .iter()
            .any(|arg| arg.starts_with("--user-data-dir=") && arg.contains("chromium")));
        assert!(!args
            .iter()
            .any(|arg| arg == "--auto-open-devtools-for-tabs"));
    }

    #[test]
    fn debug_mode_opens_devtools_without_kiosk() {
        let args = build_args("http://localhost:5173", Path::new("/tmp/screen"), true);
        assert!(!args.iter().any(|arg| arg == "--kiosk"));
        assert!(args.iter().any(|arg| arg == "--window-size=1280,800"));
        assert!(args
            .iter()
            .any(|arg| arg == "--auto-open-devtools-for-tabs"));
    }

    #[test]
    fn escapes_error_page_content() {
        assert_eq!(
            escape_html("<script>&\"'"),
            "&lt;script&gt;&amp;&quot;&#39;"
        );
    }
}
