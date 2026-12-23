//! Télécommande : petit serveur HTTP local qui laisse le téléphone piloter l'application.
use crate::core::{Core, Ui};
use crate::player;
use crate::store::Config;
use serde_json::{json, Value};
use std::io::Read;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tiny_http::{Header, Method, Request, Response, Server};

const MAX_BODY: usize = 8192;
const MAX_WAITS: usize = 8;
static WAITING: AtomicUsize = AtomicUsize::new(0);

const ACTIONS: [&str; 30] = ["up", "down", "left", "right", "ok", "back", "subs", "audio", "prev", "next", "rw", "ff",
    "volup", "voldown", "menu", "info", "home", "mute", "subtoggle", "subup", "subdown", "playpause", "stop",
    "seekto", "setvol", "sid", "aid", "chapter", "subdelay", "chapters"];

const VIRTUAL: [&str; 7] = ["vethernet", "wsl", "virtualbox", "vmware", "docker", "tailscale", "virbr"];

/// Adresse à afficher dans le QR code.
pub fn url(cfg: &Config) -> String {
    let ip = if !cfg.lan_ip.trim().is_empty() {
        cfg.lan_ip.trim().to_string()
    } else {
        let ifaces: Vec<(String, Ipv4Addr)> = if_addrs::get_if_addrs().unwrap_or_default().into_iter().filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(v4) => Some((i.name, v4.ip)),
            _ => None,
        }).collect();
        let refs: Vec<(&str, Ipv4Addr)> = ifaces.iter().map(|(n, ip)| (n.as_str(), *ip)).collect();
        best_ip(&refs).unwrap_or(Ipv4Addr::LOCALHOST).to_string()
    };
    format!("http://{ip}:{}/?k={}", cfg.port, cfg.remote_token)
}

/// Meilleure IPv4 privée : 192.168.* puis 10.* puis 172.16-31.* ; interfaces virtuelles écartées.
fn best_ip(list: &[(&str, Ipv4Addr)]) -> Option<Ipv4Addr> {
    let mut best: Option<(u8, Ipv4Addr)> = None;
    for &(name, ip) in list {
        let low = name.to_lowercase();
        if VIRTUAL.iter().any(|v| low.contains(v)) || ip.is_loopback() || ip.is_unspecified() { continue }
        let rank = match ip.octets() {
            [192, 168, 137, 1] | [10, 42, 0, 1] => 3,      // partage de connexion du PC : seulement faute de mieux
            [192, 168, ..] => 0,
            [10, ..] => 1,
            [172, b, ..] if (16..=31).contains(&b) => 2,
            _ => continue,
        };
        if best.map_or(true, |(r, _)| rank < r) { best = Some((rank, ip)) }
    }
    best.map(|(_, ip)| ip)
}

/// Protection DNS rebinding : seul un littéral IP ou localhost est accepté dans Host.
fn host_ok(host: &str) -> bool {
    let h = host.trim();
    if let Some(rest) = h.strip_prefix('[') {
        let Some((addr, tail)) = rest.split_once(']') else { return false };
        let port = tail.is_empty() || tail.strip_prefix(':').is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
        return port && addr.parse::<Ipv6Addr>().is_ok();
    }
    let (name, port) = match h.split_once(':') { Some((n, p)) => (n, Some(p)), None => (h, None) };
    if port.is_some_and(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit())) { return false }
    name.eq_ignore_ascii_case("localhost") || name.parse::<Ipv4Addr>().is_ok()
}

fn hex(b: u8) -> Option<u8> {
    match b { b'0'..=b'9' => Some(b - b'0'), b'a'..=b'f' => Some(b - b'a' + 10), b'A'..=b'F' => Some(b - b'A' + 10), _ => None }
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push(h << 4 | l);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Chemin et paramètres de l'URL, percent-décodés.
fn target(url: &str) -> (String, Vec<(String, String)>) {
    let (path, q) = url.split_once('?').unwrap_or((url, ""));
    let params = q.split('&').filter(|s| !s.is_empty()).map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        (decode(k), decode(v))
    }).collect();
    (decode(path), params)
}

fn param<'a>(params: &'a [(String, String)], key: &str) -> Option<&'a str> {
    params.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

/// Comparaison en temps constant.
fn token_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        diff |= (a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0)) as usize;
    }
    diff == 0
}

fn authorized(core: &Core, k: Option<&str>) -> bool {
    let cfg = core.cfg.lock().unwrap();
    k.is_some_and(|k| !cfg.remote_token.is_empty() && token_eq(k, &cfg.remote_token))
}

/// Place d'attente longue ; libérée au `Drop`, même en cas d'erreur.
struct Slot;
impl Slot {
    fn take() -> Option<Slot> {
        WAITING.try_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < MAX_WAITS).then_some(n + 1)).ok().map(|_| Slot)
    }
}
impl Drop for Slot {
    fn drop(&mut self) { WAITING.fetch_sub(1, Ordering::AcqRel); }
}

pub fn start(core: Arc<Core>) {
    std::thread::spawn(move || serve(core));
}

