use crate::{outbound::Report, Error, Result};
use reqwest::blocking::{Body, Client, Response};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

pub const PORT: u16 = 53317;

#[derive(Clone)]
pub struct Endpoint {
    pub port: u16,
    pub fingerprint: String,
}

struct IncomingFile {
    name: String,
    size: u64,
    session: String,
    file_id: String,
}

struct IncomingState {
    files: Mutex<std::collections::HashMap<String, IncomingFile>>,
    destination: PathBuf,
    fingerprint: String,
}

#[derive(Debug)]
struct PinnedPeer(String);

impl ServerCertVerifier for PinnedPeer {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        if format!("{:X}", Sha256::digest(cert.as_ref())).eq_ignore_ascii_case(&self.0) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "LocalSend certificate fingerprint mismatch".into(),
            ))
        }
    }
    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            msg,
            cert,
            sig,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }
    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            msg,
            cert,
            sig,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn network(e: impl std::fmt::Display) -> Error {
    Error::Network(format!("LocalSend: {e}"))
}

fn checked(response: Response, stage: &str) -> Result<Response> {
    let status = response.status();
    if status == reqwest::StatusCode::OK {
        return Ok(response);
    }
    Err(Error::Protocol(format!("LocalSend {stage}: HTTP {status}")))
}

pub fn send(
    host: &str,
    port: u16,
    pin: &str,
    paths: &[PathBuf],
    alias: &str,
    log: &dyn Fn(&str),
) -> Result<Report> {
    let ip: Ipv4Addr = host.parse().map_err(|_| Error::Argument)?;
    if pin.len() != 64 || !pin.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Protocol(
            "此版本仅支持具有 SHA-256 证书指纹的 LocalSend HTTPS 设备".into(),
        ));
    }
    let collected = crate::outbound::collect(paths)?;
    let files = collected.files;
    let mut opened = Vec::with_capacity(files.len());
    for file in files {
        let name = file.rel_path.replace('\\', "/");
        let handle = File::open(&file.path).map_err(|e| Error::Io(e.to_string()))?;
        opened.push((file.id.to_string(), name, file.size, handle));
    }
    let (client, fingerprint) = pinned_client(pin)?;
    log(&format!("[LocalSend] 客户端证书 fingerprint={fingerprint}"));
    let base = format!("https://{ip}:{port}/api/localsend/v2");
    upload(client, base, fingerprint, alias, opened, log)
}

pub fn send_text(
    host: &str,
    port: u16,
    pin: &str,
    text: &str,
    alias: &str,
    log: &dyn Fn(&str),
) -> Result<Report> {
    let ip: Ipv4Addr = host.parse().map_err(|_| Error::Argument)?;
    if pin.len() != 64 || !pin.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Protocol(
            "此版本仅支持具有 SHA-256 证书指纹的 LocalSend HTTPS 设备".into(),
        ));
    }
    let (client, fingerprint) = pinned_client(pin)?;
    log(&format!("[LocalSend] 客户端证书 fingerprint={fingerprint}"));
    let base = format!("https://{ip}:{port}/api/localsend/v2");
    let bytes = text.as_bytes().to_vec();
    let size = bytes.len() as u64;
    const MAX_CLIPBOARD_MESSAGE_BYTES: usize = 16 * 1024;
    let preview = (text.len() <= MAX_CLIPBOARD_MESSAGE_BYTES).then(|| text.to_string());
    let offer = json!({
        "info": {"alias": alias, "version": "2.2", "deviceType": "desktop", "fingerprint": fingerprint, "protocol": "https", "port": PORT},
        "files": {"1": {"id": "1", "fileName": "clipboard.txt", "size": size, "fileType": "text/plain", "preview": preview}}
    });
    log("LocalSend 等待接收方确认剪贴板");
    let response = client
        .post(format!("{base}/prepare-upload"))
        .json(&offer)
        .timeout(Duration::from_secs(120))
        .send()
        .map_err(|e| {
            log(&format!("[LocalSend] prepare-upload 请求失败: {e:#}"));
            network(e)
        })?;
    if preview.is_some() {
        if response.status() == reqwest::StatusCode::NO_CONTENT {
            return Ok(Report {
                files: vec!["clipboard message".into()],
                bytes: size,
            });
        }
        return Err(Error::Protocol(format!(
            "LocalSend prepare-upload: HTTP {}",
            response.status()
        )));
    }
    let reply: Value = checked(response, "prepare-upload")?.json().map_err(|e| {
        log(&format!("[LocalSend] prepare-upload 请求失败: {e:#}"));
        network(e)
    })?;
    let session = reply["sessionId"].as_str().ok_or(Error::Format)?;
    let token = reply["files"]["1"].as_str().ok_or(Error::Format)?;
    client
        .post(format!("{base}/upload"))
        .query(&[("sessionId", session), ("fileId", "1"), ("token", token)])
        .header("Content-Type", "application/octet-stream")
        .body(Body::from(bytes))
        .timeout(Duration::from_secs(120))
        .send()
        .map_err(network)
        .and_then(|r| checked(r, "upload"))?;
    let _ = client
        .post(format!("{base}/cancel"))
        .query(&[("sessionId", session)])
        .timeout(Duration::from_secs(3))
        .send();
    Ok(Report {
        files: vec!["clipboard.txt".into()],
        bytes: size,
    })
}

