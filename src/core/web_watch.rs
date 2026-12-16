//! Web 内容监视：`<work-dir>/web` 下代码文件变动后支持自动刷新页面。
//!
//! 采用轻量轮询（不引入额外依赖）：周期性扫描 web 根目录下的代码文件
//! （html / js / css / json / 图片 / 字体），比对路径 + 大小 + 修改时间。
//! 媒体与运行产物（视频、HLS 切片、日志等）不参与比较，避免播放或
//! 切片输出触发频繁刷新。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// 两次扫描之间的最小间隔。
pub const SCAN_INTERVAL: Duration = Duration::from_millis(400);

/// 检测到变化后等待文件写完的防抖时间。
pub const CHANGE_DEBOUNCE: Duration = Duration::from_millis(200);

/// 参与监视的代码/前端资源扩展名（小写）。
const WATCH_EXTENSIONS: &[&str] = &[
    "html", "htm", "js", "mjs", "css", "json", "map", "svg", "png", "jpg", "jpeg", "gif", "webp",
    "ico", "woff", "woff2", "ttf", "eot", "txt",
];

/// 忽略的目录（运行产物 / 媒体切片 / 日志 / 版本库等）。
const IGNORED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    ".dytes",
    "logs",
    "media",
    "live",
    ".clis",
];

type FileStamp = (u64, u128);
type Snapshot = BTreeMap<PathBuf, FileStamp>;

/// 扫描 `root` 下所有代码文件，记录相对路径 -> (字节数, 修改时间纳秒)。
pub fn scan(root: &Path) -> Snapshot {
    let mut snapshot = Snapshot::new();
    collect(root, root, &mut snapshot);
    snapshot
}

fn collect(root: &Path, dir: &Path, out: &mut Snapshot) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if is_ignored_dir(&entry.file_name().to_string_lossy()) {
                continue;
            }
            collect(root, &path, out);
            continue;
        }
        if !file_type.is_file() || !is_watched_file(&path) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let modified = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let relative = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
        out.insert(relative, (meta.len(), modified));
    }
}

fn is_ignored_dir(name: &str) -> bool {
    IGNORED_DIRS.contains(&name)
}

fn is_watched_file(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|ext| ext.to_str()) else {
        return false;
    };
    WATCH_EXTENSIONS
        .iter()
        .any(|watched| ext.eq_ignore_ascii_case(watched))
}

/// 监视 `<work-dir>/web` 的代码文件，周期性判定是否发生变动。
pub struct WebWatch {
    root: PathBuf,
    snapshot: Snapshot,
    last_scan: Instant,
    changed_at: Option<Instant>,
}

impl WebWatch {
    /// 创建监视器；初始化时记录当前文件快照作为基线。
    pub fn new(root: PathBuf) -> Self {
        let snapshot = scan(&root);
        Self {
            root,
            snapshot,
            last_scan: Instant::now(),
            changed_at: None,
        }
    }

    /// 轮询：发现文件变动并稳定一段时间后返回 `true`（表示应刷新页面）。
    pub fn poll(&mut self, now: Instant) -> bool {
        if now.duration_since(self.last_scan) >= SCAN_INTERVAL {
            self.last_scan = now;
            let next = scan(&self.root);
            if next != self.snapshot {
                self.snapshot = next;
                self.changed_at = Some(now);
                return false;
            }
        }

        if let Some(changed_at) = self.changed_at {
            if now.duration_since(changed_at) >= CHANGE_DEBOUNCE {
                self.changed_at = None;
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "screen-web-watch-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn detects_code_file_changes_after_debounce() {
        let root = temp_root("code");
        fs::create_dir_all(root.join("app")).unwrap();
        let file = root.join("app").join("main.js");
        fs::write(&file, "console.log(1)").unwrap();

        let mut watch = WebWatch::new(root.clone());
        let t0 = Instant::now();
        assert!(!watch.poll(t0 + SCAN_INTERVAL));
        assert!(!watch.poll(t0 + SCAN_INTERVAL * 2));

        fs::write(&file, "console.log(2)\n").unwrap();
        let t1 = t0 + SCAN_INTERVAL * 3;
        // 第一次扫描发现变动，进入防抖
        assert!(!watch.poll(t1));
        // 防抖时间到达后触发刷新
        assert!(watch.poll(t1 + CHANGE_DEBOUNCE));
        // 无新变动不再重复触发
        assert!(!watch.poll(t1 + SCAN_INTERVAL + CHANGE_DEBOUNCE * 2));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ignores_media_and_runtime_outputs() {
        let root = temp_root("ignore");
        fs::write(root.join("index.html"), "ok").unwrap();
        fs::create_dir_all(root.join("media")).unwrap();
        fs::write(root.join("media").join("seg.ts"), "1").unwrap();
        fs::write(root.join("video.mp4"), "1").unwrap();

        let mut watch = WebWatch::new(root.clone());
        let t0 = Instant::now();

        fs::write(root.join("video.mp4"), "changed").unwrap();
        fs::write(root.join("media").join("seg.ts"), "changed").unwrap();
        assert!(!watch.poll(t0 + SCAN_INTERVAL));
        assert!(!watch.poll(t0 + SCAN_INTERVAL + CHANGE_DEBOUNCE));
        assert!(!watch.poll(t0 + SCAN_INTERVAL * 2));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn detects_added_and_removed_files() {
        let root = temp_root("add-remove");
        fs::write(root.join("base.css"), "body{}").unwrap();
        let mut watch = WebWatch::new(root.clone());
        let t0 = Instant::now();

        let added = root.join("app.js");
        fs::write(&added, "1").unwrap();
        assert!(!watch.poll(t0 + SCAN_INTERVAL));
        assert!(watch.poll(t0 + SCAN_INTERVAL + CHANGE_DEBOUNCE));

        fs::remove_file(&added).unwrap();
        let t1 = t0 + SCAN_INTERVAL * 2;
        assert!(!watch.poll(t1));
        assert!(watch.poll(t1 + CHANGE_DEBOUNCE));

        let _ = fs::remove_dir_all(&root);
    }
}
