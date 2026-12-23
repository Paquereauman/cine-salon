//! Sous-titres trouvés en ligne : OpenSubtitles via Stremio, empreinte, classement et téléchargement.
use crate::names::fold;
use crate::store::DATA;
use serde_json::Value;
use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const BASE: &str = "https://opensubtitles-v3.strem.io";
const MAX_BYTES: u64 = 3_000_000;
const MAX_RESULTS: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct Sub {
    pub id: String,
    pub url: String,
    pub lang: String,
    pub release: String,
    pub file: String,
    pub group: String,
    /// Vrai quand le serveur indique une correspondance par empreinte (`m` différent de "i").
    pub exact: bool,
}

pub fn valid_imdb(imdb: &str) -> bool {
    imdb.strip_prefix("tt").is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
}

fn check_imdb(imdb: &str) -> Result<(), String> {
    if valid_imdb(imdb) { Ok(()) } else { Err("identifiant IMDb invalide".into()) }
}

/// Empreinte OpenSubtitles : taille + somme des u64 little-endian des premiers et derniers 64 Ko.
pub fn hash(path: impl AsRef<Path>) -> Option<(String, u64)> {
    let mut f = File::open(path).ok()?;
    let size = f.metadata().ok()?.len();
    if size < 131_072 { return None }
    let mut sum = size;
    let mut buf = [0u8; 65_536];
    let add = |bytes: &[u8], sum: &mut u64| {
        for c in bytes.chunks_exact(8) {
            *sum = sum.wrapping_add(u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]));
        }
    };
    f.read_exact(&mut buf).ok()?;
    add(&buf, &mut sum);
    f.seek(SeekFrom::Start(size - 65_536)).ok()?;
    f.read_exact(&mut buf).ok()?;
    add(&buf, &mut sum);
    Some((format!("{sum:016x}"), size))
}

fn check_url(url: &str) -> Result<(), String> {
    let rest = url.strip_prefix("https://").ok_or("Adresse de sous-titres non sécurisée")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') || authority.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("Adresse de sous-titres invalide".into());
    }
    let host = authority.split(':').next().unwrap_or("").to_ascii_lowercase();
    if host.len() <= ".strem.io".len() || !host.ends_with(".strem.io")
        || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') {
        return Err("Hôte de sous-titres refusé".into());
    }
    Ok(())
}

fn resolve(base: &str, location: &str) -> Result<String, String> {
    let loc = location.trim();
    if loc.is_empty() { return Err("Redirection de sous-titres invalide".into()) }
    if loc.starts_with("https://") || loc.starts_with("http://") { return Ok(loc.to_string()) }
    let rest = base.strip_prefix("https://").ok_or("Adresse de sous-titres invalide")?;
    let (auth, path) = match rest.find('/') { Some(i) => (&rest[..i], &rest[i..]), None => (rest, "/") };
    if let Some(host) = loc.strip_prefix("//") { return Ok(format!("https://{host}")) }
    if loc.starts_with('/') { return Ok(format!("https://{auth}{loc}")) }
    let path = path.split(['?', '#']).next().unwrap_or("/");
    let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
    Ok(format!("https://{auth}{dir}/{loc}"))
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .http_status_as_error(false)
        .max_redirects(0)
        .user_agent("CineSalon/1.0 (personal media library)")
        .build().new_agent()
}

/// Requête GET limitée en taille ; chaque saut de redirection est revérifié.
fn fetch(url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let agent = agent();
    let mut url = url.to_string();
    for hop in 0..=5 {
        check_url(&url)?;
        let mut r = agent.get(&url).call().map_err(|_| "Le serveur de sous-titres ne répond pas".to_string())?;
        let status = r.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if hop == 5 { return Err("Trop de redirections pour les sous-titres".into()) }
            let loc = r.headers().get("location").and_then(|v| v.to_str().ok())
                .ok_or("Redirection de sous-titres invalide")?.to_string();
            url = resolve(&url, &loc)?;
            continue;
        }
        if status != 200 { return Err(format!("Le serveur de sous-titres répond {status}")); }
        if let Some(n) = r.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|s| s.parse::<u64>().ok()) {
            if n > limit { return Err("Sous-titres trop volumineux".into()) }
        }
        return r.body_mut().with_config().limit(limit).read_to_vec().map_err(|_| "Téléchargement des sous-titres impossible".into());
    }
    Err("Trop de redirections pour les sous-titres".into())
}