fn serve(core: Arc<Core>) {
    let port = core.cfg.lock().unwrap().port;
    // Après une mise à jour, l'ancienne version met un instant à libérer le port.
    let server = (0..20).find_map(|_| Server::http(("0.0.0.0", port)).map_err(|_| std::thread::sleep(Duration::from_millis(300))).ok());
    let Some(server) = server.map(Arc::new) else { return core.toast("Le port de la télécommande est déjà pris") };
    for _ in 0..12 {
        let (server, core) = (server.clone(), core.clone());
        std::thread::spawn(move || loop {
            match server.recv() {
                Ok(req) => { let _ = handle(req, &core); }
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        });
    }
}

fn handle(mut req: Request, core: &Core) -> std::io::Result<()> {
    let host = req.headers().iter().find(|h| h.field.equiv("Host")).map(|h| h.value.as_str()).unwrap_or("");
    if !host_ok(host) {
        return send(req, 403, "text/plain; charset=utf-8", b"");
    }
    let method = req.method().clone();
    let (path, params) = target(req.url());
    if method == Method::Get && path == "/" {
        return send(req, 200, "text/html; charset=utf-8", include_str!("remote.html").as_bytes());
    }
    if !authorized(core, param(&params, "k")) {
        return send(req, 403, "text/plain; charset=utf-8", b"");
    }
    if method == Method::Get && path == "/state" {
        let seen = param(&params, "v").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        return send(req, 200, "application/json", state_body(core, seen).as_bytes());
    }
    if method == Method::Get && path == "/films" {
        return send(req, 200, "application/json", films_body(core).as_bytes());
    }
    if method == Method::Get {
        if let Some(id) = path.strip_prefix("/img/") {
            return match image(core, id) {
                Some((kind, bytes)) => send(req, 200, kind, &bytes),
                None => send(req, 404, "text/plain; charset=utf-8", b""),
            };
        }
    }
    if method == Method::Post && path == "/cmd" {
        let ctype = req.headers().iter().find(|h| h.field.equiv("Content-Type")).map(|h| h.value.as_str()).unwrap_or("");
        if !json_type(ctype) {
            return send(req, 415, "text/plain; charset=utf-8", b"");
        }
        let mut body = Vec::new();
        let read = {
            let mut limited = req.as_reader().take(MAX_BODY as u64 + 1);
            limited.read_to_end(&mut body)
        };
        if read.is_err() {
            return send(req, 400, "text/plain; charset=utf-8", b"");
        }
        if body.len() > MAX_BODY {
            return send(req, 413, "text/plain; charset=utf-8", b"");
        }
        let code = command(core, &body);
        // Le client ignore le corps de la réponse.
        return if code == 200 { send(req, 200, "application/json", b"{}") } else { send(req, code, "text/plain; charset=utf-8", b"") };
    }
    send(req, 404, "text/plain; charset=utf-8", b"")
}

fn json_type(v: &str) -> bool {
    v.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("application/json")
}

fn send(req: Request, status: u16, ctype: &str, body: &[u8]) -> std::io::Result<()> {
    let cache = if ctype.starts_with("image/") { "private, max-age=86400" } else { "no-store" };
    let mut res = Response::from_data(body.to_vec()).with_status_code(status);
    for (name, value) in [
        ("Content-Type", ctype),
        ("X-Content-Type-Options", "nosniff"),
        ("Referrer-Policy", "no-referrer"),
        ("Cache-Control", cache),
    ] {
        if let Ok(h) = Header::from_bytes(name.as_bytes(), value.as_bytes()) {
            res = res.with_header(h);
        }
    }
    req.respond(res)
}

fn state_body(core: &Core, seen: u64) -> String {
    let current = core.wait(0, Duration::ZERO);
    let v = if current > seen {
        current
    } else {
        match Slot::take() {
            Some(slot) => { let v = core.wait(seen, Duration::from_secs(25)); drop(slot); v }
            None => current,
        }
    };
    let playing = core.player().snap.lock().unwrap().clone();
    let field = core.field.lock().unwrap().clone().map(|(label, text)| json!({ "label": label, "text": text }));
    let status = {
        let s = core.status.lock().unwrap();
        json!({ "scanning": s.scanning, "left": s.left })
    };
    json!({ "v": v, "playing": playing, "field": field, "status": status }).to_string()
}

fn films_body(core: &Core) -> String {
    let cat = core.catalog();
    let list: Vec<Value> = cat.films.iter().map(|f| json!({
        "id": &f.id,
        "title": &f.title,
        "year": f.year,
        "saga": &f.saga,
        "seen": f.state.seen.is_some(),
        "resume": if f.state.pos > 0.0 { player::clock(f.state.pos) } else { String::new() },
        // À VÉRIFIER : booléen attendu côté client (simple test de vérité), pas une URL.
        "poster": f.poster.as_ref().is_some_and(|p| p.exists()),
    })).collect();
    Value::Array(list).to_string()
}

/// Lit uniquement l'affiche référencée par le catalogue, jamais un chemin de la requête.
fn image(core: &Core, id: &str) -> Option<(&'static str, Vec<u8>)> {
    let cat = core.catalog();
    let path = cat.films[cat.find(id)?].poster.as_ref()?;
    let ext = path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase());
    let kind = match ext.as_deref() {
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        _ => "application/octet-stream",
    };
    Some((kind, std::fs::read(path).ok()?))
}

