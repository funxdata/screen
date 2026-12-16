//! 内置静态文件服务：直接托管 `<work-dir>/web`，不依赖 cyctron。
//!
//! 用于调试或不需要 cyctron 插件/API 的场景（`screen --static`，或工作目录里
//! 找不到 cyctron 时自动回退）。行为尽量与 cyctron 静态根一致：
//! - `/`、`/index.html` 映射到 `web/index.html`；
//! - 带后缀路径映射到 `web/<path>`；
//! - 无后缀路径找不到文件且存在 `web/index.html` 时做 SPA 回退；
//! - 支持 GET/HEAD 与单段 Range（视频文件拖拽）。

use crate::core::paths;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// 运行中的内置静态服务句柄；`shutdown` / Drop 时停止接受新连接。
pub struct StaticServer {
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl StaticServer {
    pub fn shutdown(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for StaticServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// 在 `127.0.0.1:<port>` 启动静态服务，静态根为 `<work-dir>/web`。
pub fn start(work_dir: &Path, port: u16) -> Result<StaticServer, String> {
    let root = paths::web_root(work_dir);
    if !root.is_dir() {
        return Err(format!("内置静态服务: 静态根目录不存在 {}", root.display()));
    }

    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|err| format!("内置静态服务监听 127.0.0.1:{port} 失败: {err}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|err| format!("内置静态服务设置非阻塞失败: {err}"))?;

    let shutdown = Arc::new(AtomicBool::new(false));
    let flag = shutdown.clone();
    let root_for_thread = root.clone();
    let handle = thread::spawn(move || {
        while !flag.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let root = root_for_thread.clone();
                    thread::spawn(move || {
                        let _ = handle_connection(stream, &root);
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(20));
                }
                Err(_) => thread::sleep(Duration::from_millis(50)),
            }
        }
    });

    Ok(StaticServer {
        shutdown,
        handle: Some(handle),
    })
}

fn handle_connection(mut stream: TcpStream, root: &Path) -> std::io::Result<()> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let mut buf = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > 32 * 1024 {
            break;
        }
    }
    if buf.is_empty() {
        return Ok(());
    }

    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("/");

    if method != "GET" && method != "HEAD" {
        return write_simple(
            &mut stream,
            405,
            "Method Not Allowed",
            "text/plain; charset=utf-8",
            b"Method Not Allowed",
        );
    }

    let mut range_header: Option<String> = None;
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("range") {
                range_header = Some(value.trim().to_string());
            }
        }
    }

    let Some(path) = resolve_path(root, target) else {
        return write_simple(
            &mut stream,
            404,
            "Not Found",
            "text/plain; charset=utf-8",
            b"Not Found",
        );
    };

    serve_file(
        &mut stream,
        &path,
        method == "HEAD",
        range_header.as_deref(),
    )
}