fn text(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn words(s: &str) -> HashSet<String> {
    fold(s).split_whitespace().map(String::from).collect()
}

fn source_of(tokens: &HashSet<String>) -> Option<u8> {
    if ["bluray", "bdrip", "brrip", "blu"].iter().any(|t| tokens.contains(*t)) { Some(0) }
    else if ["web", "webdl", "webrip", "webdlrip"].iter().any(|t| tokens.contains(*t)) { Some(1) }
    else if ["dvd", "dvdrip", "dvdscr", "hdrip", "hdtv"].iter().any(|t| tokens.contains(*t)) { Some(2) }
    else { None }
}

fn resolution_of(tokens: &HashSet<String>) -> Option<u8> {
    if ["2160p", "4k", "uhd"].iter().any(|t| tokens.contains(*t)) { Some(3) }
    else if ["1080p", "1080i"].iter().any(|t| tokens.contains(*t)) { Some(2) }
    else if tokens.contains("720p") { Some(1) }
    else if tokens.contains("480p") { Some(0) }
    else { None }
}

fn is_source(t: &str) -> bool {
    ["bluray", "bdrip", "brrip", "blu", "web", "webdl", "webrip", "dvd", "dvdrip", "dvdscr", "hdrip", "hdtv", "remux"].contains(&t)
}

fn is_resolution(t: &str) -> bool {
    ["2160p", "4k", "uhd", "1080p", "1080i", "720p", "480p"].contains(&t)
}

/// Empreinte d'abord, puis mots communs (groupe, source, résolution et nom de sortie).
fn rank(file: &Path, mut subs: Vec<Sub>) -> Vec<Sub> {
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let fw = words(name);
    let (fs, fr) = (source_of(&fw), resolution_of(&fw));
    let score = |s: &Sub| {
        let cw = words(&format!("{} {} {}", s.release, s.file, s.group));
        let mut n = 0i32;
        for w in &fw {
            if cw.contains(w) {
                n += if is_resolution(w) { 6 } else if is_source(w) { 5 } else { 1 };
            }
        }
        let g = fold(&s.group);
        if !g.is_empty() && g.split_whitespace().all(|t| fw.contains(t)) { n += 4 }
        if let (Some(a), Some(b)) = (fs, source_of(&cw)) { if a != b { n -= 3 } }
        if let (Some(a), Some(b)) = (fr, resolution_of(&cw)) { if a != b { n -= 3 } }
        n
    };
    subs.sort_by(|a, b| b.exact.cmp(&a.exact).then_with(|| score(b).cmp(&score(a))));
    subs.truncate(MAX_RESULTS);
    subs
}

pub fn candidates(imdb: &str, file: impl AsRef<Path>) -> Result<Vec<Sub>, String> {
    check_imdb(imdb)?;
    let path = file.as_ref();
    let url = match hash(path) {
        Some((h, size)) => format!("{BASE}/subtitles/movie/{imdb}/videoHash={h}&videoSize={size}.json"),
        None => format!("{BASE}/subtitles/movie/{imdb}.json"),
    };
    let bytes = fetch(&url, MAX_BYTES)?;
    let d: Value = serde_json::from_slice(&bytes).map_err(|_| "Réponse de sous-titres illisible".to_string())?;
    let mut subs = vec![];
    for v in d["subtitles"].as_array().into_iter().flatten() {
        let lang = text(v, "lang").to_lowercase();
        if !matches!(lang.as_str(), "fra" | "fre") { continue }
        let (id, url) = (text(v, "id"), text(v, "url"));
        if id.is_empty() || url.is_empty() { continue }
        let m = text(v, "m");
        subs.push(Sub {
            id, url, lang, release: text(v, "movieReleaseName"), file: text(v, "subtitleFileName"),
            group: text(v, "releaseGroup"), exact: !m.is_empty() && m != "i",
        });
    }
    Ok(rank(path, subs))
}

/// Fichier déjà téléchargé pour ce film, le plus récent.
pub fn cached(imdb: &str) -> Option<PathBuf> {
    if !valid_imdb(imdb) { return None }
    let prefix = format!("{imdb}-");
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for e in std::fs::read_dir(DATA.join("sous-titres")).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.starts_with(&prefix) || !name.ends_with(".srt") || !e.path().is_file() { continue }
        let at = e.metadata().ok().and_then(|m| m.modified().ok()).unwrap_or(UNIX_EPOCH);
        if best.as_ref().map_or(true, |(t, _)| &at > t) { best = Some((at, e.path())) }
    }
    best.map(|(_, p)| p)
}

