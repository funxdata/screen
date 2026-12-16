use crate::clis::monitor;
use crate::core::logging;
use crate::core::pid;
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::window::Window;
use wry::{NewWindowResponse, PageLoadEvent, Rect, WebView, WebViewBuilder};

/// kiosk 形态下注入的约束与退出快捷键：禁用右键菜单与缩放，Ctrl+Q（macOS 为 Cmd+Q）请求退出。
///
/// 脚本会注入主 frame 与所有 iframe：
/// - 有原生 IPC 时直接 `window.ipc.postMessage('quit')`；
/// - 没有（Linux WebKitGTK 的 iframe 不注入 `window.ipc`）时用 `postMessage`
///   逐级向父 frame 转发，直到顶层 frame 经 IPC 通知宿主。
const KIOSK_SCRIPT: &str = r#"
(function () {
    if (window.__SCREEN_KIOSK_READY__) return;
    window.__SCREEN_KIOSK_READY__ = true;

    const QUIT_TOKEN = '__SCREEN_QUIT__';
    const forward = function (message) {
        if (window.ipc && window.ipc.postMessage) {
            window.ipc.postMessage(message);
        } else if (window.parent && window.parent !== window) {
            window.parent.postMessage(message, '*');
        }
    };

    window.addEventListener('message', event => {
        if (typeof event.data !== 'string') return;
        if (event.data === QUIT_TOKEN) {
            forward('quit');
        } else if (event.data.startsWith('__SCREEN_CLIS__')) {
            forward(event.data);
        }
    }, true);

    document.addEventListener('contextmenu', event => event.preventDefault(), true);
    window.addEventListener('wheel', event => {
        if (event.ctrlKey) event.preventDefault();
    }, { passive: false });
    window.addEventListener('keydown', event => {
        if (event.ctrlKey && ['+', '-', '=', '0'].includes(event.key)) {
            event.preventDefault();
        }
        // `event.code` 不依赖键盘布局、大小写与输入法；Alt 组合键留给系统。
        const isQ = event.code === 'KeyQ' || event.key === 'q' || event.key === 'Q';
        if ((event.ctrlKey || event.metaKey) && !event.altKey && isQ) {
            event.preventDefault();
            event.stopPropagation();
            forward('quit');
        }
    }, true);
})();
"#;

/// 计算 WebView 应占的窗口矩形。
///
/// 使用 `outer_size()` 而不是 `inner_size()`：全屏时 GNOME 的 `inner_size()`
/// 会按工作区（`_NET_WORKAREA`，扣掉 32px 顶栏）返回 1920x1048，而窗口本身是
/// 1920x1080，用内部尺寸会让 WebView 底部空出 32px 黑条。
pub fn window_rect(window: &Window) -> Rect {
    let size = window.outer_size().to_logical::<u32>(window.scale_factor());
    Rect {
        position: LogicalPosition::new(0, 0).into(),
        size: LogicalSize::new(size.width.max(1), size.height.max(1)).into(),
    }
}

/// 仅接受 http / https 地址。
pub fn is_supported_url(url: &str) -> bool {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://")) && origin_of(trimmed).is_some()
}

/// 提取 `scheme://host[:port]`，用于同源判断。
pub fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }

    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() {
        return None;
    }

    Some(format!(
        "{}://{}",
        scheme.to_ascii_lowercase(),
        authority.to_ascii_lowercase()
    ))
}

/// 只允许在配置页面的同源范围内导航；`about:blank` 放行。
pub fn is_allowed_navigation(target: &str, base: &str) -> bool {
    if target == "about:blank" {
        return true;
    }

    match (origin_of(target), origin_of(base)) {
        (Some(target), Some(base)) => target == base,
        _ => false,
    }
}

/// WebView 调试选项：是否启用 DevTools 与实时监听。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WebViewOptions {
    pub enable_devtools: bool,
    pub monitor: bool,
}

/// 处理页面 IPC：`quit` 退出快捷键与 clis 监听事件，未知消息忽略。
fn handle_ipc(request: wry::http::Request<String>) {
    let body = request.body();
    if monitor::log_message(body) {
        return;
    }
    if body.trim() == "quit" {
        logging::info("收到 Ctrl+Q 快捷键，准备退出");
        pid::request_exit();
    }
}

