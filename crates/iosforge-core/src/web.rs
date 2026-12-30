//! The self-hosted web server: sign-in, HTTPS, request checks, and the JSON and SSE API.

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, DefaultBodyLimit, Form, Path as UrlPath, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_server::tls_rustls::RustlsConfig;
use base64::Engine;
use serde_json::{json, Value};
use tokio_stream::wrappers::UnboundedReceiverStream;

use crate::error::{ForgeError, Result};
use crate::paths::{detect_host, ForgePaths};
use crate::ui_server::{random_token, ForgeUIState};
use crate::util::{ok, set_mode_600, set_mode_700, sha256_hex, warn};

const APP_HTML: &str = include_str!("../../../ui/index.html");
const APP_JS: &str = include_str!("../../../ui/app.js");
const APP_CSS: &str = include_str!("../../../ui/style.css");
const LOGIN_HTML: &str = include_str!("../../../ui/login.html");

const IDLE_LIMIT: Duration = Duration::from_secs(12 * 60 * 60);
const TOTAL_LIMIT: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const MAX_FAILURES: u32 = 5;
const LOCKOUT: Duration = Duration::from_secs(60);

pub struct UiOptions {
    pub host: String,
    pub port: u16,
    pub open_browser: bool,
    /// Serve plain HTTP on a network address (only behind an HTTPS proxy).
    pub insecure_http: bool,
    /// Extra host names browsers may use to reach this server.
    pub allow_hosts: Vec<String>,
}

fn key_path(paths: &ForgePaths) -> PathBuf {
    paths.state.join("access-key")
}

fn write_private(path: &Path, content: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        set_mode_700(dir)?;
    }
    // Create empty and lock down first, so the secret is never briefly readable by others.
    std::fs::write(path, "")?;
    set_mode_600(path)?;
    std::fs::write(path, content)?;
    Ok(())
}

/// The sign-in key, created on first use. `reset` replaces it, which signs everyone out.
pub fn access_key(paths: &ForgePaths, reset: bool) -> Result<String> {
    let path = key_path(paths);
    if !reset {
        if let Ok(key) = std::fs::read_to_string(&path) {
            let key = key.trim().to_string();
            if key.len() >= 24 {
                return Ok(key);
            }
        }
    }
    let key = random_token();
    write_private(&path, &key)?;
    Ok(key)
}

struct Session {
    csrf: String,
    key_hash: String,
    created: Instant,
    seen: Instant,
}

struct Web {
    ui: Arc<ForgeUIState>,
    sessions: Mutex<HashMap<String, Session>>,
    failures: Mutex<HashMap<IpAddr, (u32, Instant)>>,
    allow_hosts: Vec<String>,
    cookie: String,
    tls: bool,
}

/// DNS rebinding needs a domain name, so IP addresses are safe. Names must be known.
fn host_allowed(host_header: &str, allowed: &[String]) -> bool {
    let host = if let Some(rest) = host_header.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host_header.split(':').next().unwrap_or("")
    };
    host.parse::<IpAddr>().is_ok()
        || host.eq_ignore_ascii_case("localhost")
        || allowed.iter().any(|a| a.eq_ignore_ascii_case(host))
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}

/// HTTP/2 may split cookies over several headers, so read all of them.
fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|p| p.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v)
}

impl Web {
    /// Returns the CSRF token of a valid session.
    fn session(&self, headers: &HeaderMap) -> Option<String> {
        let id = cookie_value(headers, &self.cookie)?;
        let key_hash = sha256_hex(access_key(&self.ui.paths, false).ok()?.as_bytes());
        let mut sessions = self.sessions.lock().unwrap();
        sessions.retain(|_, s| {
            s.key_hash == key_hash
                && s.seen.elapsed() < IDLE_LIMIT
                && s.created.elapsed() < TOTAL_LIMIT
        });
        let session = sessions.get_mut(id)?;
        session.seen = Instant::now();
        Some(session.csrf.clone())
    }

    fn set_cookie(&self, value: &str, headers: &HeaderMap, max_age: u64) -> String {
        let secure = if self.tls || header_str(headers, "x-forwarded-proto") == "https" {
            "; Secure"
        } else {
            ""
        };
        format!(
            "{}={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}{secure}",
            self.cookie
        )
    }
}