fn timestamp(s: &str) -> Option<f64> {
    let mut p = s.split([':', ',', '.']);
    let h: u32 = p.next()?.parse().ok()?;
    let m: u32 = p.next()?.parse().ok()?;
    let sec: u32 = p.next()?.parse().ok()?;
    let ms: u32 = p.next()?.parse().ok()?;
    if p.next().is_some() || m >= 60 || sec >= 60 || ms > 999 { return None }
    Some(h as f64 * 3600.0 + m as f64 * 60.0 + sec as f64 + ms as f64 / 1000.0)
}

/// Fin de la dernière réplique, en secondes. Tolère les répliques vides et les numéros absents,
/// fréquents dans les vrais fichiers ; refuse ce qui n'est pas du SRT.
fn srt_end(text: &str) -> Option<f64> {
    text.lines().filter_map(|l| {
        let (a, b) = l.split_once("-->")?;
        let (start, end) = (timestamp(a.trim())?, timestamp(b.split_whitespace().next()?)?);
        (end >= start).then_some(end)
    }).reduce(f64::max)
}

/// Où le sous-titre est gardé.
pub fn path_of(sub: &Sub, imdb: &str) -> PathBuf {
    let id: String = sub.id.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    DATA.join("sous-titres").join(format!("{imdb}-{id}.srt"))
}

fn duration_ok(duration: f64, last: f64, exact: bool) -> bool {
    exact || !(duration > 0.0) || !(last > duration + 60.0 || last < duration * 0.7)
}