/// 为 builder 挂上统一 IPC、kiosk 快捷键脚本与可选的实时监听回调。
///
/// 所有 WebView（主页面、占位页、错误页）都必须走这里：本地模式下先创建的
/// 占位页没有 kiosk 脚本时，后续 load_url 导航不会补注入，Linux WebKit 下
/// Ctrl+Q 会失效。
fn with_clis_support<'a>(
    mut builder: WebViewBuilder<'a>,
    options: WebViewOptions,
) -> WebViewBuilder<'a> {
    builder = builder
        // 关闭快捷键与监听必须覆盖 iframe：`with_initialization_script` 默认只注入主 frame。
        .with_initialization_script_for_main_only(KIOSK_SCRIPT, false)
        .with_ipc_handler(handle_ipc);

    if options.monitor {
        builder = builder
            .with_initialization_script_for_main_only(monitor::script(), false)
            .with_on_page_load_handler(|event, url| {
                let stage = match event {
                    PageLoadEvent::Started => "开始加载页面",
                    PageLoadEvent::Finished => "页面加载完成",
                };
                logging::info(format!("[clis] {stage}: {url}"));
            })
            .with_document_title_changed_handler(|title| {
                logging::info(format!("[clis] 页面标题: {title}"));
            });
    }

    if options.enable_devtools {
        builder = builder.with_devtools(true);
    }

    builder
}

/// 在 Linux 上直接监听 WebKitGTK 控件的原生按键事件。
///
/// 页面 JS 捕获可能被输入法、iframe 注入限制或页面脚本干扰；GTK 层监听在
/// X11 与 Wayland 下都有效，只要 WebView 收到键盘焦点就能触发退出。
#[cfg(target_os = "linux")]
fn install_native_shortcuts(webview: &WebView) {
    use gtk::prelude::WidgetExt;
    use wry::WebViewExtUnix;

    let widget = webview.webview();
    widget.connect_key_press_event(|_, event| {
        let state = event.state();
        let key = event.keyval();
        let is_q = key == gtk::gdk::keys::constants::q
            || key == gtk::gdk::keys::constants::Q
            || key
                .to_unicode()
                .is_some_and(|ch| ch.eq_ignore_ascii_case(&'q'));
        if state.contains(gtk::gdk::ModifierType::CONTROL_MASK) && is_q {
            logging::info("收到 Ctrl+Q（GTK 原生按键），准备退出");
            pid::request_exit();
            gtk::glib::Propagation::Stop
        } else {
            gtk::glib::Propagation::Proceed
        }
    });
}

#[cfg(not(target_os = "linux"))]
fn install_native_shortcuts(_webview: &WebView) {}

/// 创建 WebView。失败时返回可读错误，由调用方决定是否展示错误页。
pub fn create_webview(
    window: Option<&Window>,
    url: &str,
    options: WebViewOptions,
) -> Result<WebView, String> {
    let window = window.ok_or_else(|| "窗口尚未创建".to_string())?;
    let allowed_origin = url.to_string();

    let builder = WebViewBuilder::new()
        .with_initialization_script("window.IS_DESKTOP = true;")
        .with_bounds(window_rect(window))
        .with_url(url)
        .with_hotkeys_zoom(false)
        .with_navigation_handler(move |target| is_allowed_navigation(&target, &allowed_origin))
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny);
    let builder = with_clis_support(builder, options);

    let view = builder
        .build(window)
        .map_err(|err| format!("WebView 创建失败: {err}"))?;
    install_native_shortcuts(&view);
    Ok(view)
}

/// 创建本地服务启动期间的占位页。纯本地 HTML，不请求任何外部资源。
pub fn create_loading_webview(
    window: Option<&Window>,
    options: WebViewOptions,
) -> Result<WebView, String> {
    let window = window.ok_or_else(|| "窗口尚未创建".to_string())?;
    let builder = WebViewBuilder::new()
        .with_bounds(window_rect(window))
        .with_html(loading_html());
    let builder = with_clis_support(builder, options);
    let view = builder
        .build(window)
        .map_err(|err| format!("占位页创建失败: {err}"))?;
    install_native_shortcuts(&view);
    Ok(view)
}