fn action_ok(a: &str) -> bool { ACTIONS.contains(&a) }

fn valid_text(s: &str) -> bool {
    s.chars().count() <= 200 && !s.chars().any(char::is_control)
}

fn command(core: &Core, body: &[u8]) -> u16 {
    let Ok(v) = serde_json::from_slice::<Value>(body) else { return 400 };
    let Some(a) = v.get("a").and_then(Value::as_str) else { return 400 };
    let n = v.get("n").and_then(Value::as_f64).unwrap_or(0.0);
    match a {
        "play" | "restart" => {
            let Some(id) = v.get("id").and_then(Value::as_str) else { return 400 };
            if core.catalog().find(id).is_none() { return 400 }
            core.play(id, a == "restart");
            200
        }
        "open" => {
            let Some(id) = v.get("id").and_then(Value::as_str) else { return 400 };
            if core.catalog().find(id).is_none() { return 400 }
            let _ = core.ui.send(Ui::Open(id.to_string()));
            200
        }
        "type" => {
            let Some(text) = v.get("text").and_then(Value::as_str) else { return 400 };
            if !valid_text(text) { return 400 }
            let _ = core.ui.send(Ui::Typed(text.to_string()));
            200
        }
        a if action_ok(a) => { core.press(a, n, "telephone"); 200 }
        _ => 400,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_requete() {
        let (path, p) = target("/state?k=ab%63&v=12");
        assert_eq!(path, "/state");
        assert_eq!(param(&p, "k"), Some("abc"));
        assert_eq!(param(&p, "v"), Some("12"));
        let (path, p) = target("/");
        assert_eq!(path, "/");
        assert!(p.is_empty());
        let (path, p) = target("/cmd?k=x+y");
        assert_eq!(path, "/cmd");
        assert_eq!(param(&p, "k"), Some("x y"));
    }

    #[test]
    fn liste_blanche() {
        for a in ["up", "down", "left", "right", "ok", "back", "subs", "audio", "prev", "next", "rw", "ff", "volup",
            "voldown", "menu", "info", "home", "mute", "subtoggle", "subup", "subdown", "playpause", "stop", "seekto",
            "setvol", "sid", "aid", "chapter", "subdelay", "chapters"] {
            assert!(action_ok(a), "{a}");
        }
        for a in ["play", "open", "type", "click", "fullscreen", "unknown", ""] {
            assert!(!action_ok(a), "{a}");
        }
        assert!(valid_text("bonjour é"));
        assert!(valid_text(&"a".repeat(200)));
        assert!(!valid_text(&"a".repeat(201)));
        assert!(!valid_text("a\nb"));
        assert!(token_eq("abc", "abc"));
        assert!(!token_eq("abc", "abd"));
        assert!(!token_eq("abc", "ab"));
    }

    #[test]
    fn controle_hote() {
        for h in ["localhost", "localhost:8790", "LOCALHOST:1", "192.168.1.10", "192.168.1.10:8790", "10.0.0.1:80", "[::1]:8790"] {
            assert!(host_ok(h), "{h}");
        }
        for h in ["", "evil.com", "evil.com:8790", "192.168.1.10.evil.com", "localhost.evil.com", "::1", "localhost:", "http://localhost"] {
            assert!(!host_ok(h), "{h}");
        }
    }

    #[test]
    fn choix_ip() {
        let v = |a: u8, b: u8, c: u8, d: u8| Ipv4Addr::new(a, b, c, d);
        assert_eq!(best_ip(&[("Wi-Fi", v(10, 0, 0, 5)), ("eth0", v(192, 168, 1, 20))]), Some(v(192, 168, 1, 20)));
        assert_eq!(best_ip(&[("eth0", v(172, 20, 1, 2)), ("eth1", v(10, 0, 0, 9))]), Some(v(10, 0, 0, 9)));
        assert_eq!(best_ip(&[("eth0", v(172, 20, 1, 2))]), Some(v(172, 20, 1, 2)));
        assert_eq!(best_ip(&[("vEthernet (WSL)", v(192, 168, 1, 1)), ("docker0", v(192, 168, 1, 2)), ("eth0", v(10, 1, 1, 1))]), Some(v(10, 1, 1, 1)));
        assert_eq!(best_ip(&[("lo", v(127, 0, 0, 1)), ("eth0", v(8, 8, 8, 8))]), None);
        assert_eq!(best_ip(&[("eth0", v(172, 32, 0, 1))]), None);
        assert_eq!(best_ip(&[("Local Area Connection* 2", v(192, 168, 137, 1)), ("Wi-Fi", v(192, 168, 1, 65))]), Some(v(192, 168, 1, 65)));
        assert_eq!(best_ip(&[("Local Area Connection* 2", v(192, 168, 137, 1))]), Some(v(192, 168, 137, 1)));
    }
}