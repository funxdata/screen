//! WebView 实时监听：注入脚本捕获 console / 错误 / 加载 / 尺寸等事件，
//! 经 IPC 回传宿主并写入日志。

use crate::core::logging;
use serde_json::Value;

/// IPC 消息前缀，用于与其它宿主消息（如 `quit`）区分。
pub const PREFIX: &str = "__SCREEN_CLIS__";

/// 注入到页面的监听脚本。所有上报都带前缀，由宿主 [`log_message`] 解析。
pub fn script() -> &'static str {
    r#"(function () {
  if (window.__SCREEN_CLIS_MONITOR__) return;
  window.__SCREEN_CLIS_MONITOR__ = true;
  var prefix = '__SCREEN_CLIS__';
  var send = function (payload) {
    try {
      var message = prefix + JSON.stringify(payload);
      if (window.ipc && window.ipc.postMessage) {
        window.ipc.postMessage(message);
      } else if (window.parent && window.parent !== window) {
        window.parent.postMessage(message, '*');
      }
    } catch (e) {}
  };
  var describe = function (value) {
    if (typeof value === 'string') return value;
    try { return JSON.stringify(value); } catch (e) { return String(value); }
  };
  ['log', 'info', 'warn', 'error', 'debug'].forEach(function (level) {
    var original = console[level];
    console[level] = function () {
      var args = Array.prototype.slice.call(arguments).map(describe);
      send({ kind: 'console', level: level, args: args });
      if (original) return original.apply(console, arguments);
    };
  });
  window.addEventListener('error', function (event) {
    send({
      kind: 'error',
      message: String(event.message || ''),
      source: event.filename ? String(event.filename) : null,
      line: event.lineno || 0,
      column: event.colno || 0
    });
  });
  window.addEventListener('unhandledrejection', function (event) {
    send({ kind: 'rejection', reason: describe(event.reason) });
  });
  var resizeTimer = null;
  var sendSize = function (kind) {
    send({
      kind: kind,
      url: String(location.href),
      title: String(document.title || ''),
      width: window.innerWidth || 0,
      height: window.innerHeight || 0,
      dpr: window.devicePixelRatio || 1
    });
  };
  document.addEventListener('DOMContentLoaded', function () { sendSize('dom-ready'); });
  window.addEventListener('load', function () { sendSize('load'); });
  window.addEventListener('resize', function () {
    if (resizeTimer) clearTimeout(resizeTimer);
    resizeTimer = setTimeout(function () { sendSize('resize'); }, 120);
  });
})();"#
}

/// 一条页面侧监听事件。
#[derive(Debug, Clone, PartialEq)]
pub enum MonitorEvent {
    Console {
        level: String,
        args: Vec<String>,
    },
    Error {
        message: String,
        source: Option<String>,
        line: u64,
        column: u64,
    },
    Rejection {
        reason: String,
    },
    Load {
        url: String,
        title: String,
        width: u64,
        height: u64,
        dpr: f64,
    },
    DomReady {
        title: String,
    },
    Resize {
        width: u64,
        height: u64,
        dpr: f64,
    },
}

/// 解析 IPC 消息体；不是监控消息或解析失败返回 `None`。
pub fn parse(body: &str) -> Option<MonitorEvent> {
    let json = body.strip_prefix(PREFIX)?;
    let value: Value = serde_json::from_str(json).ok()?;
    let kind = value.get("kind")?.as_str()?;

    match kind {
        "console" => {
            let level = value.get("level")?.as_str()?.to_string();
            let args = value
                .get("args")
                .and_then(Value::as_array)
                .map(|items| items.iter().map(json_to_text).collect())
                .unwrap_or_default();
            Some(MonitorEvent::Console { level, args })
        }
        "error" => Some(MonitorEvent::Error {
            message: value
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            source: value
                .get("source")
                .and_then(Value::as_str)
                .map(str::to_string),
            line: value.get("line").and_then(Value::as_u64).unwrap_or(0),
            column: value.get("column").and_then(Value::as_u64).unwrap_or(0),
        }),
        "rejection" => Some(MonitorEvent::Rejection {
            reason: value.get("reason").map(json_to_text).unwrap_or_default(),
        }),
        "load" => Some(MonitorEvent::Load {
            url: text_field(&value, "url"),
            title: text_field(&value, "title"),
            width: value.get("width").and_then(Value::as_u64).unwrap_or(0),
            height: value.get("height").and_then(Value::as_u64).unwrap_or(0),
            dpr: value.get("dpr").and_then(Value::as_f64).unwrap_or(1.0),
        }),
        "dom-ready" => Some(MonitorEvent::DomReady {
            title: text_field(&value, "title"),
        }),
        "resize" => Some(MonitorEvent::Resize {
            width: value.get("width").and_then(Value::as_u64).unwrap_or(0),
            height: value.get("height").and_then(Value::as_u64).unwrap_or(0),
            dpr: value.get("dpr").and_then(Value::as_f64).unwrap_or(1.0),
        }),
        _ => None,
    }
}

