//! 运行中实例的调试命令通道。
//!
//! 客户端（`screen clis ...`）把命令追加到 `<work-dir>/.clis/cmd`，
//! 运行中的 App 轮询并消费该文件，实现不重启窗口的实时调节。

use crate::clis::window;
use crate::platform::WindowSize;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// 运行时命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeCommand {
    Size(WindowSize),
    Fullscreen,
    Windowed(Option<WindowSize>),
    Reload,
    Devtools,
    Eval(String),
    Quit,
}

/// 命令通道目录：`<work-dir>/.clis`。
pub fn channel_dir(work_dir: &Path) -> PathBuf {
    work_dir.join(".clis")
}

fn command_file(work_dir: &Path) -> PathBuf {
    channel_dir(work_dir).join("cmd")
}

/// 把命令编码为一行文本（`eval` 的脚本用 JSON 字符串转义，避免换行破坏行协议）。
pub fn encode(command: &RuntimeCommand) -> String {
    match command {
        RuntimeCommand::Size(size) => format!("size {size}"),
        RuntimeCommand::Fullscreen => "fullscreen".to_string(),
        RuntimeCommand::Windowed(None) => "windowed".to_string(),
        RuntimeCommand::Windowed(Some(size)) => format!("windowed {size}"),
        RuntimeCommand::Reload => "reload".to_string(),
        RuntimeCommand::Devtools => "devtools".to_string(),
        RuntimeCommand::Eval(script) => format!(
            "eval {}",
            serde_json::to_string(script).unwrap_or_else(|_| "\"\"".to_string())
        ),
        RuntimeCommand::Quit => "quit".to_string(),
    }
}

/// 解析一行命令文本。
pub fn parse(line: &str) -> Result<RuntimeCommand, String> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Err("空命令".to_string());
    }

    let (name, rest) = match trimmed.split_once(char::is_whitespace) {
        Some((name, rest)) => (name, rest.trim()),
        None => (trimmed, ""),
    };

    match name {
        "size" => Ok(RuntimeCommand::Size(window::parse_size(rest)?)),
        "fullscreen" => {
            if rest.is_empty() {
                Ok(RuntimeCommand::Fullscreen)
            } else {
                Err(format!("fullscreen 不接受参数: {rest}"))
            }
        }
        "windowed" => {
            if rest.is_empty() {
                Ok(RuntimeCommand::Windowed(None))
            } else {
                Ok(RuntimeCommand::Windowed(Some(window::parse_size(rest)?)))
            }
        }
        "reload" => {
            if rest.is_empty() {
                Ok(RuntimeCommand::Reload)
            } else {
                Err(format!("reload 不接受参数: {rest}"))
            }
        }
        "devtools" => {
            if rest.is_empty() {
                Ok(RuntimeCommand::Devtools)
            } else {
                Err(format!("devtools 不接受参数: {rest}"))
            }
        }
        "eval" => {
            let script: String = serde_json::from_str(rest)
                .map_err(|err| format!("eval 脚本需要 JSON 字符串: {err}"))?;
            if script.is_empty() {
                return Err("eval 脚本不能为空".to_string());
            }
            Ok(RuntimeCommand::Eval(script))
        }
        "quit" => {
            if rest.is_empty() {
                Ok(RuntimeCommand::Quit)
            } else {
                Err(format!("quit 不接受参数: {rest}"))
            }
        }
        other => Err(format!("未知调试命令: {other}")),
    }
}

/// 向运行中的实例发送一条命令；没有实例时命令会留在文件中，等下一次启动消费。
pub fn send(work_dir: &Path, command: &RuntimeCommand) -> Result<(), String> {
    let dir = channel_dir(work_dir);
    fs::create_dir_all(&dir).map_err(|err| format!("创建命令通道目录失败: {err}"))?;
    let line = encode(command);
    let path = command_file(work_dir);
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|err| format!("打开命令文件 {} 失败: {err}", path.display()))?;
    writeln!(file, "{line}").map_err(|err| format!("写入命令失败: {err}"))?;
    file.flush().map_err(|err| format!("刷新命令失败: {err}"))
}

/// 取出并消费当前待处理的命令行。读取后删除临时文件，写一半的命令会留到下一轮。
pub fn drain(work_dir: &Path) -> Vec<String> {
    let path = command_file(work_dir);
    if !path.is_file() {
        return Vec::new();
    }

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let staged = channel_dir(work_dir).join(format!("cmd.{}.{nanos}", std::process::id()));
    if fs::rename(&path, &staged).is_err() {
        // 客户端可能正打开文件追加，留到下一次轮询。
        return Vec::new();
    }

    let text = fs::read_to_string(&staged).unwrap_or_default();
    let _ = fs::remove_file(&staged);
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_and_parses_roundtrip() {
        let cases = [
            RuntimeCommand::Size(WindowSize::new(1280, 800)),
            RuntimeCommand::Fullscreen,
            RuntimeCommand::Windowed(None),
            RuntimeCommand::Windowed(Some(WindowSize::new(960, 600))),
            RuntimeCommand::Reload,
            RuntimeCommand::Devtools,
            RuntimeCommand::Eval("location.reload(\"a\\nb\")".to_string()),
            RuntimeCommand::Quit,
        ];
        for case in cases {
            let line = encode(&case);
            assert_eq!(parse(&line).unwrap(), case);
        }
    }

    #[test]
    fn rejects_unknown_or_malformed_commands() {
        assert!(parse("").is_err());
        assert!(parse("nope").is_err());
        assert!(parse("size 123").is_err());
        assert!(parse("reload now").is_err());
        assert!(parse("eval not-json").is_err());
        assert!(parse("eval \"\"").is_err());
    }

    #[test]
    fn send_and_drain_consumes_commands() {
        let dir = std::env::temp_dir().join(format!("screen-clis-channel-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        send(&dir, &RuntimeCommand::Size(WindowSize::new(1024, 600))).unwrap();
        send(&dir, &RuntimeCommand::Devtools).unwrap();

        let lines = drain(&dir);
        assert_eq!(
            lines,
            vec!["size 1024x600".to_string(), "devtools".to_string()]
        );
        assert!(drain(&dir).is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
