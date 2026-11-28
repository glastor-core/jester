use axum::body::to_bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts, Request};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

const MAX_PROXY_BODY_BYTES: usize = 16 * 1024 * 1024;

/// Finds the longest matching `[server.proxy]` prefix rule for `req_path`.
pub(crate) fn find_proxy_target(
    proxy: &BTreeMap<String, String>,
    req_path: &str,
) -> Option<String> {
    proxy
        .iter()
        .filter(|(prefix, _)| req_path.starts_with(prefix.as_str()))
        .max_by_key(|(prefix, _)| prefix.len())
        .map(|(_, target)| target.clone())
}

/// Forwards an HTTP or WebSocket (`Upgrade: websocket`) request to the matched `[server.proxy]` target.
pub(crate) async fn forward_proxy(target_base: &str, req_path: &str, request: Request) -> Response {
    let is_ws_upgrade = request
        .headers()
        .get(header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));

    if is_ws_upgrade {
        return forward_ws_proxy(target_base, req_path, request).await;
    }

    forward_http_proxy(target_base, req_path, request).await
}

fn parse_host_port(target_base: &str) -> &str {
    target_base
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .trim_start_matches("ws://")
        .trim_start_matches("wss://")
        .trim_end_matches('/')
}

async fn forward_http_proxy(target_base: &str, req_path: &str, request: Request) -> Response {
    let host_port = parse_host_port(target_base);

    let Ok(mut stream) = TcpStream::connect(host_port).await else {
        return (
            StatusCode::BAD_GATEWAY,
            format!("zerho proxy error: could not connect to `{target_base}`"),
        )
            .into_response();
    };

    let (parts, body) = request.into_parts();
    let method = parts.method.as_str().to_owned();
    let query = parts
        .uri
        .query()
        .map_or_else(String::new, |q| format!("?{q}"));
    if req_path.contains('\r')
        || req_path.contains('\n')
        || query.contains('\r')
        || query.contains('\n')
    {
        return (StatusCode::BAD_REQUEST, "invalid proxy request URI").into_response();
    }

    let Ok(body_bytes) = to_bytes(body, MAX_PROXY_BODY_BYTES).await else {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            "proxy request body too large",
        )
            .into_response();
    };

    let mut raw_req = format!("{method} {req_path}{query} HTTP/1.1\r\nHost: {host_port}\r\n");
    for (name, val) in &parts.headers {
        let lower = name.as_str();
        if matches!(
            lower,
            "host" | "connection" | "content-length" | "transfer-encoding" | "accept-encoding"
        ) {
            continue;
        }
        if let Ok(val_str) = val.to_str()
            && !val_str.contains('\r')
            && !val_str.contains('\n')
        {
            raw_req.push_str(lower);
            raw_req.push_str(": ");
            raw_req.push_str(val_str);
            raw_req.push_str("\r\n");
        }
    }
    if !body_bytes.is_empty() {
        let _ = write!(raw_req, "Content-Length: {}\r\n", body_bytes.len());
    }
    raw_req.push_str("Connection: close\r\n\r\n");

    if stream.write_all(raw_req.as_bytes()).await.is_err() {
        return (StatusCode::BAD_GATEWAY, "zerho proxy write failed").into_response();
    }
    if !body_bytes.is_empty() && stream.write_all(&body_bytes).await.is_err() {
        return (StatusCode::BAD_GATEWAY, "zerho proxy body write failed").into_response();
    }

    let mut raw_resp = Vec::new();
    if stream.read_to_end(&mut raw_resp).await.is_err() {
        return (StatusCode::BAD_GATEWAY, "zerho proxy read failed").into_response();
    }

    let Some(split_pos) = raw_resp.windows(4).position(|w| w == b"\r\n\r\n") else {
        return (
            StatusCode::BAD_GATEWAY,
            "zerho proxy invalid upstream response",
        )
            .into_response();
    };

    let head = String::from_utf8_lossy(&raw_resp[..split_pos]);
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .and_then(|code| StatusCode::from_u16(code).ok())
        .unwrap_or(StatusCode::OK);

    let content_type = head
        .lines()
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.eq_ignore_ascii_case("content-type")
                .then(|| v.trim().to_owned())
        })
        .and_then(|v| HeaderValue::from_str(&v).ok())
        .unwrap_or_else(|| HeaderValue::from_static("application/octet-stream"));

    let resp_body = raw_resp[split_pos + 4..].to_vec();
    (status, [(header::CONTENT_TYPE, content_type)], resp_body).into_response()
}