fn error_json(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

/// Every request passes here: host check, origin check, sign-in, CSRF, then security headers.
async fn guard(State(web): State<Arc<Web>>, req: Request, next: Next) -> Response {
    let headers = req.headers();
    // HTTP/2 carries the host in the request target instead of a Host header.
    let host = match req.uri().authority() {
        Some(authority) => authority.to_string(),
        None => header_str(headers, "host").to_string(),
    };
    let path = req.uri().path().to_string();
    let writes = req.method() != Method::GET && req.method() != Method::HEAD;
    let origin = header_str(headers, "origin");
    let public = matches!(path.as_str(), "/login" | "/style.css");

    let response = if !host_allowed(&host, &web.allow_hosts) {
        error_json(
            StatusCode::MISDIRECTED_REQUEST,
            "Unknown host name. Start iosforge with --allow-host <name>.",
        )
    } else if writes && !origin.is_empty() && origin.split_once("://").map(|o| o.1) != Some(&host) {
        error_json(StatusCode::FORBIDDEN, "Cross-site request blocked")
    } else if public {
        next.run(req).await
    } else {
        match web.session(headers) {
            None if path.starts_with("/api/") => {
                error_json(StatusCode::UNAUTHORIZED, "Sign in first")
            }
            None => Redirect::to("/login").into_response(),
            Some(csrf)
                if writes
                    && path.starts_with("/api/")
                    && header_str(headers, "x-iosforge-token") != csrf =>
            {
                error_json(StatusCode::FORBIDDEN, "Invalid or missing session token")
            }
            Some(_) => next.run(req).await,
        }
    };

    let mut response = response;
    let out = response.headers_mut();
    for (name, value) in [
        ("content-security-policy", "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'self'"),
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        // Not "no-referrer": that would make browsers send "Origin: null" on the sign-in form.
        ("referrer-policy", "same-origin"),
        ("cache-control", "no-store"),
    ] {
        out.insert(name, HeaderValue::from_static(value));
    }
    response
}

fn login_page(message: &str, status: StatusCode) -> Response {
    (status, Html(LOGIN_HTML.replace("__MESSAGE__", message))).into_response()
}

async fn login_form() -> Response {
    login_page("", StatusCode::OK)
}

async fn login(
    State(web): State<Arc<Web>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let ip = peer.ip();
    {
        let mut failures = web.failures.lock().unwrap();
        failures.retain(|_, (_, at)| at.elapsed() < LOCKOUT);
        if failures.get(&ip).is_some_and(|(n, _)| *n >= MAX_FAILURES) {
            return login_page(
                "Too many attempts. Wait a minute and try again.",
                StatusCode::TOO_MANY_REQUESTS,
            );
        }
    }
    let Ok(key) = access_key(&web.ui.paths, false) else {
        return login_page(
            "The server cannot read its sign-in key.",
            StatusCode::INTERNAL_SERVER_ERROR,
        );
    };
    let key_hash = sha256_hex(key.as_bytes());
    let given = form.get("key").map(|k| k.trim()).unwrap_or("");
    // Comparing hashes leaks nothing useful about the key through timing.
    if sha256_hex(given.as_bytes()) != key_hash {
        let mut failures = web.failures.lock().unwrap();
        let entry = failures.entry(ip).or_insert((0, Instant::now()));
        *entry = (entry.0 + 1, Instant::now());
        return login_page("That key is not right.", StatusCode::UNAUTHORIZED);
    }
    web.failures.lock().unwrap().remove(&ip);
    let id = random_token();
    web.sessions.lock().unwrap().insert(
        id.clone(),
        Session {
            csrf: random_token(),
            key_hash,
            created: Instant::now(),
            seen: Instant::now(),
        },
    );
    let cookie = web.set_cookie(&id, &headers, TOTAL_LIMIT.as_secs());
    ([(header::SET_COOKIE, cookie)], Redirect::to("/")).into_response()
}

async fn logout(State(web): State<Arc<Web>>, headers: HeaderMap) -> Response {
    if let Some(id) = cookie_value(&headers, &web.cookie) {
        web.sessions.lock().unwrap().remove(id);
    }
    let cookie = web.set_cookie("", &headers, 0);
    ([(header::SET_COOKIE, cookie)], Redirect::to("/login")).into_response()
}

async fn index(State(web): State<Arc<Web>>, headers: HeaderMap) -> Html<String> {
    let csrf = web.session(&headers).unwrap_or_default();
    Html(APP_HTML.replace("__IOSFORGE_TOKEN__", &csrf))
}

async fn app_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        APP_JS,
    )
}

