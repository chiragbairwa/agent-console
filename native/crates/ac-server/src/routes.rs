//! Port of `src/server.ts`: the HTTP and WebSocket server of the console.
//!
//! One fallback handler does what the `fetch` function of the TS server does, in the same order:
//! the page, `/`, the public files, the viewer, the token check, then the sockets and the routes.
//!
//! Rulings:
//! - The page and its files are public (as the Bun HTML routes are). They come from `web_assets`.
//! - `handleTool` of the TS options is not ported. The route always uses `ac_core::tools::handle_tool`.
//! - The server reads the local tmux from the registry (`Registry::local_tmux`).
//! - A TS exception that Bun turns into a plain 500 is a JSON `{ "error": text }` with status 500 here.

use std::path::Path;
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ac_core::agents::{ADAPTERS, validate_agent};
use ac_core::branches::list_branches;
use ac_core::dirs::{ListDirsOpts, list_dirs};
use ac_core::external::{last_messages, transcript_path};
use ac_core::hostcheck::check_host;
use ac_core::hostpool::{HostPool, PoolOpts};
use ac_core::hosts::{is_local, parse_ssh_config, validate_host};
use ac_core::paths::home_dir;
use ac_core::remotefs::{list_remote_branches, list_remote_dirs, list_remote_repos};
use ac_core::repos::list_repos;
use ac_core::sendtohost::{Deps, SendOpts, send_preview, send_to_host};
use ac_core::slug::resolve_name;
use ac_core::ssh::{HostLink, link_spawner};
use ac_core::tools::{ToolBody, handle_tool};
use ac_core::types::{By, Config, Host, Kind, LinkState, Role, StateEvent, Worker};
use ac_core::viewer::{
    DocList, doc_response, list_local_docs, list_remote_docs, read_local_doc, read_remote_doc,
};
use ac_core::workers::{NeedDecision, Registry, SpawnInput, WorktreeInput};
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, FromRequest, FromRequestParts, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, Request, StatusCode, Uri};
use axum::response::Response;
use rand::RngCore;
use serde_json::{Map, Value, json};
use tokio::sync::{broadcast, mpsc, watch};
use tokio::task::JoinHandle;

use crate::appwindow::{ICON_SVG, manifest};
use crate::hookserver::{HookBody, handle_hook};
use crate::mcp::{
    HttpReply, check_post_headers, handle_mcp_http, handle_mcp_post, http_error, http_other_method,
};
use crate::pty::{PtyHub, SinkMsg};
use crate::serve::spawn_detached;
use crate::web_assets::{WEB_ASSETS, WEB_VERSION};

/// The options of `start_server`.
pub struct ServerOpts {
    pub reg: Registry,
    pub cfg: Config,
    pub token: String,
    /// The port to bind. 0 takes a free port.
    pub port: u16,
    /// The remote hosts. Default: the hosts of the registry, else an empty pool.
    pub hosts: Option<HostPool>,
    /// The address to bind. Default `127.0.0.1`.
    pub hostname: Option<String>,
}

struct App {
    reg: Registry,
    cfg: Mutex<Config>,
    token: String,
    hosts: HostPool,
    hub: PtyHub,
    /// The capability for `/view/` URLs. It is not the console token: a viewed page can see its own URL.
    view_token: String,
    port: AtomicU16,
    host_events: broadcast::Sender<StateEvent>,
    state_subs: AtomicUsize,
    shutdown: watch::Sender<bool>,
}

/// A running server. Dropping it stops the server.
pub struct ServerHandle {
    app: Arc<App>,
    port: u16,
    tasks: Mutex<Vec<JoinHandle<()>>>,
}

impl ServerHandle {
    /// The bound port.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// How many state sockets are open (the TS `server.subscriberCount('state')`).
    pub fn state_subscribers(&self) -> usize {
        self.app.state_subs.load(Ordering::SeqCst)
    }

    /// Open the registry and host event streams without the WebSocket transport.
    pub fn local_events(
        &self,
    ) -> (
        StateEvent,
        broadcast::Receiver<StateEvent>,
        broadcast::Receiver<StateEvent>,
    ) {
        let hosts = self.app.host_events.subscribe();
        let (snapshot, events) = self.app.reg.snapshot_and_subscribe();
        (web_version(snapshot), events, hosts)
    }

    pub fn local_terminals(&self) -> PtyHub {
        self.app.hub.clone()
    }

    pub fn note_local_input(&self, id: &str) {
        self.app.reg.note_user_input(id);
    }

    /// Dispatch the same application request as the HTTP API without encoding the body or response.
    pub async fn local_request(&self, path: &str, body: Option<Value>) -> Result<Value, String> {
        let uri = path.parse::<axum::http::Uri>().map_err(|e| e.to_string())?;
        if !uri.path().starts_with("/api/") {
            return Err("not found".into());
        }
        let method = if body.is_some() {
            Method::POST
        } else {
            Method::GET
        };
        let body = body.filter(Value::is_object).unwrap_or_else(|| json!({}));
        let output = api(&self.app, &method, uri.path(), &query_pairs(&uri), &body).await;
        if (200..300).contains(&output.status) {
            Ok(output.value)
        } else {
            Err(output
                .value
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| output.value.to_string()))
        }
    }

    /// Stop the terminals and the sockets, and stop the server.
    pub fn stop(&self) {
        self.app.hub.close_all();
        let _ = self.app.shutdown.send(true);
        for t in self.tasks.lock().unwrap().drain(..) {
            t.abort();
        }
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Bind the port and start the server.
pub async fn start_server(o: ServerOpts) -> anyhow::Result<ServerHandle> {
    let hosts = o
        .hosts
        .or_else(|| o.reg.hosts())
        .unwrap_or_else(|| HostPool::new(vec![], PoolOpts::new(o.port, "")));
    let (host_events, _) = broadcast::channel(256);
    let (shutdown, _) = watch::channel(false);
    let mut bytes = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut bytes);
    let view_token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let app = Arc::new(App {
        hub: PtyHub::new(o.reg.clone()),
        reg: o.reg,
        cfg: Mutex::new(o.cfg),
        token: o.token,
        hosts,
        view_token,
        port: AtomicU16::new(o.port),
        host_events,
        state_subs: AtomicUsize::new(0),
        shutdown,
    });
    let addr = format!(
        "{}:{}",
        o.hostname.as_deref().unwrap_or("127.0.0.1"),
        o.port
    );
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    let port = listener.local_addr()?.port();
    app.port.store(port, Ordering::SeqCst);

    let mut tasks = vec![];
    // The state changes of the hosts go to the state sockets too.
    {
        let tx = app.host_events.clone();
        let hosts = app.hosts.clone();
        app.hosts
            .on_state(Arc::new(move |e: &ac_core::hostpool::PoolEvent| {
                let Ok(l) = hosts.link(&e.id) else { return };
                let ev = StateEvent::Host {
                    id: e.id.clone(),
                    state: l.state(),
                    latency_ms: l.latency_ms(),
                    last_error: l.last_error().filter(|s| !s.is_empty()),
                };
                let _ = tx.send(ev);
            }));
    }

    let router = Router::new().fallback(handle).with_state(app.clone());
    tasks.push(tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    }));
    Ok(ServerHandle {
        app,
        port,
        tasks: Mutex::new(tasks),
    })
}