/// Starts the LocalSend v2 HTTPS receiver used by other LocalSend clients.
/// The receiver accepts uploads immediately and stores them in `destination`.
pub fn start_server(destination: &Path, log: fn(&str)) -> Result<Endpoint> {
    let identity =
        rcgen::generate_simple_self_signed(vec!["hishare.local".into()]).map_err(network)?;
    let cert_der = identity.cert.der().clone();
    let fingerprint = format!("{:X}", Sha256::digest(cert_der.as_ref()));
    let cert = rustls::pki_types::CertificateDer::from(cert_der);
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(
        identity.key_pair.serialize_der(),
    ));
    let config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .map_err(network)?;
    let listener = TcpListener::bind(SocketAddr::from(([0, 0, 0, 0], PORT))).map_err(network)?;
    let state = Arc::new(IncomingState {
        files: Mutex::new(std::collections::HashMap::new()),
        destination: destination.to_path_buf(),
        fingerprint: fingerprint.clone(),
    });
    let config = Arc::new(config);
    log(&format!("[LocalSend] HTTPS 接收服务监听 0.0.0.0:{PORT}"));
    let thread_state = state.clone();
    std::thread::Builder::new()
        .name("hishare-localsend-http".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let state = thread_state.clone();
                let config = config.clone();
                let _ = std::thread::Builder::new()
                    .name("hishare-localsend-connection".into())
                    .spawn(move || {
                        let remote = stream.peer_addr().ok();
                        if let Ok(connection) = rustls::ServerConnection::new(config) {
                            let mut tls = rustls::StreamOwned::new(connection, stream);
                            if let Err(error) = handle_connection(&mut tls, &state, remote, log) {
                                log(&format!("[LocalSend] HTTP 请求失败：{error}"));
                                let _ = write_response(
                                    &mut tls,
                                    json_response(400, &json!({"error":error.to_string()})),
                                );
                            }
                            tls.conn.send_close_notify();
                            let _ = tls.flush();
                        }
                    });
            }
        })
        .map_err(network)?;
    Ok(Endpoint {
        port: PORT,
        fingerprint,
    })
}