pub fn download(sub: &Sub, imdb: &str, duration: f64) -> Result<PathBuf, String> {
    check_imdb(imdb)?;
    let id: String = sub.id.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if id.is_empty() { return Err("Identifiant de sous-titre invalide".into()) }
    check_url(&sub.url)?;
    let dir = DATA.join("sous-titres");
    let path = path_of(sub, imdb);
    if path.is_file() {
        // redevient le plus récent : c'est lui qui sera repris la prochaine fois
        if let Ok(f) = File::options().write(true).open(&path) { let _ = f.set_modified(SystemTime::now()); }
        return Ok(path)
    }
    let bytes = fetch(&sub.url, MAX_BYTES)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| "Sous-titres illisibles".to_string())?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let last = srt_end(text).ok_or("Ce fichier n'est pas un sous-titre SRT valide")?;
    if !duration_ok(duration, last, sub.exact) { return Err("La durée des sous-titres ne correspond pas au film".into()) }
    std::fs::create_dir_all(&dir).map_err(|_| "Impossible d'enregistrer les sous-titres".to_string())?;
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, &bytes).map_err(|_| "Impossible d'enregistrer les sous-titres".to_string())?;
    std::fs::rename(&tmp, &path).map_err(|_| "Impossible d'enregistrer les sous-titres".to_string())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("cine-subs-{}-{}-{name}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()))
    }

    fn sub(id: &str, release: &str, file: &str, group: &str, exact: bool) -> Sub {
        Sub { id: id.into(), url: "https://subs5.strem.io/en/download/x.srt".into(), lang: "fra".into(),
            release: release.into(), file: file.into(), group: group.into(), exact }
    }

    #[test]
    fn empreinte() {
        let (big, small) = (tmp("big.mkv"), tmp("small.mkv"));
        let mut data = vec![0u8; 131_072];
        data[..8].copy_from_slice(&1u64.to_le_bytes());
        std::fs::write(&big, &data).unwrap();
        std::fs::write(&small, vec![0u8; 1024]).unwrap();
        assert_eq!(hash(&big), Some((format!("{:016x}", 131_072u64 + 1), 131_072)));
        assert_eq!(hash(&small), None);
        let _ = std::fs::remove_file(big);
        let _ = std::fs::remove_file(small);
    }

    #[test]
    fn classement() {
        let file = Path::new("The.Godfather.1972.1080p.BluRay.x264-GRP.mkv");
        let exact = sub("1", "The Godfather 1972 720p WEB-DL", "x.srt", "OTHER", true);
        let good = sub("2", "The Godfather 1972 1080p BluRay x264-GRP", "The.Godfather.1972.1080p.BluRay.x264-GRP.srt", "GRP", false);
        let bad = sub("3", "Completely Different 720p WEBRip", "other.srt", "NOPE", false);
        let r = rank(file, vec![bad, good, exact]);
        assert_eq!(r.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["1", "2", "3"]);
        let many: Vec<Sub> = (0..12).map(|i| sub(&i.to_string(), "The Godfather 1080p BluRay", "x.srt", "GRP", false)).collect();
        assert_eq!(rank(file, many).len(), 8);
    }

    #[test]
    fn duree_et_srt() {
        assert!(duration_ok(0.0, 10_000.0, false));
        assert!(duration_ok(6000.0, 4200.0, false));
        assert!(!duration_ok(6000.0, 4199.0, false));
        assert!(duration_ok(6000.0, 6060.0, false));
        assert!(!duration_ok(6000.0, 6061.0, false));
        assert!(duration_ok(6000.0, 10.0, true));
        assert_eq!(srt_end("1\n00:00:01,000 --> 00:00:02,500\nBonjour\n"), Some(2.5));
        assert!(srt_end("<html>pas un srt</html>").is_none());
    }

    #[test]
    fn hotes_refuses() {
        assert!(check_url("http://subs5.strem.io/en/download/x.srt").is_err());
        assert!(check_url("https://evil.example/x.srt").is_err());
        assert!(check_url("https://subs5.strem.io.evil.example/x.srt").is_err());
        assert!(check_url("https://subs5.strem.io/en/download/x.srt").is_ok());
        assert!(check_url(&resolve("https://opensubtitles-v3.strem.io/x", "https://evil.example/x").unwrap()).is_err());
        let bad = sub("29404", "x", "x.srt", "", false);
        let mut bad = bad;
        bad.url = "https://evil.example/x.srt".into();
        assert!(download(&bad, "tt0111161", 0.0).is_err());
        assert!(candidates("t", Path::new("film.mkv")).is_err());
    }

    #[test]
    #[ignore]
    fn reseau_opensubtitles() {
        let list = candidates("tt0111161", Path::new("The.Shawshank.Redemption.1994.1080p.BluRay.x264.mkv")).unwrap();
        assert!(!list.is_empty());
        assert!(list.iter().all(|s| matches!(s.lang.as_str(), "fra" | "fre")));
        let p = download(&list[0], "tt0111161", 0.0).unwrap();
        assert!(p.is_file());
    }
}
