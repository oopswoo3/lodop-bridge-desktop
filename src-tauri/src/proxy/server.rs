use crate::diagnostics::{run_host_diagnosis, HostDiagnosis};
use crate::storage::{HostInfo, Storage};
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::RwLock;

use super::websocket::WebSocketHandler;

const LOOPBACK_HOST: &str = "127.0.0.1";

type HttpResponse = Response<Full<Bytes>>;

pub struct ProxyServer {
    port: u16,
    listener: TcpListener,
    storage: Arc<RwLock<Storage>>,
    last_diagnosis: Arc<RwLock<Option<HostDiagnosis>>>,
}

impl ProxyServer {
    pub async fn bind_on(
        port: u16,
        storage: Arc<RwLock<Storage>>,
        last_diagnosis: Arc<RwLock<Option<HostDiagnosis>>>,
    ) -> Result<Self, String> {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let listener = TcpListener::bind(addr)
            .await
            .map_err(|err| format!("Port {} is unavailable: {}", port, err))?;
        Ok(Self {
            port,
            listener,
            storage,
            last_diagnosis,
        })
    }

    pub async fn run(self) -> Result<(), Box<dyn std::error::Error>> {
        let addr = SocketAddr::from(([127, 0, 0, 1], self.port));
        tracing::info!("Proxy server listening on http://{}", addr);

        let ws_handler = Arc::new(WebSocketHandler::new(self.storage.clone(), self.port));

        loop {
            let (stream, _) = self.listener.accept().await?;
            let io = TokioIo::new(stream);
            let ws_handler = ws_handler.clone();
            let local_port = self.port;
            let last_diagnosis = self.last_diagnosis.clone();

            tokio::spawn(async move {
                let service = service_fn(move |req| {
                    let ws_handler = ws_handler.clone();
                    let last_diagnosis = last_diagnosis.clone();
                    async move { handle_request(req, ws_handler, local_port, last_diagnosis).await }
                });

                if let Err(err) = http1::Builder::new()
                    .preserve_header_case(true)
                    .title_case_headers(true)
                    .serve_connection(io, service)
                    .with_upgrades()
                    .await
                {
                    tracing::error!("Error serving connection: {:?}", err);
                }
            });
        }
    }
}

async fn handle_request(
    req: Request<hyper::body::Incoming>,
    ws_handler: Arc<WebSocketHandler>,
    local_port: u16,
    last_diagnosis: Arc<RwLock<Option<HostDiagnosis>>>,
) -> Result<HttpResponse, hyper::Error> {
    let method = req.method().clone();
    let uri = req.uri().clone();
    let headers = req.headers().clone();
    let path = uri.path().to_string();

    tracing::info!("{} {}", method, uri);

    let is_websocket = headers
        .get("upgrade")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.eq_ignore_ascii_case("websocket"))
        .unwrap_or(false);

    if is_websocket {
        if path == "/ws" || path.starts_with("/c_webskt") {
            return ws_handler.handle_upgrade(req).await;
        }
        return Ok(not_found());
    }

    if is_local_http_route(method.as_str(), path.as_str()) {
        return match (method.as_str(), path.as_str()) {
            ("GET", request_path) if is_clodopfuncs_path(request_path) => {
                handle_clodopfuncs(ws_handler, local_port).await
            }
            ("GET", "/demo/index.html") => Ok(handle_demo_index(local_port)),
            ("GET", "/api/status") => handle_status(ws_handler).await,
            ("GET", "/api/diag/last") => handle_diag_last(ws_handler, last_diagnosis).await,
            ("POST", "/api/bind") => handle_bind(req, ws_handler).await,
            ("POST", "/api/unbind") => handle_unbind(ws_handler).await,
            _ => Ok(not_found()),
        };
    }

    if should_proxy_bound_http_request(method.as_str(), path.as_str()) {
        return Ok(forward_bound_http_request(req, ws_handler).await);
    }

    Ok(not_found())
}

fn is_local_http_route(method: &str, path: &str) -> bool {
    matches!(
        (method, path),
        ("GET", request_path) if is_clodopfuncs_path(request_path)
    ) || matches!(
        (method, path),
        ("GET", "/demo/index.html")
            | ("GET", "/api/status")
            | ("GET", "/api/diag/last")
            | ("POST", "/api/bind")
            | ("POST", "/api/unbind")
    )
}

