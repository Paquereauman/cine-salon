//! Sous-titres en ligne (OpenSubtitles via Stremio). Le nom de version ne prouve rien : un sous-titre n'est garanti que si
//! l'empreinte du film est la bonne, ou si ses répliques tombent en même temps que celles d'une piste déjà calée sur ce fichier.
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
const MAX_RESULTS: usize = 12;
/// Pistes comparées, et seuil dans chaque quart du film (bonne version : 0,67 à 1 ; mauvaise : 0,1 à 0,6).
const MATCH: f64 = 0.65;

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

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Lang { French, English, Chinese }
impl Lang {
    pub const ALL: [Lang; 3] = [Lang::French, Lang::English, Lang::Chinese];
    pub fn name(self) -> &'static str { match self { Lang::French => "français", Lang::English => "anglais", Lang::Chinese => "chinois" } }
    fn has(self, code: &str) -> bool {
        match self {
            Lang::French => matches!(code, "fra" | "fre"),
            Lang::English => code == "eng",
            Lang::Chinese => matches!(code, "zho" | "chi" | "zht" | "zhe" | "zhc"),
        }
    }
}

fn list(imdb: &str, path: &Path) -> Result<Vec<Sub>, String> {
    check_imdb(imdb)?;
    let url = match hash(path) {
        Some((h, size)) => format!("{BASE}/subtitles/movie/{imdb}/videoHash={h}&videoSize={size}.json"),
        None => format!("{BASE}/subtitles/movie/{imdb}.json"),
    };
    let bytes = fetch(&url, MAX_BYTES)?;
    let d: Value = serde_json::from_slice(&bytes).map_err(|_| "Réponse de sous-titres illisible".to_string())?;
    let mut subs = vec![];
    for v in d["subtitles"].as_array().into_iter().flatten() {
        let (id, url) = (text(v, "id"), text(v, "url"));
        if id.is_empty() || url.is_empty() { continue }
        let m = text(v, "m");
        subs.push(Sub {
            id, url, lang: text(v, "lang").to_lowercase(), release: text(v, "movieReleaseName"), file: text(v, "subtitleFileName"),
            group: text(v, "releaseGroup"), exact: !m.is_empty() && m != "i",
        });
    }
    Ok(subs)
}

// ---------- synchronisation ----------
/// Part des répliques qui commencent, à `tol` près, en même temps qu'une réplique de référence.
fn share(cues: &[f64], refs: &[f64], shift: f64, tol: f64) -> f64 {
    let n = cues.iter().filter(|c| {
        let i = refs.partition_point(|r| *r < *c + shift - tol);
        refs.get(i).is_some_and(|r| *r <= *c + shift + tol)
    }).count();
    n as f64 / cues.len().max(1) as f64
}

/// Décalage constant à appliquer et qualité, si les deux pistes suivent le même montage du début à la fin.
fn sync(cues: &[f64], refs: &[f64]) -> Option<(f64, f64)> {
    if cues.len() < 60 || refs.len() < 100 { return None }
    let mut tries: Vec<(f64, f64)> = (-600..=600).map(|i| i as f64 / 10.0).map(|s| (share(cues, refs, s, 0.2), s)).collect();
    tries.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.abs().total_cmp(&b.1.abs())));
    let (coarse, chance) = (tries[0].1, tries[tries.len() / 2].0);
    // affine le décalage sur l'écart médian des répliques qui se répondent
    let mut gaps: Vec<f64> = cues.iter().filter_map(|c| {
        let i = refs.partition_point(|r| *r < c + coarse);
        [i.checked_sub(1), Some(i)].into_iter().flatten().filter_map(|i| refs.get(i)).map(|r| r - c)
            .filter(|g| (g - coarse).abs() <= 0.3).min_by(|a, b| (a - coarse).abs().total_cmp(&(b - coarse).abs()))
    }).collect();
    if gaps.is_empty() { return None }
    gaps.sort_by(f64::total_cmp);
    let shift = gaps[gaps.len() / 2];
    let worst = cues.chunks(cues.len().div_ceil(4)).map(|c| share(c, refs, shift, 0.3)).fold(1.0, f64::min);
    (worst >= MATCH && worst >= chance + 0.25).then_some((if shift.abs() < 0.15 { 0.0 } else { shift }, worst))
}