fn handle_connection(
    stream: &mut rustls::StreamOwned<rustls::ServerConnection, TcpStream>,
    state: &IncomingState,
    remote: Option<SocketAddr>,
    log: fn(&str),
) -> std::io::Result<()> {
    #[cfg(not(windows))]
    let _ = remote;
    let (method, path, headers, body) = read_request(stream)?;
    let response = if method == "GET" && path == "/api/localsend/v2/info" {
        json_response(
            200,
            &json!({"alias":"HiShare","version":"2.2","deviceModel":"Windows","deviceType":"desktop","fingerprint":state.fingerprint,"port":PORT,"protocol":"https","download":true}),
        )
    } else if method == "POST" && path == "/api/localsend/v2/register" {
        let request: Value = serde_json::from_slice(&body).map_err(invalid_data)?;
        log(&format!(
            "[LocalSend] 注册请求 {} @ {} fingerprint={}",
            request["alias"].as_str().unwrap_or("unknown"),
            request["version"].as_str().unwrap_or("unknown"),
            request["fingerprint"].as_str().unwrap_or("missing"),
        ));
        json_response(
            200,
            &json!({"alias":"HiShare","version":"2.2","deviceModel":"Windows","deviceType":"desktop","fingerprint":state.fingerprint,"download":true}),
        )
    } else if method == "POST" && path.starts_with("/api/localsend/v2/prepare-upload") {
        let offer: Value = serde_json::from_slice(&body).map_err(invalid_data)?;
        let sender = offer["info"]["alias"].as_str().unwrap_or("unknown");
        if let Some(remote) = remote {
            let fingerprint = offer["info"]["fingerprint"].as_str().unwrap_or("");
            let id = if fingerprint.is_empty() {
                format!("localsend:{}", remote.ip())
            } else {
                format!("localsend:{fingerprint}")
            };
            crate::peers::upsert_protocol(
                &id,
                sender,
                &remote.ip().to_string(),
                PORT,
                "device",
                true,
                crate::peers::PeerProtocol::LocalSend,
            );
        }
        let is_clipboard_text = offer
            .get("files")
            .and_then(Value::as_object)
            .filter(|files| files.len() == 1)
            .and_then(|files| files.values().next())
            .is_some_and(|file| {
                file.get("fileType")
                    .and_then(Value::as_str)
                    .is_some_and(|kind| kind == "text" || kind.starts_with("text/"))
                    && file.get("size").and_then(Value::as_u64).unwrap_or(u64::MAX) <= 16 * 1024
                    && file.get("preview").and_then(Value::as_str).is_some()
            });
        if !is_clipboard_text && !crate::config::auto_accept() {
            #[cfg(windows)]
            {
                let host = remote.map(|addr| addr.ip().to_string()).unwrap_or_default();
                let peer = if sender == "unknown" || sender.is_empty() {
                    host.as_str()
                } else {
                    sender
                };
                let bytes = offer
                    .get("files")
                    .and_then(Value::as_object)
                    .map(|files| {
                        files
                            .values()
                            .filter_map(|file| file["size"].as_u64())
                            .sum()
                    })
                    .unwrap_or(0);
                let count = offer
                    .get("files")
                    .and_then(Value::as_object)
                    .map(|files| files.len().min(u32::MAX as usize) as u32)
                    .unwrap_or(0);
                let answer = crate::confirm::ask(peer, count, 0, bytes, None);
                if !answer.accepted {
                    log(&format!("[LocalSend] 用户拒绝 {sender} 的文件请求"));
                    return write_response(
                        stream,
                        json_response(403, &json!({"error":"rejected"})),
                    );
                }
            }
            #[cfg(not(windows))]
            return write_response(
                stream,
                json_response(403, &json!({"error":"confirmation required"})),
            );
        }
        let session = format!("hishare-{}", rand::random::<u64>());
        let mut accepted = serde_json::Map::new();
        if let Some(files) = offer.get("files").and_then(Value::as_object) {
            if files.len() == 1 {
                if let Some(file) = files.values().next() {
                    let is_message = file
                        .get("fileType")
                        .and_then(Value::as_str)
                        .is_some_and(|kind| kind == "text" || kind.starts_with("text/"))
                        && file.get("size").and_then(Value::as_u64).unwrap_or(u64::MAX)
                            <= 16 * 1024;
                    if is_message {
                        if let Some(preview) = file.get("preview").and_then(Value::as_str) {
                            #[cfg(windows)]
                            crate::clipboard::write_text(preview).map_err(|error| {
                                std::io::Error::new(std::io::ErrorKind::Other, error)
                            })?;
                            let _ = session;
                            return write_response(stream, empty_response(204));
                        }
                    }
                }
            }
            let mut stored = state.files.lock().unwrap();
            for (id, file) in files {
                let name = file
                    .get("fileName")
                    .and_then(Value::as_str)
                    .unwrap_or("received-file");
                let size = file.get("size").and_then(Value::as_u64).ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::InvalidData, "missing file size")
                })?;
                let token = format!("{}-{id}", rand::random::<u64>());
                stored.insert(
                    token.clone(),
                    IncomingFile {
                        name: sanitize_name(name),
                        size,
                        session: session.clone(),
                        file_id: id.clone(),
                    },
                );
                accepted.insert(id.clone(), Value::String(token));
            }
            log(&format!(
                "[LocalSend] 收到 {sender} 的文件请求：{} 项，{}",
                accepted.len(),
                files
                    .values()
                    .filter_map(|f| f.get("fileName").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        json_response(200, &json!({"sessionId":session,"files":accepted}))
    } else if method == "POST" && path.starts_with("/api/localsend/v2/upload") {
        let query = parse_query(&path);
        let (Some(session), Some(file_id), Some(token)) = (
            query_value(&query, "sessionId"),
            query_value(&query, "fileId"),
            query_value(&query, "token"),
        ) else {
            return write_response(
                stream,
                json_response(400, &json!({"error":"missing parameters"})),
            );
        };
        let file = state
            .files
            .lock()
            .unwrap()
            .remove(&token)
            .filter(|file| file.session == session && file.file_id == file_id);
        let Some(file) = file else {
            return write_response(
                stream,
                json_response(404, &json!({"error":"unknown token"})),
            );
        };
        log(&format!(
            "[LocalSend] 文件上传开始：{}（{} 字节）",
            file.name, file.size
        ));
        std::fs::create_dir_all(&state.destination)?;
        let path = unique_path(&state.destination, &file.name);
        if let Err(error) = save_upload(stream, &headers, body, &path, file.size) {
            let _ = std::fs::remove_file(&path);
            log(&format!("[LocalSend] 文件上传失败：{}：{error}", file.name));
            return Err(error);
        }
        log(&format!(
            "[LocalSend] 文件已保存：{}（{} 字节）",
            path.display(),
            file.size
        ));
        if let Some(host) = remote.map(|addr| addr.ip().to_string()) {
            if let Some(path) = path.to_str() {
                crate::peers::add_received_path_protocol(
                    &host,
                    path.to_string(),
                    crate::peers::PeerProtocol::LocalSend,
                );
            }
        }
        empty_response(200)
    } else {
        json_response(404, &json!({"error":"not found"}))
    };
    write_response(stream, response)
}

fn read_request<S: Read>(stream: &mut S) -> std::io::Result<(String, String, String, Vec<u8>)> {
    let mut data = Vec::new();
    let mut buf = [0u8; 8192];
    let header_end;
    loop {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "request ended",
            ));
        }
        data.extend_from_slice(&buf[..n]);
        if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
        if data.len() > 1024 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "headers too large",
            ));
        }
    }
    let headers = String::from_utf8_lossy(&data[..header_end]).into_owned();
    let mut first = headers.lines().next().unwrap_or("").split_whitespace();
    let method = first.next().unwrap_or("").to_string();
    let path = first.next().unwrap_or("").to_string();
    let mut body = data.split_off(header_end);
    let method = method;
    let path = path;
    // Upload bodies can be large; leave their remaining bytes on the stream for
    // save_upload. Small JSON requests must be fully buffered before parsing.
    if !path.starts_with("/api/localsend/v2/upload") {
        let content_length = headers
            .lines()
            .find_map(|line| {
                line.split_once(':')
                    .filter(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, value)| value.trim().parse::<usize>().ok())
            })
            .unwrap_or(0);
        if content_length > 1024 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "request body too large",
            ));
        }
        while body.len() < content_length {
            let remaining = content_length - body.len();
            let mut chunk = vec![0u8; remaining.min(8192)];
            let count = stream.read(&mut chunk)?;
            if count == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "request body truncated",
                ));
            }
            body.extend_from_slice(&chunk[..count]);
        }
        body.truncate(content_length);
    }
    Ok((method, path, headers, body))
}