fn should_proxy_bound_http_request(method: &str, path: &str) -> bool {
    // `/api/*` is the desktop app contract and should never be forwarded upstream.
    !is_local_http_route(method, path) && !path.starts_with("/api/")
}

fn is_clodopfuncs_path(path: &str) -> bool {
    path.eq_ignore_ascii_case("/clodopfuncs.js") || path.eq_ignore_ascii_case("/lodopfuncs.js")
}

fn handle_demo_index(local_port: u16) -> HttpResponse {
    let template = include_str!("../../../demo/index.html");
    let body = rewrite_demo_index(template, local_port);

    Response::builder()
        .status(StatusCode::OK)
        .header("Content-Type", "text/html; charset=utf-8")
        .body(Full::new(Bytes::from(body)))
        .expect("demo response should be valid")
}

async fn handle_clodopfuncs(
    ws_handler: Arc<WebSocketHandler>,
    local_port: u16,
) -> Result<HttpResponse, hyper::Error> {
    let storage = ws_handler.storage.read().await;
    let bound_host = storage.get_bound_host().await;
    drop(storage);

    match bound_host {
        Some(host) => match fetch_and_replace_clodopfuncs(&host, local_port).await {
            Ok(content) => Ok(Response::builder()
                .status(StatusCode::OK)
                .header("Content-Type", "application/javascript; charset=utf-8")
                .body(Full::new(Bytes::from(content)))
                .expect("CLodopfuncs response should be valid")),
            Err(err) => Ok(string_response(
                StatusCode::BAD_GATEWAY,
                format!("Failed to fetch CLodopfuncs.js: {}", err),
            )),
        },
        None => Ok(string_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "No host bound",
        )),
    }
}

async fn forward_bound_http_request(
    req: Request<hyper::body::Incoming>,
    ws_handler: Arc<WebSocketHandler>,
) -> HttpResponse {
    let bound_host = {
        let storage = ws_handler.storage.read().await;
        storage.get_bound_host().await
    };

    let Some(host) = bound_host else {
        return string_response(StatusCode::SERVICE_UNAVAILABLE, "No host bound");
    };

    match execute_bound_http_request(req, &host).await {
        Ok(response) => response,
        Err(err) => string_response(
            StatusCode::BAD_GATEWAY,
            format!("Failed to proxy request: {}", err),
        ),
    }
}

async fn execute_bound_http_request(
    req: Request<hyper::body::Incoming>,
    host: &HostInfo,
) -> Result<HttpResponse, Box<dyn std::error::Error>> {
    let (parts, body) = req.into_parts();
    let body_bytes = BodyExt::collect(body).await?.to_bytes();
    let remote_url = build_remote_http_url(host, &parts.uri);

    // Preserve the original request shape, but let reqwest rebuild hop-by-hop details.
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()?;
    let mut request_builder = client.request(parts.method, remote_url);

    for (name, value) in parts.headers.iter() {
        if should_forward_request_header(name.as_str()) {
            request_builder = request_builder.header(name, value);
        }
    }

    if !body_bytes.is_empty() {
        request_builder = request_builder.body(body_bytes);
    }

    let remote_response = request_builder.send().await?;
    let status = remote_response.status();
    let headers = remote_response.headers().clone();
    let bytes = remote_response.bytes().await?;

    let mut response_builder = Response::builder().status(status);
    // Response header filtering prevents duplicated hop-by-hop state on the local side.
    for (name, value) in headers.iter() {
        if should_forward_response_header(name.as_str()) {
            response_builder = response_builder.header(name, value);
        }
    }

    Ok(response_builder
        .body(Full::new(bytes))
        .expect("proxied response should be valid"))
}

fn build_remote_http_url(host: &HostInfo, uri: &hyper::Uri) -> String {
    match uri.query() {
        Some(query) => format!("http://{}:{}{}?{}", host.ip, host.port, uri.path(), query),
        None => format!("http://{}:{}{}", host.ip, host.port, uri.path()),
    }
}

