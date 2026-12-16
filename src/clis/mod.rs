//! `clis` 调试命令模块。
//!
//! 职责：
//! - 定义命令行参数与子命令（`clis size / watch / reload / devtools / eval / fullscreen / windowed`）；
//! - 窗口调试策略（design_soft 默认小窗、core 必须全屏、`--size` 覆盖）；
//! - 运行中实例的实时命令通道与 WebView 监听。

pub mod channel;
pub mod monitor;
pub mod window;

use crate::platform::WindowSize;
use clap::{Parser, Subcommand};
use std::path::Path;

#[derive(Parser)]
#[command(
    author = "screen",
    version = env!("CARGO_PKG_VERSION"),
    about = "digital screen desktop shell"
)]
pub struct Args {
    #[command(subcommand)]
    pub command: Option<Commands>,

    /// 工作目录：run.pid、logs 与 cyctron 都相对它解析（也可用 SCREEN_HOME）
    #[arg(long, global = true, value_name = "DIR")]
    pub work_dir: Option<std::path::PathBuf>,

    /// 页面地址（也可用 SCREEN_URL）；默认加载本地 web/index.html
    #[arg(long, global = true, value_name = "URL")]
    pub url: Option<String>,

    /// 使用内置静态服务加载本地 web（不启动 cyctron；也可用 SCREEN_STATIC=1）
    #[arg(long = "static", global = true)]
    pub static_serve: bool,

    /// 调试窗口大小，例如 1280x800（设计软件 / debug 生效；core 全屏形态忽略）
    #[arg(long, global = true, value_name = "WxH")]
    pub size: Option<String>,

    /// 实时监听 WebView 事件（console / 错误 / 加载 / 尺寸；也可用 SCREEN_WATCH=1）
    #[arg(long, global = true)]
    pub watch: bool,
}

#[derive(Subcommand)]
pub enum Commands {
    /// 大屏形态：core 必须全屏；设计软件使用可调窗口
    Start,
    /// 开发形态：普通窗口 + DevTools
    Debug,
    /// 停止正在运行的实例
    Stop,
    /// 调试命令：实时调节运行中的窗口与监听 WebView
    Clis {
        #[command(subcommand)]
        command: ClisCommand,
    },
}

#[derive(Subcommand)]
pub enum ClisCommand {
    /// 实时调整运行中窗口的大小（例如 screen clis size 1280x800）
    Size {
        /// 窗口尺寸 WxH
        size: String,
    },
    /// 以调试形态启动并实时监听 WebView 事件
    Watch,
    /// 通知运行中的实例重新加载页面
    Reload,
    /// 通知运行中的实例打开 DevTools
    Devtools,
    /// 在运行中的页面执行 JS
    Eval {
        /// 要执行的 JavaScript
        script: String,
    },
    /// 让运行中的实例进入全屏（core 始终全屏）
    Fullscreen,
    /// 让运行中的实例退出全屏，可同时指定窗口尺寸
    Windowed {
        /// 可选窗口尺寸 WxH
        size: Option<String>,
    },
    /// 通知运行中的实例优雅退出（等价 Ctrl+Q / screen stop）
    Quit,
}

/// 启动时的调试选项。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RuntimeOptions {
    pub size: Option<WindowSize>,
    pub watch: bool,
}

/// 解析命令行 `--size`。
pub fn parse_requested_size(input: Option<&str>) -> Result<Option<WindowSize>, String> {
    input.map(window::parse_size).transpose()
}