fn clock(t: f64) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as u64;
    format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}
fn span(line: &str) -> Option<(f64, f64)> {
    let (a, b) = line.split_once("-->")?;
    Some((timestamp(a.trim())?, timestamp(b.split_whitespace().next()?)?))
}
fn starts(text: &str) -> Vec<f64> {
    let mut v: Vec<f64> = text.lines().filter_map(span).map(|s| s.0).collect();
    v.sort_by(f64::total_cmp);
    v
}
fn shifted(text: &str, by: f64) -> String {
    if by == 0.0 { return text.into() }
    text.lines().map(|l| span(l).map_or_else(|| l.to_string(), |(a, b)| format!("{} --> {}", clock(a + by), clock(b + by))) + "\n").collect()
}

// ---------- recherche ----------
#[derive(Clone, Debug)]
pub struct Found {
    sub: Sub,
    text: String,
    /// Calage vérifié sur ce fichier précis.
    pub sure: bool,
    score: f64,
}

fn read(sub: &Sub) -> Option<String> {
    let bytes = fetch(&sub.url, MAX_BYTES).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    srt_end(&text)?;
    Some(text.trim_start_matches('\u{feff}').to_string())
}
/// Quatre téléchargements à la fois.
fn read_all(subs: Vec<Sub>) -> Vec<(Sub, String)> {
    let mut out = vec![];
    for four in subs.chunks(4) {
        std::thread::scope(|s| {
            let jobs: Vec<_> = four.iter().map(|x| s.spawn(move || read(x).map(|t| (x.clone(), t)))).collect();
            out.extend(jobs.into_iter().filter_map(|j| j.join().ok().flatten()));
        });
    }
    out
}

fn judge(sub: Sub, text: String, refs: &[Vec<f64>], duration: f64) -> Option<Found> {
    if !duration_ok(duration, srt_end(&text)?, sub.exact) { return None }
    let cues = starts(&text);
    let best = refs.iter().filter_map(|r| sync(&cues, r)).max_by(|a, b| a.1.total_cmp(&b.1));
    Some(match best {
        Some((shift, score)) => Found { text: shifted(&text, shift), sure: true, score: score + sub.exact as u8 as f64, sub },
        None => Found { text, sure: sub.exact && refs.is_empty(), score: 0.5, sub },
    })
}

/// Sous-titres de cette langue, les garantis d'abord ; ceux déjà gardés pour ce fichier sont écartés.
pub fn search(imdb: &str, file: &Path, lang: Lang, duration: f64) -> Result<Vec<Found>, String> {
    let all = list(imdb, file)?;
    let have: HashSet<String> = cached(imdb, file).into_iter().map(|k| k.id).collect();
    let mut seen = HashSet::new();
    let mine: Vec<Sub> = all.iter().filter(|s| lang.has(&s.lang) && !have.contains(&clean(&s.id)) && seen.insert(s.url.clone())).cloned().collect();
    if mine.is_empty() { return Ok(vec![]) }
    let mut refs = crate::mkv::subtitle_times(file).unwrap_or_default();
    refs.retain(|r| r.len() >= 100);
    refs.truncate(4);
    if refs.is_empty() {
        // sans piste intégrée : un sous-titre à la bonne empreinte, dans n'importe quelle langue, sert d'étalon
        let exact: Vec<Sub> = all.iter().filter(|s| s.exact).take(3).cloned().collect();
        refs = read_all(exact).iter().map(|(_, t)| starts(t)).collect();
    }
    let mut out: Vec<Found> = vec![];
    for four in rank(file, mine).chunks(4) {
        out.extend(read_all(four.to_vec()).into_iter().filter_map(|(s, t)| judge(s, t, &refs, duration)));
        if out.iter().filter(|f| f.sure).count() >= 3 { break } // assez de choix : inutile de faire attendre
    }
    out.sort_by(|a, b| b.sure.cmp(&a.sure).then(b.score.total_cmp(&a.score)));
    Ok(out)
}