fn should_forward_request_header(name: &str) -> bool {
    !matches!(
        name.to_ascii_lowercase().as_str(),
        "host" | "connection" | "content-length" | "transfer-encoding" | "upgrade"
    )
}

fn should_forward_response_header(name: &str) -> bool {
    !matches!(
        name.to_ascii_lowercase().as_str(),
        "connection" | "content-length" | "transfer-encoding" | "upgrade"
    )
}

async fn fetch_and_replace_clodopfuncs(
    host: &HostInfo,
    local_port: u16,
) -> Result<String, Box<dyn std::error::Error>> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()?;
    let url = format!("http://{}:{}/CLodopfuncs.js", host.ip, host.port);

    let resp = client.get(&url).send().await?;
    if !resp.status().is_success() {
        return Err(format!("Remote server returned {}", resp.status()).into());
    }

    let content = resp.text().await?;
    Ok(rewrite_clodopfuncs(&content, host, local_port))
}

fn rewrite_clodopfuncs(content: &str, host: &HostInfo, local_port: u16) -> String {
    let escaped_ip = regex::escape(&host.ip);

    // Replace protocol+ip+port first.
    let protocol_re = regex::Regex::new(&format!(r"(https?|wss?)://{}:{}", escaped_ip, host.port))
        .expect("protocol regex should compile");
    let replaced_protocol = protocol_re.replace_all(content, |caps: &regex::Captures| {
        format!("{}://{}:{}", &caps[1], LOOPBACK_HOST, local_port)
    });

    // Replace plain ip:port.
    let ip_port_re =
        regex::Regex::new(&format!(r"{}:{}", escaped_ip, host.port)).expect("ip:port regex");
    let replaced_ip_port = ip_port_re.replace_all(
        &replaced_protocol,
        format!("{}:{}", LOOPBACK_HOST, local_port),
    );

    // Replace standalone IP.
    let ip_re = regex::Regex::new(&format!(r"\b{}\b", escaped_ip)).expect("ip regex");
    let replaced_ip = ip_re
        .replace_all(&replaced_ip_port, LOOPBACK_HOST)
        .to_string();

    // C-Lodop scripts may still use localhost/127.0.0.1 with static ports.
    // Force all local loopback websocket/http targets to the active proxy port.
    let loopback_with_protocol_re =
        regex::Regex::new(r"(https?|wss?)://(?:localhost|127\.0\.0\.1):\d+")
            .expect("loopback protocol regex");
    let replaced_loopback_protocol = loopback_with_protocol_re
        .replace_all(&replaced_ip, |caps: &regex::Captures| {
            format!("{}://{}:{}", &caps[1], LOOPBACK_HOST, local_port)
        });

    let loopback_ip_port_re =
        regex::Regex::new(r"(?:localhost|127\.0\.0\.1):\d+").expect("loopback ip:port regex");
    let replaced_loopback_ip_port = loopback_ip_port_re.replace_all(
        &replaced_loopback_protocol,
        format!("{}:{}", LOOPBACK_HOST, local_port),
    );

    replaced_loopback_ip_port.replace("localhost", LOOPBACK_HOST)
}

fn rewrite_demo_index(template: &str, local_port: u16) -> String {
    let script_url = format!("http://{}:{}/CLodopfuncs.js", LOOPBACK_HOST, local_port);
    let mut body = template.to_string();

    for pattern in [
        r#"https?://localhost:\d+/CLodopfuncs\.js"#,
        r#"https?://127\.0\.0\.1:\d+/CLodopfuncs\.js"#,
    ] {
        let re = regex::Regex::new(pattern).expect("demo script regex should compile");
        body = re.replace_all(&body, script_url.as_str()).to_string();
    }

    body
}

async fn handle_status(ws_handler: Arc<WebSocketHandler>) -> Result<HttpResponse, hyper::Error> {
    let storage = ws_handler.storage.read().await;
    let bound_host = storage.get_bound_host().await;
    drop(storage);

    let (online, error) = match &bound_host {
        Some(host) => match verify_host_reachable(&host.ip, host.port, 1_500).await {
            Ok(_) => (true, Option::<String>::None),
            Err(err) => (false, Some(err)),
        },
        None => (false, Some("未绑定主机".to_string())),
    };

    let body = serde_json::json!({
        "boundHost": bound_host,
        "status": {
            "online": online,
            "error": error
        }
    });

    Ok(json_response(StatusCode::OK, body))
}