fn json_response(status: u16, value: &Value) -> Vec<u8> {
    let body = serde_json::to_vec(value).unwrap_or_default();
    format!("HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", status_reason(status), body.len()).into_bytes().into_iter().chain(body).collect()
}
fn write_response<S: Write>(stream: &mut S, response: Vec<u8>) -> std::io::Result<()> {
    stream.write_all(&response)
}
fn invalid_data(e: serde_json::Error) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, e)
}
fn empty_response(status: u16) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status} {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        status_reason(status)
    )
    .into_bytes()
}
fn status_reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        _ => "Internal Server Error",
    }
}
fn parse_query(path: &str) -> std::collections::HashMap<String, String> {
    path.split_once('?')
        .map(|(_, q)| {
            q.split('&')
                .filter_map(|p| p.split_once('='))
                .map(|(k, v)| (percent_decode(k), percent_decode(v)))
                .collect()
        })
        .unwrap_or_default()
}
fn query_value(query: &std::collections::HashMap<String, String>, key: &str) -> Option<String> {
    query.get(key).cloned()
}
fn percent_decode(value: &str) -> String {
    let mut out = Vec::with_capacity(value.len());
    let bytes = value.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(byte) = u8::from_str_radix(&value[i + 1..i + 3], 16) {
                out.push(byte);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
fn save_upload(
    stream: &mut impl Read,
    headers: &str,
    mut pending: Vec<u8>,
    path: &Path,
    expected: u64,
) -> std::io::Result<()> {
    let chunked = headers.lines().any(|line| {
        line.split_once(':').is_some_and(|(key, value)| {
            key.eq_ignore_ascii_case("transfer-encoding")
                && value
                    .split(',')
                    .any(|encoding| encoding.trim().eq_ignore_ascii_case("chunked"))
        })
    });
    let content_length = headers
        .lines()
        .find_map(|line| {
            line.split_once(':')
                .filter(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                .map(|(_, v)| v.trim().parse::<u64>())
        })
        .transpose()
        .map_err(invalid_chunk)?;
    if !chunked && content_length.is_none() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "missing content length",
        ));
    }
    if content_length.is_some_and(|length| length != expected) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "file size mismatch",
        ));
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    let mut written = 0u64;
    if chunked {
        let mut input = pending;
        let mut line = Vec::new();
        let mut remaining = 0u64;
        let mut finished = false;
        while !finished {
            if remaining == 0 {
                line.clear();
                read_crlf_line(stream, &mut input, &mut line)?;
                let size_text = std::str::from_utf8(&line).map_err(invalid_chunk)?;
                let size_text = size_text.split(';').next().unwrap_or("").trim();
                remaining = u64::from_str_radix(size_text, 16).map_err(invalid_chunk)?;
                if remaining == 0 {
                    loop {
                        line.clear();
                        read_crlf_line(stream, &mut input, &mut line)?;
                        if line.is_empty() {
                            finished = true;
                            break;
                        }
                    }
                    break;
                }
            }
            let available = input.len().min(remaining as usize);
            if available > 0 {
                file.write_all(&input[..available])?;
                input.drain(..available);
                remaining -= available as u64;
                written += available as u64;
            } else {
                let mut buf = [0u8; 64 * 1024];
                let max = buf.len().min(remaining as usize);
                let count = stream.read(&mut buf[..max])?;
                if count == 0 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "upload truncated",
                    ));
                }
                file.write_all(&buf[..count])?;
                remaining -= count as u64;
                written += count as u64;
            }
            if remaining == 0 {
                while input.len() < 2 {
                    let mut byte = [0u8; 1];
                    if stream.read(&mut byte)? == 0 {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::UnexpectedEof,
                            "chunk terminator missing",
                        ));
                    }
                    input.push(byte[0]);
                }
                if input.drain(..2).collect::<Vec<_>>() != b"\r\n" {
                    return Err(invalid_chunk("invalid chunk terminator"));
                }
            }
        }
    } else {
        let initial = pending
            .len()
            .min(usize::try_from(expected).unwrap_or(usize::MAX));
        file.write_all(&pending[..initial])?;
        written += initial as u64;
        let mut buffer = [0u8; 64 * 1024];
        while written < expected {
            let limit = buffer.len().min((expected - written) as usize);
            let count = stream.read(&mut buffer[..limit])?;
            if count == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "upload truncated",
                ));
            }
            file.write_all(&buffer[..count])?;
            written += count as u64;
        }
    }
    if written != expected {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "file size mismatch",
        ));
    }
    file.flush()
}