fn write_simple(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    mime: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let headers = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(headers.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn serve_file(
    stream: &mut TcpStream,
    path: &Path,
    head_only: bool,
    range_header: Option<&str>,
) -> std::io::Result<()> {
    let meta = fs::metadata(path)?;
    let total = meta.len();
    let mime = mime_for(path);

    let mut start = 0_u64;
    let mut end = total.saturating_sub(1);
    let mut status = 200_u16;
    let mut reason = "OK";
    let mut content_range: Option<String> = None;

    if let Some(header) = range_header {
        match parse_range(header, total) {
            Some((s, e)) => {
                start = s;
                end = e;
                status = 206;
                reason = "Partial Content";
                content_range = Some(format!("bytes {start}-{end}/{total}"));
            }
            None => {
                let headers = format!(
                    "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                return stream.write_all(headers.as_bytes());
            }
        }
    }

    let length = if total == 0 {
        0
    } else {
        end.saturating_sub(start) + 1
    };
    let mut headers = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {mime}\r\nContent-Length: {length}\r\nAccept-Ranges: bytes\r\nCache-Control: no-cache\r\nConnection: close\r\n"
    );
    if let Some(range) = content_range {
        headers.push_str(&format!("Content-Range: {range}\r\n"));
    }
    headers.push_str("\r\n");
    stream.write_all(headers.as_bytes())?;
    if head_only {
        return stream.flush();
    }

    let mut file = File::open(path)?;
    if start > 0 {
        file.seek(SeekFrom::Start(start))?;
    }
    let mut remaining = length;
    let mut buf = [0_u8; 64 * 1024];
    while remaining > 0 {
        let want = remaining.min(buf.len() as u64) as usize;
        let n = file.read(&mut buf[..want])?;
        if n == 0 {
            break;
        }
        stream.write_all(&buf[..n])?;
        remaining -= n as u64;
    }
    stream.flush()
}

/// 解析单段 `Range: bytes=start-end`（含 `start-` 与 `-suffix`）。
fn parse_range(header: &str, total: u64) -> Option<(u64, u64)> {
    if total == 0 {
        return None;
    }
    let spec = header.trim().strip_prefix("bytes=")?;
    if spec.contains(',') {
        return None;
    }
    let (left, right) = spec.split_once('-')?;
    if left.trim().is_empty() {
        let suffix: u64 = right.trim().parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total.saturating_sub(suffix);
        return Some((start, total - 1));
    }
    let start: u64 = left.trim().parse().ok()?;
    if start >= total {
        return None;
    }
    let end = if right.trim().is_empty() {
        total - 1
    } else {
        right.trim().parse::<u64>().ok()?.min(total - 1)
    };
    if end < start {
        return None;
    }
    Some((start, end))
}

/// 把请求目标解析成静态根下的真实文件；`None` 表示 404。
fn resolve_path(root: &Path, target: &str) -> Option<PathBuf> {
    let raw_path = target.split(['?', '#']).next().unwrap_or("/");
    let decoded = percent_decode(raw_path)?;
    let rel = decoded.trim_start_matches('/');
    if rel.contains('\0') {
        return None;
    }

    let mut parts: Vec<&str> = Vec::new();
    let normalized = rel.replace('\\', "/");
    for segment in normalized.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return None;
        }
        parts.push(segment);
    }

    let mut candidate = root.to_path_buf();
    for part in &parts {
        candidate.push(part);
    }
    if candidate.is_dir() {
        candidate = candidate.join("index.html");
    }
    if candidate.is_file() {
        return Some(candidate);
    }

    let has_extension = parts.last().map(|p| p.contains('.')).unwrap_or(false);
    if !has_extension {
        let index = root.join("index.html");
        if index.is_file() {
            return Some(index);
        }
    }
    None
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn mime_for(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "eot" => "application/vnd.ms-fontobject",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "m3u8" => "application/vnd.apple.mpegurl",
        "ts" => "video/mp2t",
        "mp3" => "audio/mpeg",
        "wasm" => "application/wasm",
        "txt" | "md" => "text/plain; charset=utf-8",
        "map" => "application/json; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "screen-static-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn resolves_index_and_assets() {
        let root = temp_root("basic");
        fs::write(root.join("index.html"), "<html>index</html>").unwrap();
        fs::create_dir_all(root.join("app")).unwrap();
        fs::write(root.join("app").join("main.js"), "console.log(1)").unwrap();

        assert_eq!(resolve_path(&root, "/"), Some(root.join("index.html")));
        assert_eq!(
            resolve_path(&root, "/app/main.js?x=1"),
            Some(root.join("app").join("main.js"))
        );
        // SPA 回退
        assert_eq!(resolve_path(&root, "/wells"), Some(root.join("index.html")));
        // 不存在且带后缀
        assert_eq!(resolve_path(&root, "/missing.js"), None);
        // 路径穿越
        assert_eq!(resolve_path(&root, "/../secret.txt"), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn mime_types() {
        assert_eq!(mime_for(Path::new("a.html")), "text/html; charset=utf-8");
        assert_eq!(
            mime_for(Path::new("a.js")),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(mime_for(Path::new("a.css")), "text/css; charset=utf-8");
        assert_eq!(mime_for(Path::new("a.mp4")), "video/mp4");
        assert_eq!(mime_for(Path::new("a.bin")), "application/octet-stream");
    }

    #[test]
    fn parses_ranges() {
        assert_eq!(parse_range("bytes=0-9", 100), Some((0, 9)));
        assert_eq!(parse_range("bytes=10-", 100), Some((10, 99)));
        assert_eq!(parse_range("bytes=-10", 100), Some((90, 99)));
        assert_eq!(parse_range("bytes=100-200", 100), None);
        assert_eq!(parse_range("bytes=0-1,4-5", 100), None);
    }

    #[test]
    fn decodes_percent_paths() {
        assert_eq!(percent_decode("/a%20b.js").as_deref(), Some("/a b.js"));
        assert_eq!(percent_decode("/a%2"), None);
    }
}