async fn style_css() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], APP_CSS)
}

/// The state methods run subprocesses, so keep them off the async threads.
async fn blocking<F>(web: Arc<Web>, work: F) -> Response
where
    F: FnOnce(Arc<ForgeUIState>) -> Result<Value> + Send + 'static,
{
    let ui = Arc::clone(&web.ui);
    match tokio::task::spawn_blocking(move || work(ui)).await {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(e)) => {
            let status = if e.exit_code() == 404 {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            };
            error_json(status, &e.to_string())
        }
        Err(_) => error_json(StatusCode::INTERNAL_SERVER_ERROR, "Task failed"),
    }
}

async fn read_api(State(web): State<Arc<Web>>, UrlPath(what): UrlPath<String>) -> Response {
    blocking(web, move |ui| {
        Ok(match what.as_str() {
            "state" => ui.state_json(),
            "project" => ui.project_json(),
            "doctor" => ui.doctor_json(),
            "update" => ui.update_json(),
            _ => return Err(ForgeError::with_code("Not found", 404)),
        })
    })
    .await
}

async fn status_api(State(web): State<Arc<Web>>, UrlPath(what): UrlPath<String>) -> Response {
    blocking(web, move |ui| {
        Ok(match what.as_str() {
            "signing" => ui.signing_status_json(),
            "sim" => ui.sim_status_json(),
            _ => return Err(ForgeError::with_code("Not found", 404)),
        })
    })
    .await
}

async fn write_api(
    State(web): State<Arc<Web>>,
    UrlPath((group, action)): UrlPath<(String, String)>,
    Json(body): Json<Value>,
) -> Response {
    blocking(web, move |ui| match (group.as_str(), action.as_str()) {
        ("project", "select") => {
            let path = body.get("path").and_then(|v| v.as_str()).unwrap_or("");
            ui.select_project(path)
                .map(|p| json!({ "active_project": p }))
        }
        ("project", "init") => ui.init_project_api(&body),
        ("project", "adopt") => ui.adopt_project_api(&body),
        ("signing", "request") => ui.signing_request_api(&body),
        ("signing", "store") => ui.signing_store_api(&body),
        ("signing", "asc") => ui.signing_asc_api(&body),
        _ => Err(ForgeError::with_code("Not found", 404)),
    })
    .await
}

async fn start_job(State(web): State<Arc<Web>>, Json(body): Json<Value>) -> Response {
    blocking(web, move |ui| {
        let action = body.get("action").and_then(|v| v.as_str()).unwrap_or("");
        let job = ui.start_job(action, &body)?;
        Ok(serde_json::to_value(job).unwrap_or_default())
    })
    .await
}

async fn cancel_job(State(web): State<Arc<Web>>, UrlPath(id): UrlPath<String>) -> Response {
    blocking(web, move |ui| {
        Ok(serde_json::to_value(ui.cancel_job(&id)?).unwrap_or_default())
    })
    .await
}

async fn stream_job(State(web): State<Arc<Web>>, UrlPath(id): UrlPath<String>) -> Response {
    let Ok((lines, status, exit_code, events)) = web.ui.subscribe_job(&id) else {
        return error_json(StatusCode::NOT_FOUND, "Job not found");
    };
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<std::result::Result<Event, Infallible>>();
    for line in lines {
        let _ = tx.send(Ok(
            Event::default().data(json!({ "type": "line", "text": line }).to_string())
        ));
    }
    if status != "running" {
        let done = json!({ "type": "done", "status": status, "exit_code": exit_code });
        let _ = tx.send(Ok(Event::default().data(done.to_string())));
    } else {
        std::thread::spawn(move || {
            for event in events {
                let data = serde_json::to_string(&event).unwrap_or_default();
                if tx.send(Ok(Event::default().data(data))).is_err() || event.event_type == "done" {
                    break;
                }
            }
        });
    }
    Sse::new(UnboundedReceiverStream::new(rx))
        .keep_alive(KeepAlive::default())
        .into_response()
}

