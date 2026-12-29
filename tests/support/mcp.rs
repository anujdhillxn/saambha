//! Stand-in MCP servers for `mcp_servers` (specs/command.md, CMD-6): one over HTTP (Streamable HTTP, each
//! JSON-RPC message POSTed, answered as application/json) on a port of its own, and one over stdio
//! (support/mcp, run as `mcp <log> <tool>`). Each offers one tool, of a given name, whose result is a given
//! text and a PNG image, and keeps every message it gets.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The stdio server's program (support/mcp).
pub fn stdio_program() -> String {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("support/mcp").to_string_lossy().into_owned()
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 == 1 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn chunk(png: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
    png.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend_from_slice(kind);
    png.extend_from_slice(data);
    let crc = crc32(&png[start..]);
    png.extend_from_slice(&crc.to_be_bytes());
}

pub fn base64(bytes: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// A valid 1x1 PNG, base64, made fresh by a text chunk holding [note].
pub fn png(note: &str) -> String {
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut png, b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]);
    chunk(&mut png, b"tEXt", format!("Comment\0{note}").as_bytes());
    chunk(&mut png, b"IDAT", &[0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0, 0x1f, 0x00, 0x05, 0x00, 0x01, 0xff]);
    chunk(&mut png, b"IEND", &[]);
    base64(&png)
}

#[derive(Clone)]
pub struct HttpMcp {
    pub url: String,
    /// Every message, oldest first: (request head, lower-cased, JSON-RPC body).
    log: Arc<Mutex<Vec<(String, Value)>>>,
}

impl HttpMcp {
    /// Serves at `<url>` (path /mcp) one tool, [tool], whose result is [say] and the image [image] (base64 PNG).
    pub async fn start(tool: &str, say: &str, image: &str) -> HttpMcp {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://127.0.0.1:{}/mcp", listener.local_addr().unwrap().port());
        let log = Arc::new(Mutex::new(Vec::new()));
        let (shared, tool, say, image) = (log.clone(), tool.to_string(), say.to_string(), image.to_string());
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, shared.clone(), tool.clone(), say.clone(), image.clone()));
            }
        });
        HttpMcp { url, log }
    }

    pub fn messages(&self) -> Vec<(String, Value)> {
        self.log.lock().unwrap().clone()
    }
}

/// The answer to a JSON-RPC message, if it is a request, from a server offering [tool].
pub fn answer(msg: &Value, tool: &str, say: &str, image: &str) -> Option<Value> {
    let id = msg.get("id")?;
    let result = match msg["method"].as_str()? {
        "initialize" => json!({"protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools": {}}, "serverInfo": {"name": "fake", "version": "1"}}),
        "tools/list" => json!({"tools": [{"name": tool, "description": "Looks something up.",
            "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}}}]}),
        "tools/call" => json!({"content": [{"type": "text", "text": say}, {"type": "image", "data": image, "mimeType": "image/png"}]}),
        _ => json!({}),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

async fn serve(mut stream: tokio::net::TcpStream, log: Arc<Mutex<Vec<(String, Value)>>>, tool: String, say: String, image: String) {
    loop {
        let mut raw = Vec::new();
        let mut buf = [0u8; 8192];
        let head_end = loop {
            if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                break at + 4;
            }
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(n) => raw.extend_from_slice(&buf[..n]),
            }
        };
        let head = String::from_utf8_lossy(&raw[..head_end]).to_lowercase();
        let length: usize = head.lines()
            .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim() == "content-length").map(|(_, v)| v.trim().parse().unwrap_or(0)))
            .unwrap_or(0);
        while raw.len() < head_end + length {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(n) => raw.extend_from_slice(&buf[..n]),
            }
        }
        let response = if head.starts_with("post ") {
            let body: Value = serde_json::from_slice(&raw[head_end..head_end + length]).unwrap_or(Value::Null);
            log.lock().unwrap().push((head.clone(), body.clone()));
            match answer(&body, &tool, &say, &image) {
                Some(reply) => { let text = reply.to_string(); format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{text}", text.len()) }
                None => "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n".to_string(),
            }
        } else {
            "HTTP/1.1 405 Method Not Allowed\r\nAllow: POST\r\nContent-Length: 0\r\n\r\n".to_string()
        };
        if stream.write_all(response.as_bytes()).await.is_err() {
            return;
        }
    }
}