/// 把 `clis` 子命令发送给运行中的实例，返回给用户看的提示。
pub fn send_cli_command(work_dir: &Path, command: &ClisCommand) -> Result<String, String> {
    let (runtime, message) = match command {
        ClisCommand::Watch => {
            return Err("watch 是启动命令，不能通过命令通道发送".to_string());
        }
        ClisCommand::Size { size } => {
            let size = window::parse_size(size)?;
            (
                channel::RuntimeCommand::Size(size),
                format!("已发送调整窗口大小命令: {size}"),
            )
        }
        ClisCommand::Reload => (
            channel::RuntimeCommand::Reload,
            "已发送重新加载命令".to_string(),
        ),
        ClisCommand::Devtools => (
            channel::RuntimeCommand::Devtools,
            "已发送打开 DevTools 命令".to_string(),
        ),
        ClisCommand::Eval { script } => {
            if script.trim().is_empty() {
                return Err("eval 脚本不能为空".to_string());
            }
            (
                channel::RuntimeCommand::Eval(script.clone()),
                "已发送脚本执行命令".to_string(),
            )
        }
        ClisCommand::Fullscreen => (
            channel::RuntimeCommand::Fullscreen,
            "已发送进入全屏命令".to_string(),
        ),
        ClisCommand::Windowed { size } => {
            let size = size.as_deref().map(window::parse_size).transpose()?;
            let message = match size {
                Some(size) => format!("已发送退出全屏命令: {size}"),
                None => "已发送退出全屏命令".to_string(),
            };
            (channel::RuntimeCommand::Windowed(size), message)
        }
        ClisCommand::Quit => (channel::RuntimeCommand::Quit, "已发送退出命令".to_string()),
    };

    channel::send(work_dir, &runtime)?;
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_debug_with_size_and_watch() {
        let args = Args::try_parse_from([
            "screen",
            "debug",
            "--size",
            "1024x600",
            "--watch",
            "--url",
            "http://localhost:5173",
        ])
        .unwrap();
        assert!(matches!(args.command, Some(Commands::Debug)));
        assert_eq!(args.size.as_deref(), Some("1024x600"));
        assert!(args.watch);
        assert_eq!(args.url.as_deref(), Some("http://localhost:5173"));
    }

    #[test]
    fn parses_clis_commands() {
        let args = Args::try_parse_from(["screen", "clis", "size", "1280x800"]).unwrap();
        match args.command {
            Some(Commands::Clis {
                command: ClisCommand::Size { size },
            }) => assert_eq!(size, "1280x800"),
            _ => panic!("应解析为 clis size"),
        }

        let watch = Args::try_parse_from(["screen", "clis", "watch"]).unwrap();
        assert!(matches!(
            watch.command,
            Some(Commands::Clis {
                command: ClisCommand::Watch
            })
        ));

        let eval = Args::try_parse_from(["screen", "clis", "eval", "document.title"]).unwrap();
        match eval.command {
            Some(Commands::Clis {
                command: ClisCommand::Eval { script },
            }) => assert_eq!(script, "document.title"),
            _ => panic!("应解析为 clis eval"),
        }
    }

    #[test]
    fn parses_windowed_and_fullscreen() {
        let args = Args::try_parse_from(["screen", "clis", "windowed", "960x600"]).unwrap();
        match args.command {
            Some(Commands::Clis {
                command: ClisCommand::Windowed { size },
            }) => assert_eq!(size.as_deref(), Some("960x600")),
            _ => panic!("应解析为 clis windowed"),
        }

        let fullscreen = Args::try_parse_from(["screen", "clis", "fullscreen"]).unwrap();
        assert!(matches!(
            fullscreen.command,
            Some(Commands::Clis {
                command: ClisCommand::Fullscreen
            })
        ));

        let quit = Args::try_parse_from(["screen", "clis", "quit"]).unwrap();
        assert!(matches!(
            quit.command,
            Some(Commands::Clis {
                command: ClisCommand::Quit
            })
        ));
    }

    #[test]
    fn parses_stop_and_default() {
        assert!(matches!(
            Args::try_parse_from(["screen", "stop"]).unwrap().command,
            Some(Commands::Stop)
        ));
        assert!(Args::try_parse_from(["screen"]).unwrap().command.is_none());
    }

    #[test]
    fn parses_requested_size() {
        assert_eq!(parse_requested_size(None).unwrap(), None);
        assert_eq!(
            parse_requested_size(Some("800x600")).unwrap(),
            Some(WindowSize::new(800, 600))
        );
        assert!(parse_requested_size(Some("bad")).is_err());
    }
}