/// 创建内置错误页，避免大屏只剩黑屏。
pub fn create_error_webview(
    window: Option<&Window>,
    message: &str,
    options: WebViewOptions,
) -> Result<WebView, String> {
    let window = window.ok_or_else(|| "窗口尚未创建".to_string())?;
    let builder = WebViewBuilder::new()
        .with_bounds(window_rect(window))
        .with_html(error_html(message));
    let builder = with_clis_support(builder, options);
    let view = builder
        .build(window)
        .map_err(|err| format!("错误页创建失败: {err}"))?;
    install_native_shortcuts(&view);
    Ok(view)
}

fn loading_html() -> String {
    r#"<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<title>screen</title>
<style>
  html, body { height: 100%; margin: 0; background: #111; color: #eee; }
  main { height: 100%; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 14px; font-family: system-ui, sans-serif; }
  .dot { width: 10px; height: 10px; border-radius: 50%; background: #38d9f5; animation: pulse 1.2s ease-in-out infinite; }
  p { color: #bbb; font-size: 14px; letter-spacing: .04em; }
  @keyframes pulse { 50% { opacity: .25; } }
</style>
</head>
<body>
<main>
  <div class="dot"></div>
  <p>正在启动本地服务…</p>
</main>
</body>
</html>"#
        .to_string()
}

fn error_html(message: &str) -> String {
    let message = escape_html(message);
    format!(
        r#"<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<title>screen 启动失败</title>
<style>
  html, body {{ height: 100%; margin: 0; background: #111; color: #eee; }}
  main {{ height: 100%; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 16px; font-family: system-ui, sans-serif; padding: 32px; box-sizing: border-box; }}
  h1 {{ font-size: 24px; margin: 0; }}
  p {{ max-width: 720px; text-align: center; line-height: 1.6; color: #bbb; }}
  code {{ background: #222; padding: 2px 6px; border-radius: 4px; }}
</style>
</head>
<body>
<main>
  <h1>screen 启动失败</h1>
  <p>{message}</p>
  <p>请检查 <code>logs/screen.log</code> 获取详细信息，修复后重启应用。</p>
</main>
</body>
</html>"#
    )
}

fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_http_urls() {
        assert!(is_supported_url("http://127.0.0.1:44944"));
        assert!(is_supported_url("https://www.funxdata.com/"));
    }

    #[test]
    fn rejects_other_schemes() {
        assert!(!is_supported_url("file:///etc/passwd"));
        assert!(!is_supported_url("javascript:alert(1)"));
        assert!(!is_supported_url("https://"));
        assert!(!is_supported_url(""));
    }

    #[test]
    fn extracts_origin() {
        assert_eq!(
            origin_of("https://www.funxdata.com/a/b?c=1"),
            Some("https://www.funxdata.com".to_string())
        );
        assert_eq!(
            origin_of("http://127.0.0.1:44944/"),
            Some("http://127.0.0.1:44944".to_string())
        );
        assert_eq!(origin_of("file:///tmp/a"), None);
    }

    #[test]
    fn navigation_is_same_origin_only() {
        let base = "https://www.funxdata.com/";
        assert!(is_allowed_navigation("https://www.funxdata.com/next", base));
        assert!(is_allowed_navigation("about:blank", base));
        assert!(!is_allowed_navigation("https://example.com/", base));
        assert!(!is_allowed_navigation("http://www.funxdata.com/", base));
    }

    #[test]
    fn escapes_error_message() {
        assert_eq!(
            escape_html("<script>&\"'"),
            "&lt;script&gt;&amp;&quot;&#39;"
        );
    }

    #[test]
    fn kiosk_script_handles_ctrl_q_quit() {
        assert!(KIOSK_SCRIPT.contains("forward('quit')"));
        assert!(KIOSK_SCRIPT.contains("window.ipc.postMessage(message)"));
        assert!(KIOSK_SCRIPT.contains("event.code === 'KeyQ'"));
        assert!(KIOSK_SCRIPT.contains("event.ctrlKey || event.metaKey"));
    }

    #[test]
    fn kiosk_script_forwards_quit_from_iframes() {
        assert!(KIOSK_SCRIPT.contains("__SCREEN_QUIT__"));
        assert!(KIOSK_SCRIPT.contains("window.parent.postMessage"));
        assert!(KIOSK_SCRIPT.contains("addEventListener('message'"));
        assert!(KIOSK_SCRIPT.contains("__SCREEN_CLIS__"));
    }
}
