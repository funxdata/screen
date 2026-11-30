//! 本地 HTTP 就绪探测。
//!
//! 只用标准库的 `TcpStream`：一个是端口探测，一个是启动后的入口自检。
//! 不引入 HTTP 客户端依赖。

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_millis(200);

/// 127.0.0.1 上的端口是否已经可以建立 TCP 连接。
pub fn port_ready(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).is_ok()
}

/// 请求本地 `/index.html`，判断响应是否包含指定标记。
///
/// 用于确认 cyctron 真的返回了 screen 生成的入口，而不是内置首页。
pub fn http_contains(port: u16, path: &str, needle: &str) -> Result<bool, String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
        .map_err(|err| format!("连接 127.0.0.1:{port} 失败: {err}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nAccept: text/html\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|err| format!("请求 127.0.0.1:{port}{path} 失败: {err}"))?;

    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .map_err(|err| format!("读取 127.0.0.1:{port}{path} 失败: {err}"))?;
    let text = String::from_utf8_lossy(&response);
    Ok(text.contains(needle))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn detects_listening_port() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(port_ready(port));
        drop(listener);
    }

    #[test]
    fn http_contains_reads_response() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0_u8; 1024];
            let _ = stream.read(&mut buffer);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\n\r\nMARKER!");
        });

        assert!(http_contains(port, "/index.html", "MARKER!").unwrap());
        handle.join().unwrap();
    }
}