// ---------- fichiers gardés ----------
fn clean(id: &str) -> String { id.chars().filter(|c| c.is_ascii_alphanumeric()).collect() }
fn mark(file: &Path) -> String { hash(file).map_or("0".into(), |h| h.0[..8].to_string()) }

#[derive(Clone, Debug, PartialEq)]
pub struct Kept { pub path: PathBuf, id: String }

/// Déjà téléchargés pour ce fichier, du plus ancien au plus récent. `imdb-id.srt` : ancien nom, toujours en français.
pub fn cached(imdb: &str, file: &Path) -> Vec<Kept> { cached_in(&DATA.join("sous-titres"), imdb, &mark(file)) }
fn cached_in(dir: &Path, imdb: &str, mark: &str) -> Vec<Kept> {
    if !valid_imdb(imdb) { return vec![] }
    let mut v: Vec<(SystemTime, Kept)> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| {
        let name = e.file_name().to_string_lossy().to_string();
        let rest = name.strip_prefix(&format!("{imdb}-"))?.strip_suffix(".srt")?;
        let id = match rest.split_once('-') {
            Some((m, end)) => { if m != mark { return None } end.split('.').next()?.to_string() }
            None => format!("ancien{rest}"),
        };
        Some((e.metadata().and_then(|m| m.modified()).unwrap_or(UNIX_EPOCH), Kept { path: e.path(), id }))
    }).collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v.into_iter().map(|k| k.1).collect()
}
/// Redevient le plus récent : c'est lui qui sera repris la prochaine fois.
pub fn touch(path: &Path) { if let Ok(f) = File::options().write(true).open(path) { let _ = f.set_modified(SystemTime::now()); } }

pub fn is_downloaded(path: &str) -> bool { Path::new(path).starts_with(DATA.join("sous-titres")) }
/// (nom, code de langue, garanti ou non) d'après le nom du fichier gardé.
pub fn describe(path: &str) -> (&'static str, &'static str, bool) {
    let name = path.rsplit(['/', '\\']).next().unwrap_or("");
    let mut p = name.trim_end_matches(".srt").rsplit('.');
    let (name, code) = match p.next().unwrap_or("") {
        "eng" => ("Anglais", "en"), "zht" => ("Chinois traditionnel", "zh"), "zhe" => ("Chinois bilingue", "zh"),
        "zhc" => ("Chinois cantonais", "zh"), "zho" | "chi" => ("Chinois simplifié", "zh"), _ => ("Français", "fr"),
    };
    (name, code, p.next() != Some("nc"))
}

pub fn save(f: &Found, imdb: &str, file: &Path) -> Result<PathBuf, String> {
    let fail = |_| "Impossible d'enregistrer les sous-titres".to_string();
    let dir = DATA.join("sous-titres");
    let path = dir.join(format!("{imdb}-{}-{}.{}.{}.srt", mark(file), clean(&f.sub.id), if f.sure { "ok" } else { "nc" }, clean(&f.sub.lang)));
    std::fs::create_dir_all(&dir).map_err(fail)?;
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, &f.text).map_err(fail)?;
    std::fs::rename(&tmp, &path).map_err(fail)?;
    Ok(path)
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