async fn forward_ws_proxy(target_base: &str, req_path: &str, request: Request) -> Response {
    let host_port = parse_host_port(target_base).to_owned();
    let (mut parts, _body) = request.into_parts();
    let query = parts
        .uri
        .query()
        .map_or_else(String::new, |q| format!("?{q}"));
    if req_path.contains('\r')
        || req_path.contains('\n')
        || query.contains('\r')
        || query.contains('\n')
    {
        return (StatusCode::BAD_REQUEST, "invalid proxy websocket URI").into_response();
    }

    let Ok(ws_upgrade) = WebSocketUpgrade::from_request_parts(&mut parts, &()).await else {
        return (StatusCode::BAD_REQUEST, "invalid websocket upgrade request").into_response();
    };

    let upstream_path = format!("{req_path}{query}");
    let Ok(mut upstream) = TcpStream::connect(&host_port).await else {
        return (
            StatusCode::BAD_GATEWAY,
            format!("zerho ws proxy error: could not connect to `{target_base}`"),
        )
            .into_response();
    };

    let handshake = format!(
        "GET {upstream_path} HTTP/1.1\r\n\
         Host: {host_port}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    if upstream.write_all(handshake.as_bytes()).await.is_err() {
        return (StatusCode::BAD_GATEWAY, "zerho ws proxy handshake failed").into_response();
    }

    let Some(leftover) = read_ws_upgrade_response(&mut upstream).await else {
        return (
            StatusCode::BAD_GATEWAY,
            "zerho ws proxy upstream rejected upgrade",
        )
            .into_response();
    };

    ws_upgrade.on_upgrade(move |client_ws| bridge_websocket(client_ws, upstream, leftover))
}

async fn read_ws_upgrade_response(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    loop {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..pos]);
            let status_ok = head
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .is_some_and(|code| code == "101");
            if !status_ok {
                return None;
            }
            return Some(buf[pos + 4..].to_vec());
        }
        if buf.len() > 16 * 1024 {
            return None;
        }
    }
}

async fn bridge_websocket(
    mut client_ws: WebSocket,
    upstream: TcpStream,
    initial_upstream_bytes: Vec<u8>,
) {
    let (mut up_read, mut up_write) = upstream.into_split();
    let mut up_buf = initial_upstream_bytes;

    loop {
        tokio::select! {
            client_msg = client_ws.recv() => {
                let Some(Ok(msg)) = client_msg else {
                    let _ = write_masked_ws_frame(&mut up_write, 0x8, &[]).await;
                    break;
                };
                let (opcode, payload): (u8, Vec<u8>) = match msg {
                    Message::Text(t) => (0x1, t.as_bytes().to_vec()),
                    Message::Binary(b) => (0x2, b.to_vec()),
                    Message::Ping(p) => (0x9, p.to_vec()),
                    Message::Pong(p) => (0xA, p.to_vec()),
                    Message::Close(_) => {
                        let _ = write_masked_ws_frame(&mut up_write, 0x8, &[]).await;
                        break;
                    }
                };
                if write_masked_ws_frame(&mut up_write, opcode, &payload).await.is_err() {
                    break;
                }
            }
            upstream_frame = read_ws_frame(&mut up_read, &mut up_buf) => {
                let Some((opcode, payload)) = upstream_frame else {
                    break;
                };
                let msg = match opcode {
                    0x1 => match String::from_utf8(payload) {
                        Ok(text) => Message::Text(text.into()),
                        Err(_) => break,
                    },
                    0x2 => Message::Binary(payload.into()),
                    0x9 => Message::Ping(payload.into()),
                    0xA => Message::Pong(payload.into()),
                    0x8 => {
                        let _ = client_ws.send(Message::Close(None)).await;
                        break;
                    }
                    _ => continue,
                };
                if client_ws.send(msg).await.is_err() {
                    break;
                }
            }
        }
    }
}

/// Writes a single RFC 6455 client-to-server masked WebSocket frame.
async fn write_masked_ws_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    opcode: u8,
    payload: &[u8],
) -> std::io::Result<()> {
    let mask = [0x37u8, 0xfa, 0x21, 0x3d];
    let mut header = Vec::with_capacity(14);
    header.push(0x80 | (opcode & 0x0f));
    let len = payload.len();
    if len <= 125 {
        #[allow(clippy::cast_possible_truncation)]
        header.push(0x80 | (len as u8));
    } else if let Ok(len16) = u16::try_from(len) {
        header.push(0x80 | 0x7e);
        header.extend_from_slice(&len16.to_be_bytes());
    } else {
        header.push(0x80 | 0x7f);
        header.extend_from_slice(&(len as u64).to_be_bytes());
    }
    header.extend_from_slice(&mask);
    writer.write_all(&header).await?;

    let mut masked = Vec::with_capacity(len);
    for (i, b) in payload.iter().enumerate() {
        masked.push(b ^ mask[i & 3]);
    }
    writer.write_all(&masked).await?;
    writer.flush().await
}