async fn screenshot(
    State(web): State<Arc<Web>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let capture = query.get("capture").is_some_and(|v| v == "1");
    let ui = Arc::clone(&web.ui);
    match tokio::task::spawn_blocking(move || ui.capture_screenshot(capture)).await {
        Ok(Ok(png)) => ([(header::CONTENT_TYPE, "image/png")], png).into_response(),
        _ => error_json(StatusCode::NOT_FOUND, "No simulator screenshot available"),
    }
}

fn router(web: Arc<Web>) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/app.js", get(app_js))
        .route("/style.css", get(style_css))
        .route("/login", get(login_form).post(login))
        .route("/logout", post(logout))
        .route("/api/{what}", get(read_api))
        .route("/api/{what}/status", get(status_api))
        .route("/api/{group}/{action}", post(write_api))
        .route("/api/sim/screenshot", get(screenshot))
        .route("/api/jobs", post(start_job))
        .route("/api/jobs/{id}/cancel", post(cancel_job))
        .route("/api/jobs/{id}/stream", get(stream_job))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn_with_state(Arc::clone(&web), guard))
        .with_state(web)
}

/// The SHA-256 a browser shows in its certificate details.
fn fingerprint(pem: &str) -> String {
    let body: String = pem.lines().filter(|l| !l.starts_with('-')).collect();
    let der = base64::engine::general_purpose::STANDARD
        .decode(body.trim())
        .unwrap_or_default();
    sha256_hex(&der)
}

/// Load or create the self-signed certificate and return it with its fingerprint.
fn certificate(paths: &ForgePaths, names: &[String]) -> Result<(String, String, String)> {
    let dir = paths.state.join("tls");
    let (cert_path, key_path) = (dir.join("cert.pem"), dir.join("key.pem"));
    if let (Ok(cert), Ok(key)) = (
        std::fs::read_to_string(&cert_path),
        std::fs::read_to_string(&key_path),
    ) {
        let print = fingerprint(&cert);
        return Ok((cert, key, print));
    }
    let made = rcgen::generate_simple_self_signed(names.to_vec())
        .map_err(|e| ForgeError::new(format!("Could not create a certificate: {e}")))?;
    let cert = made.cert.pem();
    let key = made.signing_key.serialize_pem();
    write_private(&key_path, &key)?;
    write_private(&cert_path, &cert)?;
    let print = fingerprint(&cert);
    Ok((cert, key, print))
}

fn machine_names() -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(name) = std::fs::read_to_string("/etc/hostname") {
        let name = name.trim().to_string();
        if !name.is_empty() {
            names.push(format!("{name}.local"));
            names.push(name);
        }
    }
    names
}