// ---------- small helpers ----------

const JSON_TYPE: &str = "application/json;charset=utf-8";
const TEXT_TYPE: &str = "text/plain;charset=utf-8";
const REQUEST_BODY_LIMIT: usize = 4 * 1024 * 1024;

fn reply(status: u16, headers: &[(&str, &str)], body: impl Into<Body>) -> Response {
    let mut b = Response::builder().status(StatusCode::from_u16(status).unwrap_or(StatusCode::OK));
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    b.body(body.into()).unwrap()
}

struct ApiReply {
    status: u16,
    value: Value,
}

impl From<ApiReply> for Response {
    fn from(reply_body: ApiReply) -> Self {
        reply(
            reply_body.status,
            &[("content-type", JSON_TYPE)],
            reply_body.value.to_string(),
        )
    }
}

fn json_resp(value: Value, status: u16) -> ApiReply {
    ApiReply { status, value }
}

fn ok_json(v: Value) -> ApiReply {
    json_resp(v, 200)
}

fn err_json(status: u16, msg: impl AsRef<str>) -> ApiReply {
    json_resp(json!({ "error": msg.as_ref() }), status)
}

fn forbidden() -> Response {
    reply(403, &[("content-type", TEXT_TYPE)], "Forbidden")
}

fn http_reply(r: HttpReply) -> Response {
    let (status, headers, body) = r;
    let mut b = Response::builder().status(StatusCode::from_u16(status).unwrap_or(StatusCode::OK));
    for (k, v) in headers {
        b = b.header(k, v);
    }
    b.body(Body::from(body)).unwrap()
}

async fn request_body(parts: Parts, body: Body) -> Result<Bytes, StatusCode> {
    if header(&parts.headers, "content-length")
        .and_then(|length| length.parse::<u64>().ok())
        .is_some_and(|length| length > REQUEST_BODY_LIMIT as u64)
    {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    let mut req = Request::from_parts(parts, body);
    DefaultBodyLimit::max(REQUEST_BODY_LIMIT).apply(&mut req);
    Bytes::from_request(req, &()).await.map_err(|e| e.status())
}

async fn json_body(parts: Parts, body: Body) -> Result<Value, StatusCode> {
    match request_body(parts, body).await {
        Err(StatusCode::PAYLOAD_TOO_LARGE) => Err(StatusCode::PAYLOAD_TOO_LARGE),
        body => Ok(serde_json::from_slice(&body.unwrap_or_default()).unwrap_or_else(|_| json!({}))),
    }
}

fn to_value<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

fn header<'a>(h: &'a HeaderMap, name: &str) -> Option<&'a str> {
    h.get(name).and_then(|v| v.to_str().ok())
}

/// A comparison that takes the same time for equal-length inputs.
fn same_token(a: Option<&str>, b: &str) -> bool {
    match a {
        Some(a) if !a.is_empty() && a.len() == b.len() => {
            a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
        }
        _ => false,
    }
}

/// The value of the `ac_token` cookie: the hex digits after `ac_token=`.
fn cookie_token(h: &HeaderMap) -> Option<String> {
    let c = header(h, "cookie").unwrap_or("");
    for (i, seg) in c.split(';').enumerate() {
        let seg = if i == 0 { seg } else { seg.trim_start() };
        if let Some(v) = seg.strip_prefix("ac_token=") {
            let hex: String = v
                .chars()
                .take_while(|c| matches!(c, '0'..='9' | 'a'..='f'))
                .collect();
            if !hex.is_empty() {
                return Some(hex);
            }
        }
    }
    None
}

/// The pairs of the query string, decoded.
fn query_pairs(uri: &Uri) -> Vec<(String, String)> {
    Query::<Vec<(String, String)>>::try_from_uri(uri)
        .map(|q| q.0)
        .unwrap_or_default()
}