fn invalid_chunk(error: impl std::fmt::Display) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, error.to_string())
}

fn read_crlf_line(
    stream: &mut impl Read,
    pending: &mut Vec<u8>,
    line: &mut Vec<u8>,
) -> std::io::Result<()> {
    loop {
        if let Some(end) = pending.windows(2).position(|w| w == b"\r\n") {
            line.extend_from_slice(&pending[..end]);
            pending.drain(..end + 2);
            return Ok(());
        }
        let mut byte = [0u8; 1];
        if stream.read(&mut byte)? == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "chunk line truncated",
            ));
        }
        pending.push(byte[0]);
    }
}

fn sanitize_name(name: &str) -> String {
    Path::new(name)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .unwrap_or("received-file")
        .to_string()
}
fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    for n in 1..10000 {
        let p = dir.join(format!("{} ({n})", name));
        if !p.exists() {
            return p;
        }
    }
    dir.join(format!("received-{name}"))
}

fn pinned_client(pin: &str) -> Result<(Client, String)> {
    let identity = localsend_identity()?;
    let fingerprint = format!("{:X}", Sha256::digest(identity.cert.der().as_ref()));
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(network)?
    .dangerous()
    .with_custom_certificate_verifier(Arc::new(PinnedPeer(pin.into())))
    .with_client_auth_cert(
        vec![identity.cert.der().clone()],
        PrivatePkcs8KeyDer::from(identity.key_pair.serialize_der()).into(),
    )
    .map_err(network)?;
    let client = Client::builder()
        .use_preconfigured_tls(tls)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(8))
        .timeout(None)
        .build()
        .map_err(network)?;
    Ok((client, fingerprint))
}

