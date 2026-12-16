//! 窗口调试策略：尺寸解析、包类型判定与默认窗口形态。
//!
//! - `dytes.json` 的 `type=core` 是数字大屏，`start` 形态必须全屏；
//! - 默认（设计软件 / 未声明类型 / `debug`）使用较小的可调窗口。

use crate::core::paths;
use crate::platform::{WindowMode, WindowSize};
use std::path::Path;

/// 设计软件 / 调试窗口的默认尺寸。
pub const DEFAULT_SOFT_SIZE: WindowSize = WindowSize::new(1280, 800);

/// 调试窗口允许的最小 / 最大逻辑尺寸。
pub const MIN_WIDTH: u32 = 320;
pub const MIN_HEIGHT: u32 = 240;
pub const MAX_WIDTH: u32 = 7680;
pub const MAX_HEIGHT: u32 = 4320;

/// 解析 `WxH` 形式的窗口尺寸，支持 `x` / `X` / `*` / `×` 分隔。
pub fn parse_size(input: &str) -> Result<WindowSize, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("窗口尺寸不能为空，格式示例: 1280x800".to_string());
    }

    let separator = trimmed
        .char_indices()
        .find(|(_, ch)| matches!(ch, 'x' | 'X' | '*' | '×'))
        .map(|(index, _)| index)
        .ok_or_else(|| format!("窗口尺寸 `{trimmed}` 格式错误，应为 宽x高（例如 1280x800）"))?;

    let (width_raw, rest) = trimmed.split_at(separator);
    let height_raw = &rest[rest.chars().next().map_or(1, char::len_utf8)..];
    if height_raw.contains(['x', 'X', '*', '×']) {
        return Err(format!(
            "窗口尺寸 `{trimmed}` 格式错误，应为 宽x高（例如 1280x800）"
        ));
    }

    let width = parse_dimension(width_raw, "宽度", MIN_WIDTH, MAX_WIDTH)?;
    let height = parse_dimension(height_raw, "高度", MIN_HEIGHT, MAX_HEIGHT)?;
    Ok(WindowSize::new(width, height))
}

fn parse_dimension(raw: &str, label: &str, min: u32, max: u32) -> Result<u32, String> {
    let value = raw
        .trim()
        .parse::<u32>()
        .map_err(|_| format!("窗口{label} `{}` 不是有效整数", raw.trim()))?;
    if !(min..=max).contains(&value) {
        return Err(format!("窗口{label} {value} 超出范围（{min}~{max}）"));
    }
    Ok(value)
}

/// 读取工作目录下 `dytes.json` 的 `type`；文件缺失或解析失败返回 `None`。
pub fn read_package_type(work_dir: &Path) -> Option<String> {
    let manifest = paths::app_manifest_path(work_dir);
    let text = std::fs::read_to_string(manifest).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let package_type = value.get("type")?.as_str()?.trim();
    if package_type.is_empty() {
        None
    } else {
        Some(package_type.to_ascii_lowercase())
    }
}

/// 是否为 `core` 包（大屏形态必须全屏）。
pub fn is_core_package(package_type: Option<&str>) -> bool {
    package_type
        .map(|value| value.trim().eq_ignore_ascii_case("core"))
        .unwrap_or(false)
}

/// 根据包类型、运行形态与命令行 `--size` 决定窗口形态。
///
/// `type=core` 且非 debug：强制全屏，忽略请求的尺寸；
/// 其余情况（设计软件 / 未声明类型 / debug）使用窗口模式，默认 [`DEFAULT_SOFT_SIZE`]。
pub fn resolve_window_mode(
    package_type: Option<&str>,
    debug: bool,
    requested: Option<WindowSize>,
) -> WindowMode {
    if !debug && is_core_package(package_type) {
        WindowMode::Fullscreen
    } else {
        WindowMode::Windowed(requested.unwrap_or(DEFAULT_SOFT_SIZE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_size_formats() {
        assert_eq!(parse_size("1280x800").unwrap(), WindowSize::new(1280, 800));
        assert_eq!(
            parse_size(" 1024X600 ").unwrap(),
            WindowSize::new(1024, 600)
        );
        assert_eq!(parse_size("960*540").unwrap(), WindowSize::new(960, 540));
        assert_eq!(parse_size("800×600").unwrap(), WindowSize::new(800, 600));
    }

    #[test]
    fn rejects_invalid_sizes() {
        assert!(parse_size("").is_err());
        assert!(parse_size("1280").is_err());
        assert!(parse_size("abcx800").is_err());
        assert!(parse_size("100x100").is_err());
        assert!(parse_size("1280x800x600").is_err());
        assert!(parse_size("99999x800").is_err());
    }

    #[test]
    fn core_start_is_always_fullscreen() {
        assert_eq!(
            resolve_window_mode(Some("core"), false, Some(WindowSize::new(1024, 600))),
            WindowMode::Fullscreen
        );
        assert_eq!(
            resolve_window_mode(Some("core"), false, None),
            WindowMode::Fullscreen
        );
    }

    #[test]
    fn design_soft_uses_small_window_by_default() {
        assert_eq!(
            resolve_window_mode(Some("design_soft"), false, None),
            WindowMode::Windowed(DEFAULT_SOFT_SIZE)
        );
        assert_eq!(
            resolve_window_mode(None, false, None),
            WindowMode::Windowed(DEFAULT_SOFT_SIZE)
        );
        assert_eq!(
            resolve_window_mode(Some("design_soft"), false, Some(WindowSize::new(960, 600))),
            WindowMode::Windowed(WindowSize::new(960, 600))
        );
    }

    #[test]
    fn debug_window_is_resizable_even_for_core() {
        assert_eq!(
            resolve_window_mode(Some("core"), true, None),
            WindowMode::Windowed(DEFAULT_SOFT_SIZE)
        );
        assert_eq!(
            resolve_window_mode(Some("core"), true, Some(WindowSize::new(960, 600))),
            WindowMode::Windowed(WindowSize::new(960, 600))
        );
    }

    #[test]
    fn reads_package_type_from_dytes_json() {
        let dir = std::env::temp_dir().join(format!("screen-clis-type-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("dytes.json"), r#"{ "type": "Core" }"#).unwrap();

        assert_eq!(read_package_type(&dir).as_deref(), Some("core"));
        assert!(is_core_package(read_package_type(&dir).as_deref()));

        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(read_package_type(&dir), None);
    }
}