fn qget(q: &[(String, String)], key: &str) -> Option<String> {
    q.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

/// `decodeURIComponent`. `None` for a bad escape.
fn decode_component(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// JavaScript truthiness of a JSON value.
fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// `String(v)` for a JSON value.
/// JavaScript `String(v)` for a JSON value (review #19): an object is `[object Object]`, an array
/// joins its items with `,` (null items are empty), and a number uses the JavaScript form.
pub fn js_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
            (Some(i), _, _) => i.to_string(),
            (_, Some(u), _) => u.to_string(),
            (_, _, Some(f)) => js_number(f),
            _ => n.to_string(),
        },
        Value::Array(a) => a
            .iter()
            .map(|x| {
                if x.is_null() {
                    String::new()
                } else {
                    js_string(x)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}

/// The JavaScript text of a finite number: plain digits from 1e-6 up to 1e21, else the exponent form.
fn js_number(f: f64) -> String {
    if f == 0.0 {
        return "0".into();
    }
    let a = f.abs();
    if (1e-6..1e21).contains(&a) {
        if f.fract() == 0.0 {
            return format!("{f:.0}");
        }
        return format!("{f}");
    }
    let e = format!("{f:e}");
    match e.split_once('e') {
        Some((m, x)) if !x.starts_with('-') => format!("{m}e+{x}"),
        _ => e,
    }
}

/// `Number(v) || 0` for a JSON value.
fn num_or_zero(v: Option<&Value>) -> f64 {
    let n = match v {
        None => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                0.0
            } else {
                t.parse::<f64>().unwrap_or(f64::NAN)
            }
        }
        Some(_) => f64::NAN,
    };
    if n.is_nan() { 0.0 } else { n }
}

/// The first `n` UTF-16 units of a text (the TS `slice(0, n)`).
fn slice_units(s: &str, n: usize) -> String {
    let mut units = 0;
    let mut out = String::new();
    for c in s.chars() {
        units += c.len_utf16();
        if units > n {
            break;
        }
        out.push(c);
    }
    out
}

fn doc_list_json(l: &DocList, view: &str) -> Value {
    let mut m = Map::new();
    m.insert("root".into(), json!(l.root));
    let files: Vec<Value> = l
        .files
        .iter()
        .map(|f| {
            let mut o = Map::new();
            o.insert("path".into(), json!(f.path));
            if let Some(t) = f.mtime {
                if t.fract() == 0.0 && t.abs() < 9e15 {
                    o.insert("mtime".into(), json!(t as i64));
                } else {
                    o.insert("mtime".into(), json!(t));
                }
            }
            Value::Object(o)
        })
        .collect();
    m.insert("files".into(), Value::Array(files));
    // `0.7.0` writes `truncated` only when it is true (review #18).
    if l.truncated {
        m.insert("truncated".into(), json!(true));
    }
    if let Some(e) = &l.error {
        m.insert("error".into(), json!(e));
    }
    m.insert("view".into(), json!(view));
    Value::Object(m)
}

fn page_asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    let name = if path == "/app" {
        "index.html"
    } else {
        path.strip_prefix('/')?
    };
    WEB_ASSETS
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, t, b)| (*t, *b))
}

// ---------- the app ----------

// The `Err` of `up_link` and `remote_of` is the ready answer. A caller returns it at once.
#[allow(clippy::result_large_err)]
impl App {
    fn web_snapshot(&self) -> StateEvent {
        web_version(self.reg.snapshot())
    }

    fn port(&self) -> u16 {
        self.port.load(Ordering::SeqCst)
    }

    fn ok_hosts(&self) -> Vec<String> {
        let port = self.port();
        let mut ok = vec![format!("127.0.0.1:{port}"), format!("localhost:{port}")];
        // A remote console reaches this server through its reverse tunnel, on the tunnel port.
        for l in self.hosts.all() {
            if l.tunnel_port() != port {
                ok.push(format!("127.0.0.1:{}", l.tunnel_port()));
            }
        }
        ok
    }

    fn host_header_ok(&self, h: &HeaderMap) -> bool {
        self.ok_hosts()
            .iter()
            .any(|x| x == header(h, "host").unwrap_or(""))
    }

    fn host_ok(&self, h: &HeaderMap) -> bool {
        let ok = self.ok_hosts();
        if !ok.iter().any(|x| x == header(h, "host").unwrap_or("")) {
            return false;
        }
        match header(h, "origin") {
            None | Some("") => true,
            Some(o) => ok.iter().any(|x| o == format!("http://{x}")),
        }
    }

    fn authed(&self, h: &HeaderMap, q: &[(String, String)]) -> bool {
        self.host_ok(h)
            && (same_token(header(h, "x-ac-token"), &self.token)
                || same_token(qget(q, "token").as_deref(), &self.token)
                || same_token(cookie_token(h).as_deref(), &self.token))
    }

    /// The link of a remote host when it is up. A response for an unknown or a down host.
    fn up_link(&self, id: &str) -> Result<HostLink, ApiReply> {
        let Ok(link) = self.hosts.link(id) else {
            return Err(err_json(404, "unknown host"));
        };
        if link.state() == LinkState::Up {
            Ok(link)
        } else {
            Err(err_json(
                409,
                format!("{} is not connected", link.host().name),
            ))
        }
    }

    /// The link for `?host=<id>`. `None` for this machine.
    fn remote_of(&self, q: &[(String, String)]) -> Result<Option<HostLink>, ApiReply> {
        let id = qget(q, "host");
        if is_local(id.as_deref()) {
            return Ok(None);
        }
        self.up_link(&id.unwrap_or_default()).map(Some)
    }

    /// One file below the folder of a worker, for the file viewer.
    async fn serve_doc(
        &self,
        id: &str,
        encoded: &str,
        source: bool,
        theme: Option<&str>,
    ) -> Response {
        let not_found = || reply(404, &[("content-type", "text/plain")], "Not found");
        let Some(w) = self.reg.get(id) else {
            return not_found();
        };
        let mut parts = vec![];
        for seg in encoded.split('/') {
            match decode_component(seg) {
                Some(s) => parts.push(s),
                None => return not_found(),
            }
        }
        let rel = parts.join("/");
        let data = if is_local(w.host.as_deref()) {
            read_local_doc(Path::new(&w.cwd), &rel)
        } else {
            let link = match self.up_link(w.host.as_deref().unwrap_or("")) {
                Ok(l) => l,
                Err(r) => return r.into(),
            };
            read_remote_doc(&link_spawner(&link), &w.cwd, &rel).await
        };
        match data {
            Some(d) => {
                let r = doc_response(&rel, &d, source, theme);
                let mut b = Response::builder().status(r.status);
                for (k, v) in r.headers {
                    b = b.header(k, v);
                }
                b.body(Body::from(r.body)).unwrap()
            }
            None => not_found(),
        }
    }
}