pub fn is_loopback(host: &str) -> bool {
    host == "localhost" || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

pub fn run_web(paths: ForgePaths, project_dir: Option<&Path>, opts: UiOptions) -> Result<()> {
    let listener = TcpListener::bind((opts.host.as_str(), opts.port))
        .map_err(|e| ForgeError::new(format!("Failed to bind {}:{}: {e}", opts.host, opts.port)))?;
    let port = listener.local_addr()?.port();
    let tls = !is_loopback(&opts.host) && !opts.insecure_http;
    let mut allow_hosts = machine_names();
    allow_hosts.extend(opts.allow_hosts.clone());

    access_key(&paths, false)?;
    let pem = if tls {
        let mut names = vec!["localhost".to_string(), "127.0.0.1".to_string()];
        names.extend(allow_hosts.clone());
        if opts
            .host
            .parse::<IpAddr>()
            .is_ok_and(|ip| !ip.is_unspecified())
        {
            names.push(opts.host.clone());
        }
        Some(certificate(&paths, &names)?)
    } else {
        None
    };

    let web = Arc::new(Web {
        ui: ForgeUIState::new(paths, project_dir, None),
        sessions: Mutex::new(HashMap::new()),
        failures: Mutex::new(HashMap::new()),
        allow_hosts,
        cookie: format!("iosforge_{port}"),
        tls,
    });

    let shown = if opts.host == "0.0.0.0" || opts.host == "::" {
        "<this machine's address>".to_string()
    } else {
        opts.host.clone()
    };
    let scheme = if tls { "https" } else { "http" };
    ok(&format!("iosforge is running at {scheme}://{shown}:{port}"));
    println!("  Sign-in key: run `iosforge key` in a terminal on this machine.");
    if let Some((_, _, fingerprint)) = &pem {
        println!("  Your browser will warn once about the self-signed certificate.");
        println!("  Certificate fingerprint (SHA-256): {fingerprint}");
    } else if !is_loopback(&opts.host) {
        warn("Plain HTTP on a network address: use this only behind an HTTPS proxy.");
    }
    println!("  Press Ctrl+C to stop.");

    let restarted = std::env::var_os("IOSFORGE_RESTARTED").is_some();
    if opts.open_browser && !restarted && is_loopback(&opts.host) && !detect_host().is_container {
        crate::ui_server::open_browser_window(&format!("{scheme}://localhost:{port}"));
    }

    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(async move {
        let service = router(web).into_make_service_with_connect_info::<SocketAddr>();
        listener.set_nonblocking(true)?;
        match pem {
            Some((cert, key, _)) => {
                let config = RustlsConfig::from_pem(cert.into_bytes(), key.into_bytes()).await?;
                axum_server::from_tcp_rustls(listener, config)?
                    .serve(service)
                    .await?;
            }
            None => axum_server::from_tcp(listener)?.serve(service).await?,
        }
        Ok::<(), std::io::Error>(())
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use tower::ServiceExt;

    fn app(dir: &Path) -> (Router, Arc<Web>, String) {
        let paths = ForgePaths {
            home: dir.join("h"),
            state: dir.join("s"),
            signing_dir: dir.join("k"),
        };
        let key = access_key(&paths, false).unwrap();
        let web = Arc::new(Web {
            ui: ForgeUIState::new(paths, None, None),
            sessions: Mutex::new(HashMap::new()),
            failures: Mutex::new(HashMap::new()),
            allow_hosts: vec!["forge.example".into()],
            cookie: "iosforge_1".into(),
            tls: true,
        });
        (router(Arc::clone(&web)), web, key)
    }

    async fn send(
        app: &Router,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> (StatusCode, HeaderMap, String) {
        let mut req = Request::builder().method(method).uri(path);
        if !headers.iter().any(|h| h.0 == "host") {
            req = req.header("host", "127.0.0.1:1");
        }
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let mut req = req.body(Body::from(body.to_string())).unwrap();
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([10, 0, 0, 9], 5000))));
        let res = app.clone().oneshot(req).await.unwrap();
        let (parts, body) = res.into_parts();
        let bytes = to_bytes(body, 1 << 22).await.unwrap();
        (
            parts.status,
            parts.headers,
            String::from_utf8_lossy(&bytes).to_string(),
        )
    }

    const FORM: (&str, &str) = ("content-type", "application/x-www-form-urlencoded");

    #[tokio::test]
    async fn nothing_is_reachable_without_signing_in() {
        let tmp = tempfile::tempdir().unwrap();
        let (app, _, _) = app(tmp.path());
        for path in [
            "/api/state",
            "/api/doctor",
            "/api/sim/screenshot",
            "/api/jobs/x/stream",
        ] {
            assert_eq!(
                send(&app, "GET", path, &[], "").await.0,
                StatusCode::UNAUTHORIZED,
                "{path}"
            );
        }
        assert_eq!(
            send(&app, "POST", "/api/jobs", &[], "{}").await.0,
            StatusCode::UNAUTHORIZED
        );
        for path in ["/", "/app.js"] {
            assert_eq!(
                send(&app, "GET", path, &[], "").await.0,
                StatusCode::SEE_OTHER,
                "{path}"
            );
        }
        let forged = [("cookie", "iosforge_1=guess")];
        assert_eq!(
            send(&app, "GET", "/api/state", &forged, "").await.0,
            StatusCode::UNAUTHORIZED
        );
    }

    #[tokio::test]
    async fn sign_in_csrf_origin_host_logout_and_key_reset() {
        let tmp = tempfile::tempdir().unwrap();
        let (app, web, key) = app(tmp.path());

        let (status, headers, _) =
            send(&app, "POST", "/login", &[FORM], &format!("key={key}")).await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        let set = headers["set-cookie"].to_str().unwrap();
        for flag in ["HttpOnly", "SameSite=Strict", "Secure"] {
            assert!(set.contains(flag), "{set}");
        }
        let cookie = set.split(';').next().unwrap().to_string();
        let auth = [("cookie", cookie.as_str())];

        let (status, headers, html) = send(&app, "GET", "/", &auth, "").await;
        assert_eq!(status, StatusCode::OK);
        assert!(headers["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("script-src 'self';"));
        let csrf = web
            .sessions
            .lock()
            .unwrap()
            .values()
            .next()
            .unwrap()
            .csrf
            .clone();
        assert!(html.contains(&csrf) && !html.contains(&key));

        // A write needs the CSRF token and a same-site origin.
        let json_type = ("content-type", "application/json");
        let body = r#"{"path":"/"}"#;
        let (status, ..) = send(
            &app,
            "POST",
            "/api/project/select",
            &[auth[0], json_type],
            body,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let ok_headers = [auth[0], json_type, ("x-iosforge-token", csrf.as_str())];
        let (status, ..) = send(&app, "POST", "/api/project/select", &ok_headers, body).await;
        assert_eq!(status, StatusCode::OK);
        let evil = [
            auth[0],
            json_type,
            ("x-iosforge-token", csrf.as_str()),
            ("origin", "https://evil.example"),
        ];
        let (status, ..) = send(&app, "POST", "/api/project/select", &evil, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // DNS rebinding: unknown names are refused, configured names work.
        let (status, ..) = send(
            &app,
            "GET",
            "/api/state",
            &[auth[0], ("host", "evil.example")],
            "",
        )
        .await;
        assert_eq!(status, StatusCode::MISDIRECTED_REQUEST);
        let (status, ..) = send(
            &app,
            "GET",
            "/api/state",
            &[auth[0], ("host", "forge.example")],
            "",
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        // Resetting the key ends existing sessions.
        access_key(&web.ui.paths, true).unwrap();
        assert_eq!(
            send(&app, "GET", "/api/state", &auth, "").await.0,
            StatusCode::UNAUTHORIZED
        );

        let key = access_key(&web.ui.paths, false).unwrap();
        let (_, headers, _) = send(&app, "POST", "/login", &[FORM], &format!("key={key}")).await;
        let cookie = headers["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();
        send(&app, "POST", "/logout", &[("cookie", &cookie)], "").await;
        assert_eq!(
            send(&app, "GET", "/api/state", &[("cookie", &cookie)], "")
                .await
                .0,
            StatusCode::UNAUTHORIZED
        );
    }

    #[tokio::test]
    async fn repeated_wrong_keys_lock_out_even_the_right_one() {
        let tmp = tempfile::tempdir().unwrap();
        let (app, _, key) = app(tmp.path());
        for _ in 0..MAX_FAILURES {
            let (status, ..) = send(&app, "POST", "/login", &[FORM], "key=wrong").await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
        let (status, ..) = send(&app, "POST", "/login", &[FORM], &format!("key={key}")).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn http2_requests_with_split_cookies_work() {
        let tmp = tempfile::tempdir().unwrap();
        let (app, _, key) = app(tmp.path());
        let (_, headers, _) = send(&app, "POST", "/login", &[FORM], &format!("key={key}")).await;
        let cookie = headers["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();
        let mut req = Request::builder()
            .uri("https://127.0.0.1:1/api/state")
            .header("cookie", "other=1")
            .header("cookie", cookie)
            .body(Body::empty())
            .unwrap();
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([10, 0, 0, 9], 5000))));
        assert_eq!(app.oneshot(req).await.unwrap().status(), StatusCode::OK);
    }

    #[cfg(unix)]
    #[test]
    fn secrets_are_private_files() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let (_, web, _) = app(tmp.path());
        certificate(&web.ui.paths, &["localhost".into()]).unwrap();
        for file in ["access-key", "tls/key.pem"] {
            let mode = std::fs::metadata(web.ui.paths.state.join(file))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "{file}");
        }
    }
}