fn localsend_identity() -> Result<rcgen::CertifiedKey> {
    use rsa::pkcs8::EncodePrivateKey;

    let mut params = rcgen::CertificateParams::default();
    params.distinguished_name = rcgen::DistinguishedName::new();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "LocalSend User");
    let private_key = rsa::RsaPrivateKey::new(&mut rand::thread_rng(), 2048).map_err(network)?;
    let private_key_der = private_key.to_pkcs8_der().map_err(network)?;
    let key_pair = rcgen::KeyPair::try_from(private_key_der.as_bytes()).map_err(network)?;
    let cert = params.self_signed(&key_pair).map_err(network)?;
    Ok(rcgen::CertifiedKey { cert, key_pair })
}

/// Probe user-configured HTTPS peers even when their startup multicast was missed.
pub fn watch_known_peers(log: fn(&str)) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let path = exe.with_file_name("localsend-peers.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => {
            log(&format!("[LocalSend] {}: {e}", path.display()));
            return;
        }
    };
    let entries: std::collections::BTreeMap<std::net::SocketAddrV4, String> =
        match serde_json::from_str(&text) {
            Ok(entries) => entries,
            Err(e) => {
                log(&format!("[LocalSend] {}: {e}", path.display()));
                return;
            }
        };
    for (address, pin) in entries {
        watch_peer(address, pin, log);
    }
}