/// The handler of every request.
async fn handle(State(app): State<Arc<App>>, req: Request<Body>) -> Response {
    let (mut parts, body) = req.into_parts();
    let path = parts.uri.path().to_string();
    let method = parts.method.clone();
    let q = query_pairs(&parts.uri);

    // The page and its files: public.
    if (method == Method::GET || method == Method::HEAD)
        && let Some((ty, bytes)) = page_asset(&path)
    {
        return reply(200, &[("content-type", ty)], bytes);
    }

    if path == "/" {
        if !app.host_ok(&parts.headers) || !same_token(qget(&q, "token").as_deref(), &app.token) {
            return forbidden();
        }
        let cookie = format!("ac_token={}; HttpOnly; SameSite=Strict; Path=/", app.token);
        return reply(
            302,
            &[("location", "/app"), ("set-cookie", &cookie)],
            Body::empty(),
        );
    }
    // Public: the window name and icon. Chrome fetches the manifest without cookies.
    if path == "/manifest.webmanifest" && app.host_ok(&parts.headers) {
        return reply(
            200,
            &[("content-type", "application/manifest+json")],
            manifest().to_string(),
        );
    }
    if path == "/icon.svg" && app.host_ok(&parts.headers) {
        return reply(200, &[("content-type", "image/svg+xml")], ICON_SVG);
    }
    // A sandboxed page sends "Origin: null", so only the Host header and the view token count here.
    if let Some((vt, id, rest)) = match_view(&path) {
        if method != Method::GET
            || !app.host_header_ok(&parts.headers)
            || !same_token(Some(vt), &app.view_token)
        {
            return forbidden();
        }
        let source = q.iter().any(|(k, _)| k == "source");
        return app
            .serve_doc(id, rest, source, qget(&q, "theme").as_deref())
            .await;
    }
    if !app.authed(&parts.headers, &q) {
        return forbidden();
    }
    if path == "/ws/state" {
        return match ws_upgrade(&mut parts).await {
            Some(ws) => {
                let a = app.clone();
                ws.on_upgrade(move |s| state_socket(a, s))
            }
            None => forbidden(),
        };
    }
    if let Some(id) = path.strip_prefix("/ws/term/")
        && is_id(id)
    {
        if app.reg.get(id).is_none() {
            return err_json(404, "unknown worker").into();
        }
        return match ws_upgrade(&mut parts).await {
            Some(ws) => {
                let a = app.clone();
                let id = id.to_string();
                ws.on_upgrade(move |s| term_socket(a, s, id))
            }
            None => forbidden(),
        };
    }
    if path.starts_with("/api/") {
        let body_json = if method == Method::POST {
            match json_body(parts, body).await {
                Ok(v) => v,
                Err(status) => return err_json(status.as_u16(), "Request body too large").into(),
            }
        } else {
            json!({})
        };
        let body_json = if body_json.is_object() {
            body_json
        } else {
            json!({})
        };
        return api(&app, &method, &path, &q, &body_json).await.into();
    }
    if method == Method::POST
        && let Some(ev) = path.strip_prefix("/hook/")
        && !ev.is_empty()
        && ev.chars().all(|c| c.is_ascii_alphabetic())
    {
        let id = header(&parts.headers, "x-ac-id").unwrap_or("").to_string();
        let payload = match json_body(parts, body).await {
            Ok(v) => v,
            Err(status) => return err_json(status.as_u16(), "Request body too large").into(),
        };
        let cfg = app.cfg.lock().unwrap().clone();
        let r = handle_hook(
            &app.reg,
            &cfg,
            HookBody {
                event: ev.to_string(),
                id,
                payload,
            },
        )
        .await;
        return ok_json(match r.get("output") {
            Some(o) if !o.is_null() => o.clone(),
            _ => json!({}),
        })
        .into();
    }
    if path == "/mcp" {
        let id = header(&parts.headers, "x-ac-id").unwrap_or("").to_string();
        // An unknown session id gives 404 before any header check.
        if app.reg.get(&id).is_none() {
            return http_reply(handle_mcp_http(&app.reg, &id, b"").await);
        }
        let protocol = header(&parts.headers, "mcp-protocol-version").map(str::to_string);
        if method != Method::POST {
            return http_reply(http_other_method(
                method.as_str(),
                header(&parts.headers, "accept"),
                protocol.as_deref(),
            ));
        }
        if let Some(r) = check_post_headers(
            header(&parts.headers, "accept"),
            header(&parts.headers, "content-type"),
        ) {
            return http_reply(r);
        }
        let bytes = match request_body(parts, body).await {
            Err(StatusCode::PAYLOAD_TOO_LARGE) => {
                return http_reply(http_error(
                    413,
                    -32000,
                    &format!(
                        "Payload Too Large: Request body must not exceed {REQUEST_BODY_LIMIT} bytes"
                    ),
                ));
            }
            body => body.unwrap_or_default(),
        };
        return http_reply(handle_mcp_post(&app.reg, &id, &bytes, protocol.as_deref()).await);
    }
    err_json(404, "not found").into()
}

fn is_id(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| matches!(c, 'a'..='z' | '0'..='9' | '-'))
}

/// `^/view/([0-9a-f]+)/([a-z0-9-]+)/(.+)$`
fn match_view(path: &str) -> Option<(&str, &str, &str)> {
    let rest = path.strip_prefix("/view/")?;
    let (tok, rest) = rest.split_once('/')?;
    if tok.is_empty() || !tok.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')) {
        return None;
    }
    let (id, file) = rest.split_once('/')?;
    if !is_id(id) || file.is_empty() {
        return None;
    }
    Some((tok, id, file))
}

async fn ws_upgrade(parts: &mut Parts) -> Option<WebSocketUpgrade> {
    WebSocketUpgrade::from_request_parts(parts, &()).await.ok()
}

// ---------- sockets ----------

fn web_version(mut event: StateEvent) -> StateEvent {
    if let StateEvent::Snapshot { version, .. } = &mut event {
        *version = Some(WEB_VERSION.to_string());
    }
    event
}