fn json_to_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn text_field(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// 事件对应的日志级别与格式化文本。
pub fn format(event: &MonitorEvent) -> (&'static str, String) {
    match event {
        MonitorEvent::Console { level, args } => {
            let log_level = match level.as_str() {
                "error" => "error",
                "warn" => "warn",
                _ => "info",
            };
            (
                log_level,
                format!("[clis] console.{level}: {}", args.join(" ")),
            )
        }
        MonitorEvent::Error {
            message,
            source,
            line,
            column,
        } => (
            "error",
            match source {
                Some(source) if !source.is_empty() => {
                    format!("[clis] 页面错误: {message}（{source}:{line}:{column}）")
                }
                _ => format!("[clis] 页面错误: {message}"),
            },
        ),
        MonitorEvent::Rejection { reason } => {
            ("error", format!("[clis] 未处理的 Promise 拒绝: {reason}"))
        }
        MonitorEvent::Load {
            url,
            title,
            width,
            height,
            dpr,
        } => (
            "info",
            format!("[clis] 页面加载完成: {title} {url}（{width}x{height} @{dpr}x）"),
        ),
        MonitorEvent::DomReady { title } => ("info", format!("[clis] DOM 就绪: {title}")),
        MonitorEvent::Resize { width, height, dpr } => {
            ("info", format!("[clis] 页面尺寸: {width}x{height} @{dpr}x"))
        }
    }
}

/// 解析并记录一条监听消息；返回是否为监控消息。
pub fn log_message(body: &str) -> bool {
    if !body.starts_with(PREFIX) {
        return false;
    }

    match parse(body) {
        Some(event) => {
            let (level, message) = format(&event);
            match level {
                "error" => logging::error(message),
                "warn" => logging::warn(message),
                _ => logging::info(message),
            }
        }
        None => logging::warn(format!("[clis] 无法解析监听消息: {body}")),
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_hooks_console_and_page_events() {
        let js = script();
        assert!(js.contains("__SCREEN_CLIS__"));
        assert!(js.contains("console[level]"));
        assert!(js.contains("unhandledrejection"));
        assert!(js.contains("window.ipc.postMessage"));
        assert!(js.contains("window.parent.postMessage"));
    }

    #[test]
    fn parses_console_and_errors() {
        let console =
            parse(r#"__SCREEN_CLIS__{"kind":"console","level":"warn","args":["hello",{"a":1}]}"#)
                .unwrap();
        assert_eq!(
            console,
            MonitorEvent::Console {
                level: "warn".to_string(),
                args: vec!["hello".to_string(), r#"{"a":1}"#.to_string()],
            }
        );
        assert_eq!(format(&console).0, "warn");

        let error = parse(
            r#"__SCREEN_CLIS__{"kind":"error","message":"boom","source":"http://localhost/app.js","line":12,"column":3}"#,
        )
        .unwrap();
        assert_eq!(
            format(&error),
            (
                "error",
                "[clis] 页面错误: boom（http://localhost/app.js:12:3）".to_string()
            )
        );

        let rejection = parse(r#"__SCREEN_CLIS__{"kind":"rejection","reason":"denied"}"#).unwrap();
        assert_eq!(
            rejection,
            MonitorEvent::Rejection {
                reason: "denied".to_string()
            }
        );
    }

    #[test]
    fn parses_load_and_resize_metrics() {
        let load = parse(
            r#"__SCREEN_CLIS__{"kind":"load","url":"http://127.0.0.1:44944/index.html","title":"大屏","width":800,"height":600,"dpr":1.5}"#,
        )
        .unwrap();
        assert_eq!(
            load,
            MonitorEvent::Load {
                url: "http://127.0.0.1:44944/index.html".to_string(),
                title: "大屏".to_string(),
                width: 800,
                height: 600,
                dpr: 1.5,
            }
        );

        let resize =
            parse(r#"__SCREEN_CLIS__{"kind":"resize","width":1024,"height":768,"dpr":2}"#).unwrap();
        assert_eq!(
            resize,
            MonitorEvent::Resize {
                width: 1024,
                height: 768,
                dpr: 2.0,
            }
        );
    }

    #[test]
    fn ignores_non_monitor_or_malformed_messages() {
        assert!(parse("quit").is_none());
        assert!(parse("__SCREEN_CLIS__{bad").is_none());
        assert!(parse(r#"__SCREEN_CLIS__{"kind":"unknown"}"#).is_none());
        assert!(!log_message("quit"));
    }
}
