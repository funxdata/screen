//! 运行期路径解析。
//!
//! `run.pid`、日志与 `cyctron` 都相对**工作目录**解析，工作目录的优先级：
//! 命令行 `--work-dir` > 环境变量 `SCREEN_HOME` > 可执行文件所在目录 > 当前目录。
//! 这样从快捷方式、服务或任意 CWD 启动时都能得到稳定的路径。

use std::path::{Path, PathBuf};

/// `cyctron` 的候选文件名：无后缀入口（dytes 安装器创建）+ 当前平台产物。
///
/// 不能跨平台兜底：在 ARM Linux 上选中 `cyctron.bin`（x86_64）只会在 exec 时
/// 报 `Exec format error`，重试也不会换文件。目录混放时应直接报“未找到”，
/// 而不是启动一个架构不匹配的二进制。
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const CYCTRON_CANDIDATES: &[&str] = &["cyctron", "cyctron.arm"];
#[cfg(all(target_os = "linux", not(target_arch = "aarch64")))]
const CYCTRON_CANDIDATES: &[&str] = &["cyctron", "cyctron.bin"];
#[cfg(target_os = "windows")]
const CYCTRON_CANDIDATES: &[&str] = &["cyctron", "cyctron.exe"];
#[cfg(target_os = "macos")]
const CYCTRON_CANDIDATES: &[&str] = &["cyctron", "cyctron.app"];
#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
const CYCTRON_CANDIDATES: &[&str] = &["cyctron"];

/// 解析工作目录。
pub fn resolve_work_dir(explicit: Option<&Path>) -> PathBuf {
    if let Some(dir) = explicit {
        return dir.to_path_buf();
    }

    if let Some(dir) = std::env::var_os("SCREEN_HOME") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            return parent.to_path_buf();
        }
    }

    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// 在工作目录（以及 macOS 的 bundle 邻接目录）中查找 `cyctron`。
pub fn find_cyctron(work_dir: &Path) -> Option<PathBuf> {
    for dir in search_dirs(work_dir) {
        for &name in CYCTRON_CANDIDATES {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// 参与查找的目录列表，按优先级去重。
pub fn search_dirs(work_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![work_dir.to_path_buf()];

    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            dirs.push(parent.to_path_buf());

            // macOS: <App>.app/Contents/MacOS/screen，依赖可能被放在
            // Contents/Resources 或 bundle 外层。
            #[cfg(target_os = "macos")]
            {
                if let Some(contents) = parent.parent() {
                    dirs.push(contents.join("Resources"));
                    dirs.push(contents.to_path_buf());
                    if let Some(bundle_parent) = contents.parent() {
                        dirs.push(bundle_parent.to_path_buf());
                    }
                }
            }
        }
    }

    let mut unique = Vec::new();
    for dir in dirs {
        if !unique.contains(&dir) {
            unique.push(dir);
        }
    }
    unique
}

/// PID 文件路径。
pub fn pid_path(work_dir: &Path) -> PathBuf {
    work_dir.join("run.pid")
}

/// screen 自身的启动配置。
pub fn screen_config_path(work_dir: &Path) -> PathBuf {
    work_dir.join("screen.json")
}

/// 应用清单（`dependencies-web` 的来源）。
pub fn app_manifest_path(work_dir: &Path) -> PathBuf {
    work_dir.join("dytes.json")
}

/// dytes 安装锁文件（记录 Web 包实际落盘的文件）。
pub fn lock_path(work_dir: &Path) -> PathBuf {
    work_dir.join("dytes.lock")
}

/// cyctron 的静态根：`<work-dir>/web`。
///
/// cyctron 以进程 CWD 下的 `./web` 作为静态根，因此 screen 启动它时必须把
/// CWD 设成工作目录。
pub fn web_root(work_dir: &Path) -> PathBuf {
    work_dir.join("web")
}

/// 统一入口文件。
pub fn index_html_path(work_dir: &Path) -> PathBuf {
    web_root(work_dir).join("index.html")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "screen-paths-{tag}-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn explicit_work_dir_wins() {
        let dir = temp_dir("explicit");
        assert_eq!(resolve_work_dir(Some(&dir)), dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pid_path_is_inside_work_dir() {
        assert_eq!(pid_path(Path::new("/tmp/x")), Path::new("/tmp/x/run.pid"));
    }

    #[test]
    fn finds_platform_specific_candidate() {
        let dir = temp_dir("cyctron-platform");
        // 候选列表已按当前平台裁剪，第二个元素就是本平台产物名。
        let exe = dir.join(CYCTRON_CANDIDATES[1]);
        std::fs::write(&exe, b"").unwrap();
        assert_eq!(find_cyctron(&dir), Some(exe));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_unsuffixed_candidate() {
        let dir = temp_dir("cyctron-unsuffixed");
        let exe = dir.join("cyctron");
        std::fs::write(&exe, b"").unwrap();
        assert_eq!(find_cyctron(&dir), Some(exe));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ignores_other_platform_candidate() {
        let dir = temp_dir("cyctron-other");
        let other = ["cyctron.exe", "cyctron.bin", "cyctron.arm", "cyctron.app"]
            .into_iter()
            .find(|name| !CYCTRON_CANDIDATES.contains(name))
            .expect("应至少存在一个其他平台的候选名");
        std::fs::write(dir.join(other), b"not for this platform").unwrap();
        assert_eq!(find_cyctron(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn returns_none_without_cyctron() {
        let dir = temp_dir("empty");
        assert_eq!(find_cyctron(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