async fn state_socket(app: Arc<App>, mut socket: WebSocket) {
    let mut host_events = app.host_events.subscribe();
    let (snapshot, mut state_events) = app.reg.snapshot_and_subscribe();
    let mut shut = app.shutdown.subscribe();
    app.state_subs.fetch_add(1, Ordering::SeqCst);
    let snap = serde_json::to_string(&web_version(snapshot)).unwrap_or_default();
    if socket.send(Message::Text(snap.into())).await.is_ok() {
        loop {
            let event = tokio::select! {
                ev = host_events.recv() => ev,
                ev = state_events.recv() => ev,
                m = socket.recv() => match m {
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => continue,
                },
                _ = shut.changed() => break,
            };
            // After lag the client reconnects and receives a fresh snapshot.
            let Ok(event) = event else { break };
            let Ok(text) = serde_json::to_string(&event) else {
                break;
            };
            if socket.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
    }
    app.state_subs.fetch_sub(1, Ordering::SeqCst);
}

async fn term_socket(app: Arc<App>, mut socket: WebSocket, id: String) {
    let (tx, mut rx) = mpsc::channel::<SinkMsg>(crate::pty::VIEWER_QUEUE);
    let sid = app.hub.subscribe(&id, tx).await;
    let mut shut = app.shutdown.subscribe();
    loop {
        tokio::select! {
            m = rx.recv() => match m {
                Some(SinkMsg::Bytes(b)) => {
                    if socket.send(Message::Binary(b.into())).await.is_err() {
                        break;
                    }
                }
                Some(SinkMsg::Text(t)) => {
                    if socket.send(Message::Text(t.into())).await.is_err() {
                        break;
                    }
                }
                Some(SinkMsg::Close) | None => {
                    let _ = socket.send(Message::Close(None)).await;
                    break;
                }
            },
            m = socket.recv() => match m {
                Some(Ok(Message::Text(t))) => {
                    let t = t.as_str();
                    if t.starts_with("{\"resize\"") {
                        if let Ok(v) = serde_json::from_str::<Value>(t)
                            && let Some(a) = v.get("resize").and_then(Value::as_array)
                            && let (Some(c), Some(r)) = (
                                a.first().and_then(Value::as_f64),
                                a.get(1).and_then(Value::as_f64),
                            )
                        {
                            app.hub.resize(&id, c as u16, r as u16);
                        }
                    } else if t == "{\"typing\":1}" {
                        // Only real keystrokes (reported by the page) hold back queued messages.
                        // Automatic terminal replies also arrive as input bytes and must not.
                        app.reg.note_user_input(&id);
                    } else {
                        app.hub.input(&id, t.as_bytes());
                    }
                }
                Some(Ok(Message::Binary(b))) => app.hub.input(&id, &b),
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            },
            _ = shut.changed() => break,
        }
    }
    app.hub.unsubscribe(&id, sid);
}

// ---------- /api ----------

async fn api(
    app: &Arc<App>,
    method: &Method,
    path: &str,
    q: &[(String, String)],
    body: &Value,
) -> ApiReply {
    let parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let route = format!(
        "{} /{}",
        method.as_str(),
        parts.iter().take(2).copied().collect::<Vec<_>>().join("/")
    );
    let reg = &app.reg;
    let part = |i: usize| parts.get(i).copied();
    match route.as_str() {
        "GET /api/health" => ok_json(json!({ "ok": true })),
        "GET /api/state" => ok_json(to_value(&app.web_snapshot())),
        "POST /api/stop-all" => match reg.stop_all().await {
            Ok(r) => ok_json(to_value(&r)),
            Err(e) => err_json(409, e.to_string()),
        },
        "GET /api/dirs" => {
            let rl = match app.remote_of(q) {
                Ok(r) => r,
                Err(r) => return r,
            };
            let hidden = qget(q, "hidden").as_deref() == Some("1");
            let p = qget(q, "path");
            if let Some(link) = rl {
                return match list_remote_dirs(&link, p.as_deref(), hidden, None).await {
                    Ok(d) => ok_json(to_value(&d)),
                    Err(e) => err_json(500, e.to_string()),
                };
            }
            let roots = app.cfg.lock().unwrap().roots.clone();
            ok_json(to_value(&list_dirs(
                p.as_deref(),
                &ListDirsOpts { hidden, roots },
            )))
        }
        "GET /api/branches" => {
            let rl = match app.remote_of(q) {
                Ok(r) => r,
                Err(r) => return r,
            };
            let repo = qget(q, "path").unwrap_or_default();
            if rl.is_some() && repo.is_empty() {
                return err_json(404, "no such folder");
            }
            if let Some(link) = rl {
                return ok_json(to_value(&list_remote_branches(&link, &repo).await));
            }
            if repo.is_empty() || !Path::new(&repo).exists() {
                return err_json(404, "no such folder");
            }
            ok_json(to_value(&list_branches(&repo).await))
        }
        "GET /api/agents" => ok_json(Value::Array(
            ADAPTERS
                .iter()
                .map(|a| {
                    json!({
                        "id": a.id(), "label": a.label(), "icon": a.icon(), "color": a.color(),
                        "caps": to_value(&a.caps()), "options": to_value(&a.options()),
                    })
                })
                .collect(),
        )),
        "GET /api/repos" => {
            let rl = match app.remote_of(q) {
                Ok(r) => r,
                Err(r) => return r,
            };
            let (templates, roots): (Vec<String>, Vec<String>) = {
                let c = app.cfg.lock().unwrap();
                (
                    c.templates.iter().map(|t| t.name.clone()).collect(),
                    c.roots.clone(),
                )
            };
            let list = |v: &[ac_core::repos::Repo]| -> Value {
                Value::Array(
                    v.iter()
                        .map(|r| json!({ "name": r.name, "path": r.path }))
                        .collect(),
                )
            };
            if let Some(link) = rl {
                return match list_remote_repos(&link, &link.host().roots).await {
                    Ok(r) => ok_json(json!({ "repos": list(&r), "templates": templates })),
                    Err(e) => err_json(500, e.to_string()),
                };
            }
            ok_json(json!({ "repos": list(&list_repos(&roots)), "templates": templates }))
        }
        "GET /api/hosts" => {
            if part(2) == Some("import") {
                let home = std::env::var("HOME")
                    .ok()
                    .filter(|h| !h.is_empty())
                    .unwrap_or_else(home_dir);
                let text = std::fs::read_to_string(Path::new(&home).join(".ssh").join("config"))
                    .unwrap_or_default();
                return ok_json(to_value(&parse_ssh_config(&text)));
            }
            if part(3) == Some("check") {
                let Ok(link) = app.hosts.link(part(2).unwrap_or("")) else {
                    return err_json(404, "unknown host");
                };
                return ok_json(to_value(&check_host(&link, app.port()).await));
            }
            if parts.len() > 2 {
                return err_json(404, "not found");
            }
            let workers = reg.workers();
            let list: Vec<Value> = app
                .hosts
                .all()
                .iter()
                .map(|l| {
                    let h = l.host();
                    let mut o = match to_value(&h) {
                        Value::Object(m) => m,
                        _ => Map::new(),
                    };
                    o.insert("state".into(), to_value(&l.state()));
                    if let Some(ms) = l.latency_ms() {
                        o.insert("latencyMs".into(), json!(ms));
                    }
                    if let Some(e) = l.last_error().filter(|e| !e.is_empty()) {
                        o.insert("lastError".into(), json!(e));
                    }
                    o.insert(
                        "workers".into(),
                        json!(
                            workers
                                .iter()
                                .filter(|w| w.host.as_deref() == Some(h.id.as_str()))
                                .count()
                        ),
                    );
                    Value::Object(o)
                })
                .collect();
            ok_json(json!({ "hosts": list }))
        }
        "POST /api/hosts" => post_hosts(app, &parts, body).await,
        "POST /api/hook" => {
            let cfg = app.cfg.lock().unwrap().clone();
            let r = handle_hook(
                reg,
                &cfg,
                HookBody {
                    event: body.get("event").map(js_string).unwrap_or_default(),
                    id: body.get("id").map(js_string).unwrap_or_default(),
                    payload: body.get("payload").cloned().unwrap_or(Value::Null),
                },
            )
            .await;
            ok_json(r)
        }
        "POST /api/tool" => {
            let tmux = reg.local_tmux();
            let r = handle_tool(
                reg,
                &*tmux,
                ToolBody {
                    caller: body
                        .get("caller")
                        .map(js_string)
                        .unwrap_or_else(|| "undefined".into()),
                    tool: body
                        .get("tool")
                        .map(js_string)
                        .unwrap_or_else(|| "undefined".into()),
                    args: body.get("args").filter(|a| !a.is_null()).cloned(),
                },
            )
            .await;
            ok_json(r.to_json())
        }
        "POST /api/send" => post_send(app, body).await,
        "POST /api/links" => {
            let get = |k: &str| body.get(k).and_then(Value::as_str).map(str::to_string);
            let (a, b) = (get("a"), get("b"));
            let wa = a.as_deref().and_then(|x| reg.get(x));
            let wb = b.as_deref().and_then(|x| reg.get(x));
            let (Some(wa), Some(wb)) = (wa, wb) else {
                return err_json(404, "unknown worker");
            };
            if body.get("op").and_then(Value::as_str) == Some("cut") {
                reg.cut(&wa.id, &wb.id);
            } else if !reg.connect(&wa.id, &wb.id, By::You)
                && (wa.role == Role::Reviewer || wb.role == Role::Reviewer)
            {
                return err_json(409, "the reviewer links only to the advisor");
            }
            ok_json(json!({ "ok": true }))
        }
        "POST /api/needs" => {
            let decision = match body.get("decision").and_then(Value::as_str) {
                Some("allow") => Some(NeedDecision::Allow),
                Some("deny") => Some(NeedDecision::Deny),
                Some("answer") => Some(NeedDecision::Answer),
                Some("timeout") => Some(NeedDecision::Timeout),
                _ => None,
            };
            let ok = match decision {
                Some(d) => reg.resolve_need(
                    part(2).unwrap_or(""),
                    d,
                    body.get("text").and_then(Value::as_str),
                ),
                None => false,
            };
            json_resp(json!({ "ok": ok }), if ok { 200 } else { 404 })
        }
        "POST /api/advisor" => {
            if reg.get("advisor").is_none() {
                return err_json(404, "no advisor");
            }
            let Some(agent) = body.get("agent").and_then(Value::as_str) else {
                return err_json(400, "agent must be a string");
            };
            match reg.swap_advisor(agent).await {
                Ok(w) => ok_json(to_value(&w)),
                Err(e) => err_json(400, e.to_string()),
            }
        }
        "POST /api/reviewer" => {
            let action = part(2);
            if action.is_none() {
                if reg.get("advisor").is_none() {
                    return err_json(404, "no advisor");
                }
                let Some(agent) = body.get("agent").and_then(Value::as_str) else {
                    return err_json(400, "agent must be a string");
                };
                return match reg.add_reviewer(agent).await {
                    Ok(w) => ok_json(to_value(&w)),
                    Err(e) => err_json(400, e.to_string()),
                };
            }
            let action = action.unwrap();
            if action != "remove" && action != "swap-roles" {
                return err_json(404, "not found");
            }
            if reg.reviewer().is_none() {
                return err_json(404, "no reviewer");
            }
            if action == "remove" {
                return match reg.remove_reviewer().await {
                    Ok(()) => ok_json(json!({ "ok": true })),
                    Err(e) => err_json(400, e.to_string()),
                };
            }
            match reg.swap_roles().await {
                Ok(r) => ok_json(
                    json!({ "advisor": to_value(&r.advisor), "reviewer": to_value(&r.reviewer) }),
                ),
                Err(e) => err_json(400, e.to_string()),
            }
        }
        "GET /api/external" => {
            let list: Vec<Value> = reg
                .external_sessions()
                .iter()
                .map(|i| {
                    let s = &i.session;
                    json!({
                        "pid": s.pid, "sessionId": s.session_id, "cwd": s.cwd, "name": s.name,
                        "status": s.status, "startedAt": s.started_at, "ancestor": s.ancestor,
                        "known": i.known,
                    })
                })
                .collect();
            ok_json(json!({ "sessions": list }))
        }
        "POST /api/external" => {
            let pid = part(2).and_then(|p| p.parse::<f64>().ok());
            let ext = reg
                .external_sessions()
                .into_iter()
                .find(|e| pid.is_some_and(|p| f64::from(e.session.pid) == p));
            let Some(ext) = ext else {
                return err_json(404, "no such running session");
            };
            if body.get("mode").and_then(Value::as_str) == Some("adopt") {
                match reg.adopt(&ext.session).await {
                    Ok(w) => ok_json(to_value(&w)),
                    Err(e) => err_json(409, e.to_string()),
                }
            } else {
                ok_json(to_value(&reg.link(&ext.session)))
            }
        }
        "GET /api/workers" => get_workers(app, &parts, q).await,
        "POST /api/workers" => post_workers(app, &parts, body).await,
        _ => err_json(404, "not found"),
    }
}

async fn post_hosts(app: &Arc<App>, parts: &[&str], body: &Value) -> ApiReply {
    if parts.len() == 2 {
        let Some(list) = body.get("hosts").and_then(Value::as_array) else {
            return err_json(400, "hosts must be an array");
        };
        let mut out: Vec<Host> = vec![];
        for h in list {
            match validate_host(h) {
                Ok(v) => {
                    if out.iter().any(|x| x.id == v.id) {
                        return err_json(400, format!("duplicate host id {}", v.id));
                    }
                    out.push(v);
                }
                Err(e) => return err_json(400, e.to_string()),
            }
        }
        // Keep the on-disk config, live config and host list in the same order.
        let mut cfg = app.cfg.lock().unwrap();
        if let Err(e) = app.reg.store().save_hosts(&out) {
            return err_json(500, e.to_string());
        }
        cfg.hosts = Some(out.clone());
        // A replaced link that was up connects again in the background. The pool changes
        // its list at once, so this polls the future one time before it goes to a task.
        let hosts = app.hosts.clone();
        let mut fut = Box::pin(async move { hosts.set(out).await });
        let waker = futures_util::task::noop_waker();
        let mut cx = std::task::Context::from_waker(&waker);
        let pending = std::future::Future::poll(fut.as_mut(), &mut cx).is_pending();
        drop(cfg);
        if pending {
            tokio::spawn(fut);
        }
        return ok_json(json!({ "ok": true }));
    }
    let id = parts.get(2).copied().unwrap_or("");
    let Ok(link) = app.hosts.link(id) else {
        return err_json(404, "unknown host");
    };
    match parts.get(3).copied() {
        Some("shell") => match app.reg.open_shell(id).await {
            Ok(w) => ok_json(to_value(&w)),
            Err(e) => err_json(409, e.to_string()),
        },
        Some("connect") => {
            link.connect().await;
            host_state(&link)
        }
        Some("disconnect") => {
            link.disconnect().await;
            host_state(&link)
        }
        _ => err_json(404, "unknown action"),
    }
}

fn host_state(link: &HostLink) -> ApiReply {
    let mut o = Map::new();
    o.insert("ok".into(), json!(true));
    o.insert("state".into(), to_value(&link.state()));
    if let Some(e) = link.last_error().filter(|e| !e.is_empty()) {
        o.insert("lastError".into(), json!(e));
    }
    ok_json(Value::Object(o))
}

async fn post_send(app: &Arc<App>, body: &Value) -> ApiReply {
    let reg = &app.reg;
    let workers = reg.workers();
    let raw: Vec<Value> = body
        .get("targets")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let targets: Vec<Option<Worker>> = raw
        .iter()
        .map(|t| t.as_str().and_then(|s| resolve_name(s, &workers)).cloned())
        .collect();
    if targets.is_empty() || targets.iter().any(Option::is_none) {
        return err_json(404, "unknown target");
    }
    let targets: Vec<Worker> = targets.into_iter().flatten().collect();
    if let Some(l) = targets.iter().find(|t| t.kind == Some(Kind::Linked)) {
        return err_json(
            409,
            format!(
                "{} is linked: type in its own tab, or Move into Console",
                l.name
            ),
        );
    }
    let text = match body.get("text") {
        None | Some(Value::Null) => String::new(),
        Some(v) => js_string(v),
    };
    let mut results = Map::new();
    for w in &targets {
        match reg.deliver("you", &w.id, &text).await {
            Ok(d) => {
                results.insert(w.id.clone(), json!(d.as_str()));
            }
            Err(e) => return err_json(500, e.to_string()),
        }
    }
    let names: Vec<&str> = targets.iter().map(|w| w.name.as_str()).collect();
    reg.activity(&format!(
        "You \u{2192} {}: {}",
        names.join(", "),
        slice_units(&text, 80)
    ));
    ok_json(json!({ "results": results }))
}

async fn get_workers(app: &Arc<App>, parts: &[&str], q: &[(String, String)]) -> ApiReply {
    let reg = &app.reg;
    let w = reg.get(parts.get(2).copied().unwrap_or(""));
    let action = parts.get(3).copied();
    if let Some(w) = &w
        && action == Some("send-preview")
    {
        let to = qget(q, "to").unwrap_or_default();
        if app.hosts.link(&to).is_err() {
            return err_json(404, "unknown host");
        }
        return match send_preview(reg, &app.hosts, &w.id, &to, Deps::default()).await {
            Ok(p) => ok_json(to_value(&p)),
            Err(e) => err_json(500, e.to_string()),
        };
    }
    if let Some(w) = &w
        && action == Some("docs")
    {
        let view = format!("/view/{}/{}/", app.view_token, w.id);
        if is_local(w.host.as_deref()) {
            return ok_json(doc_list_json(&list_local_docs(Path::new(&w.cwd)), &view));
        }
        let link = match app.up_link(w.host.as_deref().unwrap_or("")) {
            Ok(l) => l,
            Err(r) => return r,
        };
        return ok_json(doc_list_json(
            &list_remote_docs(&link_spawner(&link), &w.cwd).await,
            &view,
        ));
    }
    let Some(w) = w else {
        return err_json(404, "not found");
    };
    if action != Some("transcript") {
        return err_json(404, "not found");
    }
    let messages = match w.session_id.as_deref().filter(|s| !s.is_empty()) {
        Some(sid) => last_messages(&transcript_path(&w.cwd, sid), 20),
        None => vec![],
    };
    ok_json(json!({ "messages": to_value(&messages) }))
}

async fn post_workers(app: &Arc<App>, parts: &[&str], body: &Value) -> ApiReply {
    let reg = &app.reg;
    if parts.len() == 2 {
        return create_worker(app, body).await;
    }
    let id = parts.get(2).copied().unwrap_or("");
    let action = parts.get(3).copied();
    let Some(w) = reg.get(id) else {
        return err_json(404, "unknown worker");
    };
    match action {
        Some("move") => reg.move_to(id, num_or_zero(body.get("x")), num_or_zero(body.get("y"))),
        Some("resize") => {
            if body.get("reset") == Some(&Value::Bool(true)) {
                reg.resize(id, None, None);
            } else {
                let f = |k: &str| {
                    body.get(k)
                        .and_then(Value::as_f64)
                        .filter(|n| n.is_finite())
                };
                let (Some(wd), Some(ht)) = (f("w"), f("h")) else {
                    return err_json(400, "w and h must be numbers");
                };
                reg.resize(id, Some(wd), Some(ht));
            }
        }
        Some("interrupt") => {
            if let Err(e) = reg.interrupt(id).await {
                return err_json(500, e.to_string());
            }
        }
        Some("stop") => {
            if let Err(e) = reg.stop(id).await {
                return err_json(409, e.to_string());
            }
        }
        Some("restart") => {
            let resume = body.get("resume") != Some(&Value::Bool(false));
            if let Err(e) = reg.restart(id, resume).await {
                return err_json(409, e.to_string());
            }
        }
        Some("remove") => {
            if w.kind == Some(Kind::Linked) {
                reg.unlink(id);
            } else if let Err(e) = reg.remove(id, None).await {
                return err_json(409, e.to_string());
            }
        }
        Some("send") => return send_worker(app, id, body).await,
        Some("open-editor") => open_editor(&w.cwd),
        _ => return err_json(404, "unknown action"),
    }
    ok_json(json!({ "ok": true }))
}

async fn send_worker(app: &Arc<App>, id: &str, body: &Value) -> ApiReply {
    let to = match body.get("to").and_then(Value::as_str) {
        Some(t) if !t.is_empty() => t.to_string(),
        _ => return err_json(400, "to must be a host id"),
    };
    if body.get("brief").is_some_and(|v| !v.is_string()) {
        return err_json(400, "brief must be a string");
    }
    if body.get("folder").is_some_and(|v| !v.is_string()) {
        return err_json(400, "folder must be a string");
    }
    if app.hosts.link(&to).is_err() {
        return err_json(404, "unknown host");
    }
    let opt = |k: &str| {
        body.get(k)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let r = send_to_host(
        &app.reg,
        &app.hosts,
        SendOpts {
            id: id.to_string(),
            to,
            branch: body.get("branch") != Some(&Value::Bool(false)),
            patch: body.get("patch") == Some(&Value::Bool(true)),
            brief: opt("brief"),
            folder: opt("folder"),
            stop_source: body.get("stopSource") == Some(&Value::Bool(true)),
        },
        Deps::default(),
    )
    .await;
    let mut o = Map::new();
    o.insert("steps".into(), to_value(&r.steps));
    if let Some(w) = &r.worker {
        o.insert("worker".into(), to_value(w));
    }
    ok_json(Value::Object(o))
}

/// Start the editor in the folder of a worker. A missing editor is not an error.
fn open_editor(cwd: &str) {
    if cfg!(windows) {
        spawn_detached(&["cmd", "/c", "code", cwd]);
    } else {
        spawn_detached(&["code", cwd]);
    }
}

async fn create_worker(app: &Arc<App>, body: &Value) -> ApiReply {
    const NEED: &str = "name and an existing repo path are needed";
    let reg = &app.reg;
    // A remote repo path lives on the host. Only a local path can be checked here.
    let host_val = body.get("host").filter(|v| !v.is_null());
    let host_str = host_val.map(js_string);
    let remote = !is_local(host_str.as_deref());
    let repo_ok_local = body
        .get("repo")
        .and_then(Value::as_str)
        .is_some_and(|r| Path::new(r).exists());
    if !truthy(body.get("name")) || !truthy(body.get("repo")) || (!remote && !repo_ok_local) {
        return err_json(400, NEED);
    }
    if remote {
        if !body.get("repo").is_some_and(Value::is_string) {
            return err_json(400, NEED);
        }
        if let Err(r) = app.up_link(host_str.as_deref().unwrap_or("")) {
            return r;
        }
    }
    if body.get("prompt").is_some_and(|v| !v.is_string()) {
        return err_json(400, "prompt must be a string");
    }
    let mut worktree = None;
    if truthy(body.get("worktree")) {
        let wt = body.get("worktree").unwrap();
        let branch = wt.get("branch").and_then(Value::as_str);
        let base_bad = wt.get("base").is_some_and(|b| !b.is_string());
        let Some(branch) = branch.filter(|_| !base_bad) else {
            return err_json(400, "worktree needs a branch name");
        };
        worktree = Some(WorktreeInput {
            branch: branch.to_string(),
            base: wt.get("base").and_then(Value::as_str).map(str::to_string),
            existing: truthy(wt.get("existing")),
        });
    }
    if body.get("agent").is_some_and(|v| !v.is_string()) {
        return err_json(400, "agent must be a string");
    }
    let default_agent = app.cfg.lock().unwrap().default_worker_agent.clone();
    let agent = body
        .get("agent")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or(default_agent);
    let v = match validate_agent(agent.as_deref(), body.get("options")) {
        Ok(v) => v,
        Err(e) => return err_json(400, e.to_string()),
    };
    // Workers only. A seat comes from ensure_advisor or add_reviewer, never from this route.
    // An allow-list: fields such as before_start never come from a client.
    let mut input = SpawnInput::new(
        body.get("name").map(js_string).unwrap_or_default(),
        body.get("repo").map(js_string).unwrap_or_default(),
    );
    input.role = Some(Role::Worker);
    input.worktree = worktree;
    input.template = body
        .get("template")
        .and_then(Value::as_str)
        .map(str::to_string);
    input.prompt = body
        .get("prompt")
        .and_then(Value::as_str)
        .map(str::to_string);
    input.resume = body.get("resume").and_then(Value::as_bool);
    input.agent = v.agent;
    input.options = Some(v.options);
    input.host = host_str.filter(|h| !h.is_empty());
    match reg.spawn(input).await {
        Ok(w) => ok_json(to_value(&w)),
        Err(e) => err_json(500, e.to_string()),
    }
}