async fn handle_diag_last(
    ws_handler: Arc<WebSocketHandler>,
    last_diagnosis: Arc<RwLock<Option<HostDiagnosis>>>,
) -> Result<HttpResponse, hyper::Error> {
    let bound_host = {
        let storage = ws_handler.storage.read().await;
        storage.get_bound_host().await
    };

    let Some(host) = bound_host else {
        return Ok(json_response(
            StatusCode::OK,
            serde_json::json!({
                "summary": {
                    "ok": false,
                    "phase": "idle",
                    "error": "未绑定主机"
                }
            }),
        ));
    };

    let diagnosis = run_host_diagnosis(&host.ip, Some(host.port), 1_500).await;
    {
        let mut last = last_diagnosis.write().await;
        *last = Some(diagnosis.clone());
    }

    Ok(json_response(
        StatusCode::OK,
        serde_json::to_value(diagnosis).unwrap_or_else(|_| {
            serde_json::json!({
                "summary": {
                    "ok": false,
                    "phase": "unknown",
                    "error": "诊断序列化失败"
                }
            })
        }),
    ))
}

#[derive(Debug, Deserialize)]
struct BindHostPayload {
    ip: String,
    port: u16,
}

async fn handle_bind(
    req: Request<hyper::body::Incoming>,
    ws_handler: Arc<WebSocketHandler>,
) -> Result<HttpResponse, hyper::Error> {
    let mut body = req.into_body();
    let bytes = BodyExt::collect(&mut body).await?.to_bytes();
    let payload = match serde_json::from_slice::<BindHostPayload>(&bytes) {
        Ok(payload) => payload,
        Err(err) => {
            return Ok(string_response(
                StatusCode::BAD_REQUEST,
                format!("Invalid payload: {}", err),
            ))
        }
    };

    if payload.ip.trim().is_empty() || payload.port == 0 {
        return Ok(string_response(
            StatusCode::BAD_REQUEST,
            "IP and port required",
        ));
    }

    if let Err(err) = verify_host_reachable(&payload.ip, payload.port, 1_500).await {
        return Ok(string_response(
            StatusCode::BAD_REQUEST,
            format!("Host not reachable: {}", err),
        ));
    }

    let mut storage = ws_handler.storage.write().await;
    let set_result = storage
        .set_bound_host(HostInfo {
            ip: payload.ip.clone(),
            port: payload.port,
            hostname: None,
            os: None,
            version: None,
            rtt: None,
            tcp_ok: Some(true),
            script_ok: Some(true),
            timestamp: chrono::Utc::now().timestamp_millis(),
        })
        .await;
    drop(storage);

    match set_result {
        Ok(_) => Ok(json_response(
            StatusCode::OK,
            serde_json::json!({
                "success": true,
                "host": {
                    "ip": payload.ip,
                    "port": payload.port
                }
            }),
        )),
        Err(err) => Ok(string_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to persist binding: {}", err),
        )),
    }
}

async fn handle_unbind(ws_handler: Arc<WebSocketHandler>) -> Result<HttpResponse, hyper::Error> {
    let mut storage = ws_handler.storage.write().await;
    let clear_result = storage.clear_bound_host().await;
    drop(storage);

    match clear_result {
        Ok(_) => Ok(json_response(
            StatusCode::OK,
            serde_json::json!({ "success": true }),
        )),
        Err(err) => Ok(string_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to clear binding: {}", err),
        )),
    }
}

pub async fn verify_host_reachable(ip: &str, port: u16, timeout_ms: u64) -> Result<(), String> {
    let addr = format!("{}:{}", ip, port);
    let timeout = Duration::from_millis(timeout_ms.clamp(200, 15_000));

    match tokio::time::timeout(timeout, TcpStream::connect(&addr)).await {
        Ok(Ok(_)) => {}
        Ok(Err(err)) => return Err(format!("TCP connect failed: {}", err)),
        Err(_) => return Err("TCP connect timeout".to_string()),
    }

    let http_timeout = Duration::from_millis((timeout_ms * 2).clamp(500, 20_000));
    let client = reqwest::Client::builder()
        .timeout(http_timeout)
        .build()
        .map_err(|err| format!("HTTP client init failed: {}", err))?;

    for endpoint in ["c_sysmessage", "CLodopfuncs.js"] {
        let url = format!("http://{}:{}/{}", ip, port, endpoint);
        match client.get(&url).send().await {
            Ok(resp) if resp.status().is_success() => return Ok(()),
            Ok(_) => continue,
            Err(_) => continue,
        }
    }

    Err("Host reachable but C-Lodop endpoints are unavailable".to_string())
}