fn duration_ok(duration: f64, last: f64, exact: bool) -> bool {
    exact || !(duration > 0.0) || !(last > duration + 60.0 || last < duration * 0.7)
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
        let many: Vec<Sub> = (0..20).map(|i| sub(&i.to_string(), "The Godfather 1080p BluRay", "x.srt", "GRP", false)).collect();
        assert_eq!(rank(file, many).len(), MAX_RESULTS);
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
        assert!(read(&bad).is_none());
        assert!(list("t", Path::new("film.mkv")).is_err());
    }

    /// Instants irréguliers mais toujours les mêmes, comme ceux d'un vrai film.
    fn film(n: usize, seed: u64) -> Vec<f64> {
        let (mut x, mut t) = (seed, 40.0);
        (0..n).map(|_| { x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); t += 1.5 + (x >> 40) as f64 / 16_777_216.0 * 7.0; t }).collect()
    }

    #[test]
    fn synchronisation() {
        let refs = film(1200, 1);
        // autre traduction : une réplique sur cinq coupée ailleurs, le tout 12,4 s trop tôt
        let mut other: Vec<f64> = refs.iter().enumerate().map(|(i, t)| t - 12.4 + if i % 5 == 0 { 0.9 } else { 0.05 }).collect();
        let (shift, score) = sync(&other, &refs).unwrap();
        assert!((shift - 12.35).abs() < 0.06 && score > 0.7, "{shift} {score}");
        assert_eq!(sync(&refs, &refs), Some((0.0, 1.0)));
        // version longue : scène ajoutée au milieu
        for t in &mut other[600..] { *t += 45.0 }
        assert_eq!(sync(&other, &refs), None);
        // autre vitesse (25 images par seconde) et autre film
        assert_eq!(sync(&refs.iter().map(|t| t * 0.959).collect::<Vec<_>>(), &refs), None);
        assert_eq!(sync(&film(1200, 9), &refs), None);
        assert_eq!(sync(&refs[..20], &refs), None);
        assert_eq!(shifted("1\n00:00:01,000 --> 00:00:02,500\nA --> B\n", 3661.25), "1\n01:01:02,250 --> 01:01:03,750\nA --> B\n");
    }

    #[test]
    fn fichiers_gardes() {
        let dir = tmp("dossier");
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["tt1-55.srt", "tt1-aaaaaaaa-77.ok.zht.srt", "tt1-bbbbbbbb-78.ok.eng.srt", "tt12-3.srt", "tt1-aaaaaaaa-79.nc.part"] { std::fs::write(dir.join(n), "x").unwrap() }
        let mut ids: Vec<String> = cached_in(&dir, "tt1", "aaaaaaaa").into_iter().map(|k| k.id).collect();
        ids.sort();
        assert_eq!(ids, ["77", "ancien55"]);
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(describe("C:\\x\\tt1-aaaaaaaa-77.ok.zht.srt"), ("Chinois traditionnel", "zh", true));
        assert_eq!(describe("/x/tt1-aaaaaaaa-77.nc.eng.srt"), ("Anglais", "en", false));
        assert_eq!(describe("/x/tt1-55.srt"), ("Français", "fr", true));
    }

    /// Vrai film, vrai serveur : `CINE_FILM=film.mkv CINE_IMDB=tt… cargo test -- --ignored vrai_film`
    #[test]
    #[ignore]
    fn vrai_film() {
        let (file, imdb) = (PathBuf::from(std::env::var("CINE_FILM").unwrap()), std::env::var("CINE_IMDB").unwrap());
        println!("pistes intégrées : {:?}", crate::mkv::subtitle_times(&file).map(|v| v.iter().map(Vec::len).collect::<Vec<_>>()));
        for l in Lang::ALL {
            let t = std::time::Instant::now();
            let v = search(&imdb, &file, l, 0.0).unwrap();
            println!("{} : {} garantis sur {} en {:.1} s", l.name(), v.iter().filter(|f| f.sure).count(), v.len(), t.elapsed().as_secs_f64());
            for f in v { println!("   {} {:.2} {} {}", f.sure, f.score, f.sub.lang, f.sub.release) }
        }
    }

    #[test]
    #[ignore]
    fn reseau_opensubtitles() {
        let v = search("tt0111161", Path::new("The.Shawshank.Redemption.1994.1080p.BluRay.x264.mkv"), Lang::French, 0.0).unwrap();
        assert!(!v.is_empty() && v.iter().all(|f| Lang::French.has(&f.sub.lang)));
        assert!(v.iter().all(|f| !f.sure), "sans fichier réel, rien ne peut être garanti");
    }
}