/// Reads a single RFC 6455 WebSocket frame from the upstream server stream.
async fn read_ws_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
) -> Option<(u8, Vec<u8>)> {
    while buf.len() < 2 {
        let mut tmp = [0u8; 1024];
        let n = reader.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
    }

    let opcode = buf[0] & 0x0f;
    let masked = (buf[1] & 0x80) != 0;
    let len_byte = buf[1] & 0x7f;

    let (header_len, payload_len) = match len_byte {
        0..=125 => (2usize, usize::from(len_byte)),
        126 => {
            while buf.len() < 4 {
                let mut tmp = [0u8; 1024];
                let n = reader.read(&mut tmp).await.ok()?;
                if n == 0 {
                    return None;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            let len = u16::from_be_bytes([buf[2], buf[3]]);
            (4usize, usize::from(len))
        }
        127 => {
            while buf.len() < 10 {
                let mut tmp = [0u8; 1024];
                let n = reader.read(&mut tmp).await.ok()?;
                if n == 0 {
                    return None;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            let len_u64 = u64::from_be_bytes([
                buf[2], buf[3], buf[4], buf[5], buf[6], buf[7], buf[8], buf[9],
            ]);
            let len = usize::try_from(len_u64).ok()?;
            (10usize, len)
        }
        _ => return None,
    };

    let mask_len = if masked { 4 } else { 0 };
    let total_len = header_len.checked_add(mask_len)?.checked_add(payload_len)?;
    while buf.len() < total_len {
        let mut tmp = [0u8; 4096];
        let n = reader.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
    }

    let mut payload = buf[header_len + mask_len..total_len].to_vec();
    if masked {
        let mask = [
            buf[header_len],
            buf[header_len + 1],
            buf[header_len + 2],
            buf[header_len + 3],
        ];
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask[i & 3];
        }
    }
    buf.drain(..total_len);
    Some((opcode, payload))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::routing::{get, post};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn proxies_http_post_body_and_websocket_frames_end_to_end() {
        // 1. Start a real upstream backend with both HTTP POST and WebSocket echo endpoints.
        let upstream_app = Router::new()
            .route(
                "/api/echo",
                post(|body: String| async move { format!("echo:{body}") }),
            )
            .route(
                "/ws/chat",
                get(|ws: WebSocketUpgrade| async move {
                    ws.on_upgrade(|mut socket| async move {
                        while let Some(Ok(Message::Text(text))) = socket.recv().await {
                            let reply = format!("ws-ack:{text}");
                            if socket.send(Message::Text(reply.into())).await.is_err() {
                                break;
                            }
                        }
                    })
                }),
            );

        let up_listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind upstream");
        let up_addr = up_listener.local_addr().expect("upstream addr");
        let up_handle = tokio::spawn(async move {
            let _ = axum::serve(up_listener, upstream_app).await;
        });

        // 2. Start a proxy router forwarding `/api` and `/ws` to upstream.
        let mut rules = BTreeMap::new();
        rules.insert("/api".to_owned(), format!("http://{up_addr}"));
        rules.insert("/ws".to_owned(), format!("ws://{up_addr}"));

        let proxy_app = Router::new().route(
            "/{*path}",
            axum::routing::any(
                move |axum::extract::Path(p): axum::extract::Path<String>, req: Request| {
                    let rules = rules.clone();
                    async move {
                        let clean = format!("/{}", p.trim_start_matches('/'));
                        if let Some(target) = find_proxy_target(&rules, &clean) {
                            forward_proxy(&target, &clean, req).await
                        } else {
                            (StatusCode::NOT_FOUND, "not found").into_response()
                        }
                    }
                },
            ),
        );

        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        let proxy_handle = tokio::spawn(async move {
            let _ = axum::serve(proxy_listener, proxy_app).await;
        });

        // 3. Test HTTP POST JSON body forwarding through proxy.
        let mut http_conn = TcpStream::connect(proxy_addr)
            .await
            .expect("connect proxy http");
        let payload = "{\"msg\":\"hello\"}";
        let req = format!(
            "POST /api/echo HTTP/1.1\r\nHost: {proxy_addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        );
        http_conn.write_all(req.as_bytes()).await.expect("write");
        let mut resp = Vec::new();
        http_conn.read_to_end(&mut resp).await.expect("read");
        let resp_str = String::from_utf8_lossy(&resp);
        assert!(resp_str.contains("echo:{\"msg\":\"hello\"}"));

        // 4. Test bidirectional WebSocket proxy through proxy.
        let mut ws_conn = TcpStream::connect(proxy_addr)
            .await
            .expect("connect proxy ws");
        let hs = format!(
            "GET /ws/chat HTTP/1.1\r\nHost: {proxy_addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        ws_conn.write_all(hs.as_bytes()).await.expect("ws hs");
        let mut leftover = read_ws_upgrade_response(&mut ws_conn)
            .await
            .expect("proxy should upgrade ws");
        write_masked_ws_frame(&mut ws_conn, 0x1, b"ping-zerho")
            .await
            .expect("send ws frame");
        let (opcode, reply) = read_ws_frame(&mut ws_conn, &mut leftover)
            .await
            .expect("receive ws reply");
        assert_eq!(opcode, 0x1);
        assert_eq!(String::from_utf8_lossy(&reply), "ws-ack:ping-zerho");

        proxy_handle.abort();
        up_handle.abort();
    }
}