fn json_response(status: StatusCode, body: serde_json::Value) -> HttpResponse {
    Response::builder()
        .status(status)
        .header("Content-Type", "application/json; charset=utf-8")
        .body(Full::new(Bytes::from(body.to_string())))
        .expect("json response should be valid")
}

fn string_response(status: StatusCode, body: impl Into<String>) -> HttpResponse {
    Response::builder()
        .status(status)
        .header("Content-Type", "text/plain; charset=utf-8")
        .body(Full::new(Bytes::from(body.into())))
        .expect("string response should be valid")
}

fn not_found() -> HttpResponse {
    string_response(StatusCode::NOT_FOUND, "Not Found")
}

#[cfg(test)]
mod tests {
    use super::{
        is_clodopfuncs_path, is_local_http_route, should_proxy_bound_http_request, ProxyServer,
    };
    use crate::storage::{HostInfo, Storage, StorageData};
    use std::path::PathBuf;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::sync::RwLock;
    use tokio::time::{sleep, Duration};

    #[test]
    fn recognizes_uppercase_clodopfuncs_path() {
        assert!(is_clodopfuncs_path("/CLodopfuncs.js"));
    }

    #[test]
    fn recognizes_lowercase_clodopfuncs_path() {
        assert!(is_clodopfuncs_path("/clodopfuncs.js"));
    }

    #[test]
    fn recognizes_lodopfuncs_alias_path() {
        assert!(is_clodopfuncs_path("/LodopFuncs.js"));
    }

    #[test]
    fn rejects_non_matching_paths() {
        assert!(!is_clodopfuncs_path("/resources/lodop/LodopFuncs.js"));
        assert!(!is_clodopfuncs_path("/clodopfuncs"));
        assert!(!is_clodopfuncs_path("/clodopfuncs.js/extra"));
        assert!(!is_clodopfuncs_path("/lodopfuncs"));
    }

    #[test]
    fn keeps_builtin_proxy_routes_local() {
        assert!(is_local_http_route("GET", "/CLodopfuncs.js"));
        assert!(is_local_http_route("GET", "/demo/index.html"));
        assert!(is_local_http_route("GET", "/api/status"));
        assert!(is_local_http_route("GET", "/api/diag/last"));
        assert!(is_local_http_route("POST", "/api/bind"));
        assert!(is_local_http_route("POST", "/api/unbind"));
    }

    #[test]
    fn marks_clodop_http_assets_for_remote_proxying() {
        assert!(should_proxy_bound_http_request("GET", "/c_dopreview"));
        assert!(should_proxy_bound_http_request("POST", "/c_dopostdatas"));
        assert!(should_proxy_bound_http_request("GET", "/c_lastresult.js"));
        assert!(should_proxy_bound_http_request("GET", "/images/c_winclose.png"));
    }

    #[test]
    fn excludes_builtin_routes_from_remote_proxying() {
        assert!(!should_proxy_bound_http_request("GET", "/CLodopfuncs.js"));
        assert!(!should_proxy_bound_http_request("GET", "/api/status"));
        assert!(!should_proxy_bound_http_request("POST", "/api/bind"));
    }

    #[tokio::test]
    async fn proxies_preview_requests_to_bound_host() {
        let (remote_port, remote_task) = spawn_mock_http_server("preview-ok").await;
        let proxy_port = bind_test_proxy(remote_port).await;

        let response = reqwest::get(format!(
            "http://127.0.0.1:{}/c_dopreview?times=1&tid=test&iw=200&ih=100",
            proxy_port
        ))
        .await
        .expect("proxy request should succeed");

        assert_eq!(response.status(), reqwest::StatusCode::OK);
        assert_eq!(response.text().await.expect("body text"), "preview-ok");

        let captured = remote_task.await.expect("remote task should finish");
        assert!(captured.starts_with("get /c_dopreview?times=1&tid=test&iw=200&ih=100"));
    }