/// Deduplicate announcement bursts and keep checking discovered HTTPS endpoints.
pub fn watch_peer(address: std::net::SocketAddrV4, pin: String, log: fn(&str)) {
    static WATCHED: std::sync::Mutex<Vec<(std::net::SocketAddrV4, String)>> =
        std::sync::Mutex::new(Vec::new());
    if pin.len() != 64 || !pin.bytes().all(|b| b.is_ascii_hexdigit()) {
        return;
    }
    let pin = pin.to_ascii_uppercase();
    let Ok(mut watched) = WATCHED.lock() else {
        return;
    };
    if watched.iter().any(|entry| entry == &(address, pin.clone())) || watched.len() >= 32 {
        return;
    }
    watched.push((address, pin.clone()));
    drop(watched);
    std::thread::spawn(move || {
        let Ok((client, _)) = pinned_client(&pin) else {
            return;
        };
        let url = format!("https://{address}/api/localsend/v2/info");
        let host = address.ip().to_string();
        let id = format!("localsend:{}", pin.to_ascii_uppercase());
        let mut previous = None;
        loop {
            let result = (|| -> Result<String> {
                let response = client
                    .get(&url)
                    .timeout(Duration::from_secs(3))
                    .send()
                    .map_err(network)?;
                let info: Value = serde_json::from_reader(checked(response, "info")?.take(16384))
                    .map_err(network)?;
                let alias = info["alias"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .ok_or(Error::Format)?;
                if !info["version"]
                    .as_str()
                    .is_some_and(|v| v.starts_with("2."))
                {
                    return Err(Error::Format);
                }
                let kind = match info["deviceType"].as_str() {
                    Some("desktop" | "headless" | "server") => "computer",
                    Some("mobile") => "phone",
                    _ => "device",
                };
                crate::peers::upsert_protocol(
                    &id,
                    alias,
                    &host,
                    address.port(),
                    kind,
                    true,
                    crate::peers::PeerProtocol::LocalSend,
                );
                Ok(alias.to_string())
            })();
            if previous != Some(result.is_ok()) {
                match &result {
                    Ok(alias) => log(&format!("[LocalSend] HTTPS discovery: {alias} @ {address}")),
                    Err(e) => log(&format!("[LocalSend] {address}: {e}")),
                }
            }
            previous = Some(result.is_ok());
            std::thread::sleep(Duration::from_secs(4));
        }
    });
}

fn upload(
    client: Client,
    base: String,
    fingerprint: String,
    alias: &str,
    files: Vec<(String, String, u64, File)>,
    log: &dyn Fn(&str),
) -> Result<Report> {
    let file_info: serde_json::Map<String, Value> = files
        .iter()
        .map(|(id, name, size, _)| {
            (
                id.clone(),
                json!({"id":id,"fileName":name,"size":size,"fileType":"application/octet-stream"}),
            )
        })
        .collect();
    let total_bytes = files.iter().map(|(_, _, size, _)| *size).sum();
    let names = files
        .iter()
        .map(|(_, name, _, _)| name.clone())
        .collect::<Vec<_>>();
    let offer = json!({"info":{"alias":alias,"version":"2.2","deviceType":"desktop","fingerprint":fingerprint,"protocol":"https","port":53317},"files":file_info});
    log("LocalSend 等待接收方确认");
    let response = client
        .post(format!("{base}/prepare-upload"))
        .json(&offer)
        .timeout(Duration::from_secs(120))
        .send()
        .map_err(|e| {
            log(&format!("[LocalSend] prepare-upload 请求失败: {e:#}"));
            network(e)
        })?;
    let mut body = Vec::new();
    checked(response, "prepare-upload")?
        .take(65537)
        .read_to_end(&mut body)
        .map_err(network)?;
    let reply: Value = serde_json::from_slice(&body).map_err(network)?;
    let session = reply["sessionId"].as_str().ok_or(Error::Format)?;
    log("LocalSend 正在上传文件");
    for (id, _name, size, file) in files {
        let token = reply["files"][&id].as_str().ok_or(Error::Format)?;
        let upload = client
            .post(format!("{base}/upload"))
            .query(&[
                ("sessionId", session),
                ("fileId", id.as_str()),
                ("token", token),
            ])
            .header("Content-Type", "application/octet-stream")
            .body(Body::sized(file, size))
            .timeout(Duration::from_secs(3600))
            .send()
            .map_err(network)
            .and_then(|r| checked(r, "upload"));
        if let Err(err) = upload {
            let _ = client
                .post(format!("{base}/cancel"))
                .query(&[("sessionId", session)])
                .timeout(Duration::from_secs(3))
                .send();
            return Err(err);
        }
    }
    Ok(Report {
        files: names,
        bytes: total_bytes,
    })
}
