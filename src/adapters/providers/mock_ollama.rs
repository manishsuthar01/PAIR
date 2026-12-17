use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::core::contracts::PairResult;

/// Lightweight local loopback Ollama + Anthropic-Messages mock server
/// so users without Ollama installed can test real apps (e.g. Claude Code) end-to-end.
pub async fn serve_mock_ollama(bind_addr: &str) -> PairResult<()> {
    let listener = TcpListener::bind(bind_addr).await?;
    println!("PAIR Mock Ollama server listening on http://{bind_addr}");
    println!("Models: qwen2.5-coder:7b (Loaded), llama3.1:8b (Available)");
    println!("Press Ctrl+C to stop.");

    loop {
        let (stream, _) = listener.accept().await?;
        tokio::spawn(async move {
            let _ = handle_conn(stream).await;
        });
    }
}

async fn handle_conn(mut stream: TcpStream) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 2048];
    let header_end;
    loop {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
        if buf.len() > 65536 {
            return Ok(());
        }
    }

    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head.lines();
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();

    let mut content_length = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().unwrap_or(0);
            }
        }
    }

    while buf.len() < header_end + content_length {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
    }

    let body = &buf[header_end..buf.len().min(header_end + content_length)];

    let (status, content_type, resp_body) = match (method.as_str(), path.as_str()) {
        ("GET", "/api/tags") => (
            "200 OK",
            "application/json",
            json!({
                "models": [
                    { "name": "qwen2.5-coder:7b", "size": 4683075271u64 },
                    { "name": "llama3.1:8b", "size": 4920753328u64 }
                ]
            })
            .to_string(),
        ),
        ("GET", "/api/ps") => (
            "200 OK",
            "application/json",
            json!({
                "models": [
                    { "name": "qwen2.5-coder:7b" }
                ]
            })
            .to_string(),
        ),
        ("POST", "/api/show") => (
            "200 OK",
            "application/json",
            json!({
                "capabilities": ["completion", "tools"]
            })
            .to_string(),
        ),
        ("POST", p) if p.starts_with("/v1/messages") => {
            let req_json: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let model = req_json
                .get("model")
                .and_then(|v| v.as_str())
                .unwrap_or("qwen2.5-coder:7b");
            let stream_mode = req_json
                .get("stream")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            let prompt_text = extract_prompt_text(&req_json);
            let marker = prompt_text
                .split_whitespace()
                .find(|w| w.starts_with("PAIR_OK_"))
                .unwrap_or("PAIR_MOCK_OK");

            println!("[mock-ollama] POST {p} model={model} stream={stream_mode} marker={marker}");

            if stream_mode {
                let sse = build_anthropic_sse(model, marker);
                (
                    "200 OK",
                    "text/event-stream",
                    sse,
                )
            } else {
                let msg = json!({
                    "id": "msg_pair_mock_01",
                    "type": "message",
                    "role": "assistant",
                    "model": model,
                    "content": [{ "type": "text", "text": marker }],
                    "stop_reason": "end_turn",
                    "stop_sequence": null,
                    "usage": { "input_tokens": 12, "output_tokens": 4 }
                })
                .to_string();
                ("200 OK", "application/json", msg)
            }
        }
        _ => (
            "404 Not Found",
            "application/json",
            json!({ "error": "not found" }).to_string(),
        ),
    };

    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
        resp_body.len()
    );
    stream.write_all(response.as_bytes()).await?;
    stream.flush().await?;
    Ok(())
}

fn extract_prompt_text(req: &Value) -> String {
    let mut out = String::new();
    if let Some(msgs) = req.get("messages").and_then(|v| v.as_array()) {
        for m in msgs {
            if let Some(s) = m.get("content").and_then(|v| v.as_str()) {
                out.push_str(s);
                out.push(' ');
            } else if let Some(arr) = m.get("content").and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                        out.push_str(t);
                        out.push(' ');
                    }
                }
            }
        }
    }
    out
}

fn build_anthropic_sse(model: &str, text: &str) -> String {
    let start = json!({
        "type": "message_start",
        "message": {
            "id": "msg_pair_mock_01",
            "type": "message",
            "role": "assistant",
            "model": model,
            "content": [],
            "stop_reason": null,
            "stop_sequence": null,
            "usage": { "input_tokens": 12, "output_tokens": 0 }
        }
    });
    let block_start = json!({
        "type": "content_block_start",
        "index": 0,
        "content_block": { "type": "text", "text": "" }
    });
    let delta = json!({
        "type": "content_block_delta",
        "index": 0,
        "delta": { "type": "text_delta", "text": text }
    });
    let block_stop = json!({ "type": "content_block_stop", "index": 0 });
    let msg_delta = json!({
        "type": "message_delta",
        "delta": { "stop_reason": "end_turn", "stop_sequence": null },
        "usage": { "output_tokens": 4 }
    });
    let msg_stop = json!({ "type": "message_stop" });

    format!(
        "event: message_start\ndata: {start}\n\nevent: content_block_start\ndata: {block_start}\n\nevent: content_block_delta\ndata: {delta}\n\nevent: content_block_stop\ndata: {block_stop}\n\nevent: message_delta\ndata: {msg_delta}\n\nevent: message_stop\ndata: {msg_stop}\n\n"
    )
}