    #[tokio::test]
    async fn proxies_post_payloads_to_bound_host() {
        let (remote_port, remote_task) = spawn_mock_http_server("post-ok").await;
        let proxy_port = bind_test_proxy(remote_port).await;

        let response = reqwest::Client::new()
            .post(format!("http://127.0.0.1:{}/c_dopostdatas", proxy_port))
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body("charset=%E4%B8%82&tid=test&post=abc")
            .send()
            .await
            .expect("proxy post should succeed");

        assert_eq!(response.status(), reqwest::StatusCode::OK);
        assert_eq!(response.text().await.expect("body text"), "post-ok");

        let captured = remote_task.await.expect("remote task should finish");
        assert!(captured.starts_with("post /c_dopostdatas http/1.1"));
        assert!(captured.contains("content-type: application/x-www-form-urlencoded"));
        assert!(captured.ends_with("charset=%e4%b8%82&tid=test&post=abc"));
    }

    async fn bind_test_proxy(remote_port: u16) -> u16 {
        let proxy_port = allocate_test_port().await;
        let storage = Arc::new(RwLock::new(build_test_storage(remote_port)));
        let diagnosis = Arc::new(RwLock::new(None));
        let server = ProxyServer::bind_on(proxy_port, storage, diagnosis)
            .await
            .expect("proxy should bind");

        tokio::spawn(async move {
            let _ = server.run().await;
        });
        sleep(Duration::from_millis(120)).await;

        proxy_port
    }

    fn build_test_storage(remote_port: u16) -> Storage {
        let path = PathBuf::from(format!(
            "/tmp/lodop-bridge-desktop-proxy-test-{}.json",
            remote_port
        ));

        Storage::from_test_data(
            path,
            StorageData {
                bound_host: Some(HostInfo {
                    ip: "127.0.0.1".to_string(),
                    port: remote_port,
                    hostname: None,
                    os: None,
                    version: None,
                    rtt: None,
                    tcp_ok: Some(true),
                    script_ok: Some(true),
                    timestamp: 0,
                }),
                ..StorageData::default()
            },
        )
    }

    async fn allocate_test_port() -> u16 {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("ephemeral port bind should succeed");
        let port = listener
            .local_addr()
            .expect("local addr should exist")
            .port();
        drop(listener);
        port
    }

    async fn spawn_mock_http_server(response_body: &'static str) -> (u16, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("mock remote server should bind");
        let port = listener
            .local_addr()
            .expect("local addr should exist")
            .port();

        let task = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept should succeed");
            let request = read_full_http_request(&mut stream).await;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_body.len(),
                response_body
            );
            stream
                .write_all(response.as_bytes())
                .await
                .expect("response write should succeed");
            request
        });

        (port, task)
    }

    async fn read_full_http_request(stream: &mut tokio::net::TcpStream) -> String {
        let mut buffer = Vec::new();
        let mut chunk = [0_u8; 1024];

        loop {
            let read = stream
                .read(&mut chunk)
                .await
                .expect("request read should succeed");
            if read == 0 {
                break;
            }

            buffer.extend_from_slice(&chunk[..read]);

            if let Some(header_end) = find_test_header_end(&buffer) {
                let header_text = String::from_utf8_lossy(&buffer[..header_end]).to_string();
                let content_length = parse_test_content_length(&header_text);
                let body_len = buffer.len().saturating_sub(header_end + 4);
                if body_len >= content_length {
                    break;
                }
            }
        }

        String::from_utf8_lossy(&buffer).to_string().to_ascii_lowercase()
    }

    fn find_test_header_end(buffer: &[u8]) -> Option<usize> {
        buffer.windows(4).position(|window| window == b"\r\n\r\n")
    }

    fn parse_test_content_length(headers: &str) -> usize {
        headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                if name.eq_ignore_ascii_case("content-length") {
                    return value.trim().parse::<usize>().ok();
                }
                None
            })
            .unwrap_or(0)
    }
}
