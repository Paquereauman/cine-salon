//! Lecteur : pilote mpv et dessine ses menus. Manette, téléphone, clavier et souris
//! passent tous par les mêmes actions (« up », « ok », « subs », « volup »…).
use crate::mpv::{self, Mpv};
use crate::subs::{self, Found, Lang};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Mémorise que le lecteur système n'a pas su décoder une vidéo et que Flatpak doit passer en premier.
static PREFER_BOXED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Default)]
pub struct Request {
    pub id: String,
    pub title: String,
    pub file: String,
    pub start: f64,
    pub aid: Option<i64>,
    pub sid: Option<i64>,
    pub volume: i64,
    pub sub_scale: f64,
    pub sub_style: i64,
    pub french: bool,
    pub fullscreen: bool,
    pub subs_online: bool,
    pub match_refresh: bool,
}

/// Où en est le film ; envoyé toutes les 15 s puis à la fin.
#[derive(Clone, Default, Debug)]
pub struct Report {
    pub id: String,
    pub pos: f64,
    pub duration: f64,
    pub aid: Option<i64>,
    pub sid: Option<i64>,
    pub volume: i64,
    pub sub_scale: f64,
    pub sub_style: i64,
    pub done: bool,
    pub eof: bool,
    pub error: Option<String>,
}

#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Track { pub id: i64, pub name: String, pub on: bool }
#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Chapter { pub title: String, pub time: f64 }
#[derive(Serialize, Clone, PartialEq, Debug, Default)]
pub struct Snapshot {
    pub id: String,
    pub title: String,
    pub pos: i64,
    pub duration: i64,
    pub pause: bool,
    pub volume: i64,
    pub mute: bool,
    pub sub_scale: i64,
    pub sub_delay: f64,
    pub subs_on: bool,
    pub audio: Vec<Track>,
    pub subs: Vec<Track>,
    pub chapter: i64,
    pub chapters: Vec<Chapter>,
}

enum Msg {
    Play(Box<Request>),
    Act(String, f64, &'static str),
    Event(u64, Value),
    Subs(u64, Lang, Result<Vec<Found>, String>),
    Listening(u64, Lang),
}

#[derive(Clone)]
pub struct Player {
    tx: Sender<Msg>,
    pub snap: Arc<Mutex<Option<Snapshot>>>,
}

impl Player {
    pub fn new(report: impl Fn(Report) + Send + 'static, changed: impl Fn() + Send + 'static) -> Player {
        let (tx, rx) = channel();
        let snap = Arc::new(Mutex::new(None));
        let me = Player { tx: tx.clone(), snap: snap.clone() };
        std::thread::spawn(move || {
            let mut next: Option<Box<Request>> = None;
            let mut round = 0;
            loop {
                let req = match next.take() {
                    Some(r) => r,
                    None => loop {
                        match rx.recv() { Ok(Msg::Play(r)) => break r, Ok(_) => {} Err(_) => return }
                    },
                };
                *snap.lock().unwrap() = Some(Snapshot { id: req.id.clone(), title: req.title.clone(), volume: req.volume, ..Default::default() });
                changed();
                let mut req = req;
                let missing_decoders = matches!(crate::codecs::state(), crate::codecs::State::Known(h) if !h.decoders);
                let mut way = if mpv::flatpak() && (PREFER_BOXED.load(Ordering::Relaxed) || missing_decoders) {
                    Way::Boxed
                } else {
                    Way::Fast
                };
                let r = loop {
                    round += 1;
                    let mut r = session(&req, way, round, &tx, &rx, &snap, &report, &changed, &mut next);
                    // le Flatpak a réussi là où le lecteur système a échoué : il passe en premier pour les films suivants
                    if way == Way::Boxed && r.error.is_none() { PREFER_BOXED.store(true, Ordering::Relaxed) }
                    if r.error.is_none() || next.is_some() || !Path::new(&req.file).exists() { break r }
                    let Some(w) = way.next() else { r.error = Some(UNREADABLE.into()); break r };
                    way = w;
                    req.start = r.pos;
                };
                *snap.lock().unwrap() = None;
                changed();
                report(r);
            }
        });
        me
    }
    pub fn play(&self, r: Request) { let _ = self.tx.send(Msg::Play(Box::new(r))); }
    /// `n` : nombre de répétitions quand un bouton reste enfoncé, ou valeur (position, piste).
    pub fn act(&self, action: &str, n: f64, source: &'static str) { let _ = self.tx.send(Msg::Act(action.into(), n, source)); }
    pub fn active(&self) -> bool { self.snap.lock().unwrap().is_some() }
}

const WATCHED: [&str; 28] = ["pause", "time-pos", "duration", "volume", "mute", "sub-scale", "sub-delay", "sub-pos", "sub-visibility",
    "sid", "aid", "track-list", "chapter", "chapter-list", "speed", "audio-delay", "af", "panscan", "brightness", "osd-dimensions",
    "mouse-pos", "demuxer-cache-time", "paused-for-cache", "fullscreen", "video-params", "hwdec-current", "frame-drop-count", "container-fps"];

/// Façons de lire, de la plus rapide à la plus tolérante.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Way { Fast, Plain, Boxed }
impl Way {
    fn next(self) -> Option<Way> {
        // le Flatpak a ses codecs et décode avec la carte graphique : bien mieux que tout confier au processeur
        match self { Way::Fast if mpv::flatpak() => Some(Way::Boxed), Way::Fast | Way::Boxed => Some(Way::Plain), Way::Plain => None }
    }
    fn options(self) -> &'static [&'static str] {
        match self {
            // réglages légers d'abord : `arguments()` choisit le rendu HDR selon la puissance de la puce graphique
            Way::Fast if cfg!(target_os = "linux") => &["--profile=fast", "--vo=gpu-next,gpu", "--hwdec=vaapi,auto-safe", "--hwdec-codecs=all"],
            Way::Fast => &["--vo=gpu-next,gpu", "--hwdec=auto", "--hwdec-codecs=all"],
            // sans la carte graphique pour décoder, avec l'affichage le plus simple
            Way::Plain if cfg!(windows) => &["--vo=gpu", "--hwdec=no", "--profile=fast"],
            Way::Plain => &["--vo=gpu,x11", "--hwdec=no", "--profile=fast"],
            Way::Boxed => &["--profile=fast", "--vo=gpu-next,gpu,x11", "--hwdec=vaapi,auto-safe", "--hwdec-codecs=all"],
        }
    }
}
/// Belle image quand la puce graphique a de la marge (jusqu'à 1440p), et retour aux réglages légers si elle décroche.
pub const FINER: [(&str, &str, &str); 6] = [("dither", "fruit", "no"), ("scale", "spline36", "bilinear"), ("dscale", "mitchell", "bilinear"), ("correct-downscaling", "yes", "no"),
    ("sigmoid-upscaling", "yes", "no"), ("deband", "yes", "no")];
const UNREADABLE: &str = if cfg!(target_os = "linux") { "Ce film ne peut pas être lu : essaie Réglages, Codecs vidéo" } else { "Ce fichier ne peut pas être lu" };

fn is_light_gpu() -> bool {
    static LIGHT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *LIGHT.get_or_init(|| {
        if !cfg!(target_os = "linux") { return false }
        std::fs::read_dir("/sys/class/drm").into_iter().flatten().flatten().any(|e| {
            let dev = e.path().join("device");
            let v = std::fs::read_to_string(dev.join("vendor")).unwrap_or_default();
            let d = std::fs::read_to_string(dev.join("device")).unwrap_or_default();
            v.trim() == "0x1002" && matches!(d.trim(), "0x15d8" | "0x15dd" | "0x15e7" | "0x1636" | "0x1638" | "0x164c")
        })
    })
}

fn has_video_params(v: &Value) -> bool {
    v["w"].as_f64().is_some_and(|w| w > 0.0)
}

/// Adapte automatiquement la fréquence de l'écran (ex. 23,98 Hz sur KDE Wayland) au film, puis la restaure à l'arrêt.
pub struct ScreenMode {
    output: String,
    restore_id: String,
}

impl ScreenMode {
    pub fn apply(target_fps: f64) -> Option<Self> {
        if !cfg!(target_os = "linux") { return None }
        let out = std::process::Command::new("kscreen-doctor").arg("-o").output().ok()?;
        if !out.status.success() { return None }
        let text = String::from_utf8_lossy(&out.stdout);
        let (output, orig_id, new_id) = parse_kscreen_mode(&text, target_fps)?;
        let ok = std::process::Command::new("kscreen-doctor")
            .arg(format!("output.{output}.mode.{new_id}"))
            .status().ok()?.success();
        ok.then_some(ScreenMode { output, restore_id: orig_id })
    }
}

impl Drop for ScreenMode {
    fn drop(&mut self) {
        let _ = std::process::Command::new("kscreen-doctor")
            .arg(format!("output.{}.mode.{}", self.output, self.restore_id))
            .status();
    }
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for n in chars.by_ref() {
                if n.is_ascii_alphabetic() { break }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Trouve la sortie active, son mode courant et le mode à la même résolution dont la fréquence correspond au film.
fn parse_kscreen_mode(raw: &str, target_fps: f64) -> Option<(String, String, String)> {
    let clean = strip_ansi(raw);
    let mut cur_output = String::new();
    let mut enabled = false;
    let mut connected = false;
    let mut modes: Vec<(String, String, f64, bool)> = vec![];

    let pick = |output: &str, modes: &[(String, String, f64, bool)]| -> Option<(String, String, String)> {
        let (orig_id, res, cur_hz, _) = modes.iter().find(|m| m.3)?;
        let exact = modes.iter()
            .filter(|m| &m.1 == res && (m.2 - target_fps).abs() < 0.15)
            .min_by(|a, b| (a.2 - target_fps).abs().total_cmp(&(b.2 - target_fps).abs()));
        let double = modes.iter()
            .filter(|m| &m.1 == res && (m.2 - target_fps * 2.0).abs() < 0.15)
            .min_by(|a, b| (a.2 - target_fps * 2.0).abs().total_cmp(&(b.2 - target_fps * 2.0).abs()));
        let chosen = exact.or(double)?;
        if &chosen.0 == orig_id || (chosen.2 - cur_hz).abs() < 0.005 { return None }
        Some((output.to_string(), orig_id.clone(), chosen.0.clone()))
    };

    for line in clean.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Output:") {
            if enabled && connected {
                if let Some(found) = pick(&cur_output, &modes) { return Some(found) }
            }
            cur_output = rest.split_whitespace().nth(1).unwrap_or("").to_string();
            (enabled, connected) = (false, false);
            modes.clear();
        } else if t == "enabled" {
            enabled = true;
        } else if t == "connected" {
            connected = true;
        } else if let Some(rest) = t.strip_prefix("Modes:") {
            for tok in rest.split_whitespace() {
                let is_cur = tok.contains('*');
                let tok = tok.trim_end_matches(['*', '!']);
                let Some((id, mode)) = tok.split_once(':') else { continue };
                let Some((res, hz_s)) = mode.split_once('@') else { continue };
                let Ok(hz) = hz_s.parse::<f64>() else { continue };
                modes.push((id.to_string(), res.to_string(), hz, is_cur));
            }
        }
    }
    if enabled && connected {
        return pick(&cur_output, &modes);
    }
    None
}

/// `sid` retenu quand la piste choisie est un sous-titre téléchargé : son numéro change d'une fois à l'autre.
const ONLINE: i64 = 9999;

pub fn arguments(r: &Request, way: Way) -> Vec<String> {
    let mut a: Vec<String> = ["--no-config", "--force-window=immediate", "--idle=no", "--keep-open=no", "--osc=no", "--osd-level=0",
        "--osd-bar=no", "--input-default-bindings=no", "--input-vo-keyboard=yes", "--cache=yes",
        "--demuxer-max-bytes=300MiB", "--demuxer-max-back-bytes=150MiB", "--demuxer-readahead-secs=60", "--cache-pause-wait=1", "--hr-seek=no",
        "--sub-auto=fuzzy", if cfg!(windows) { "--sub-file-paths=Subs;Sous-titres" } else { "--sub-file-paths=Subs:subs:Sous-titres" },
        "--slang=fr,fre,fra,fr-FR", "--subs-with-matching-audio=forced", "--sub-font-size=44", "--cursor-autohide=1500",
        "--volume-max=150", "--load-scripts=no"].map(String::from).to_vec();
    a.extend(way.options().iter().map(|s| s.to_string()));
    // cache des shaders libplacebo/gpu-next + profil HDR adapté au GPU (ultra-léger sur Vega 8, qualité maximale ailleurs)
    if way != Way::Plain {
        if is_light_gpu() {
            // Mesuré sur Vega 8 (1917 4K HDR) : 0 drop/s, sans scintillement ni clipping HDR.
            a.extend(["--dither=no", "--tone-mapping=reinhard", "--target-colorspace-hint=auto"].map(String::from));
        } else {
            a.extend(["--dither=fruit", "--tone-mapping=bt.2446a"].map(String::from));
        }
        a.push(format!("--gpu-shader-cache-dir={}", crate::store::DATA.join("shaders").display()));
    }
    // pour comprendre une vidéo qui refuse de s'ouvrir, sans saturer le disque avec des lignes de debug à chaque image
    a.push("--msg-level=all=warn".into());
    a.push(format!("--log-file={}", crate::store::DATA.join(format!("lecteur-{way:?}.log").to_lowercase()).display()));
    a.push(if r.fullscreen { "--fs" } else { "--no-fs" }.into());
    if cfg!(test) || (cfg!(debug_assertions) && std::env::var_os("CINE_SCRIPT").is_some()) { a.extend(["--focus-on=never", "--geometry=+-4000+100", "--ao=null"].map(String::from)) }
    a.push(format!("--volume={}", r.volume));
    a.push(format!("--sub-scale={}", r.sub_scale));
    a.push(format!("--title={}", r.title.replace('$', "$$")));
    if r.french { a.push("--alang=fr,fre,fra,fr-FR,vff,vfi".into()) }
    if r.start > 0.0 { a.push(format!("--start={}", r.start as i64)) }
    for (name, v) in [("aid", r.aid), ("sid", r.sid)] {
        if let Some(v) = v.filter(|v| *v != ONLINE) { a.push(if v > 0 { format!("--{name}={v}") } else { format!("--{name}=no") }) }
    }
    a
}

#[allow(clippy::too_many_arguments)]
fn session(req: &Request, way: Way, round: u64, tx: &Sender<Msg>, rx: &Receiver<Msg>, snap: &Mutex<Option<Snapshot>>,
           report: &impl Fn(Report), changed: &impl Fn(), next: &mut Option<Box<Request>>) -> Report {
    let etx = tx.clone();
    let now = Instant::now();
    let mpv = match Mpv::start(way == Way::Boxed, &arguments(req, way), &req.file, &WATCHED, move |e| { let _ = etx.send(Msg::Event(round, e)); }) {
        Ok(m) => m,
        Err(e) => return Report { id: req.id.clone(), pos: req.start, volume: req.volume, sub_scale: req.sub_scale, sub_style: req.sub_style,
            done: true, error: Some(e), ..Default::default() },
    };
    let mut first: Option<Duration> = None;
    let mut s = Session {
        mpv, props: HashMap::new(), title: req.title.clone(), menu: vec![], show: Instant::now() + Duration::from_secs(5), vol: now, quit: now, toast: None,
        pad: true, style: req.sub_style, aspect: 0, zones: vec![], width: 1280.0, buf: String::new(), sent: String::new(), mouse: None, pos: req.start, sub_pos: 100.0,
        tx: tx.clone(), round, imdb: req.id.clone(), file: req.file.clone(), subs_online: req.subs_online,
        sid: req.sid, subs_searching: None, subs_found: HashMap::new(), show_fps: false, drawings: 0, jump: 0.0, jumped: now, held: None,
    };
    for (key, action) in KEYS {
        let repeat = if matches!(*action, "up" | "down" | "left" | "right" | "volup" | "voldown" | "subup" | "subdown") { "repeatable " } else { "" };
        s.mpv.send(json!(["keybind", key, format!("{repeat}script-message cine {action}")]));
    }
    s.apply_style(req.sub_style);
    let (mut eof, mut error, mut saved, mut drawn) = (false, None, now, now);
    let light = cfg!(target_os = "linux") && way != Way::Plain;
    let (mut finer, mut drops, mut opened) = (None, (now, 0.0), None::<Instant>);
    let mut slow_told = way != Way::Fast || !cfg!(target_os = "linux");
    let mut screen_mode: Option<ScreenMode> = None;
    let mut mode_checked = !req.match_refresh;
    let mut second = i64::MIN;
    if way != Way::Fast { s.say("Lecture difficile, j'essaie autrement…", 4.0) }
    loop {
        let wait = Duration::from_millis(if s.busy() { 200 } else { 1000 });
        let msg = rx.recv_timeout(if s.jump == 0.0 { wait } else { JUMP_PACE.saturating_sub(s.jumped.elapsed()) });
        let mut draw = true;
        match msg {
            Ok(Msg::Play(r)) => { *next = Some(r); s.mpv.call(json!(["quit"])); }
            #[cfg(test)]
            Ok(Msg::Act(a, _, name)) if a == "capture" => {
                s.mpv.call(json!(["screenshot-to-file", format!("{}/{name}.png", std::env::var("CINE_CAPTURES").unwrap()), "window"]));
            }
            #[cfg(test)]
            Ok(Msg::Act(a, n, _)) if a == "chercher" => s.online(Lang::ALL[n as usize]),
            Ok(Msg::Act(a, n, from)) => { s.pad = from != "clavier"; s.act(&a, n) }
            Ok(Msg::Subs(r, lang, res)) if r == round => {
                s.subs_searching = None;
                match res {
                    Ok(list) => { s.subs_found.insert(lang, list); s.next_found(lang, false) }
                    Err(e) => s.say(e, 4.0),
                }
            }
            Ok(Msg::Listening(r, lang)) if r == round => s.say(format!("J'écoute des extraits du film pour caler les sous-titres en {}…", lang.name()), 60.0),
            Ok(Msg::Event(r, e)) if r == round => match e["event"].as_str().unwrap_or("") {
                "property-change" => {
                    let name = e["name"].as_str().unwrap_or("");
                    draw = s.property(name, &e["data"]);
                }
                "client-message" if cfg!(test) => {} // la souris de la personne devant l'écran ne doit pas fausser un essai
                "client-message" if e["args"][0] == "cine" => { s.pad = false; s.act(e["args"][1].as_str().unwrap_or(""), 0.0) }
                "end-file" => match e["reason"].as_str() {
                    Some("eof") => eof = true,
                    Some("error") => error = Some("Ce fichier ne peut pas être lu".to_string()),
                    _ => {}
                },
                "file-loaded" => { opened = Some(Instant::now()); s.loaded() }
                "gone" => break,
                _ => draw = false,
            },
            Ok(_) => draw = false,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        s.flush_jump();
        if first.is_none() && s.has_picture() { first = Some(now.elapsed()) }
        if !mode_checked && s.has_picture() {
            let fps = s.num("container-fps", 0.0);
            if fps > 10.0 {
                mode_checked = true;
                screen_mode = ScreenMode::apply(fps);
            }
        }
        // Le son avance mais aucune image n'est sortie : décodeur absent ou pilote en panne.
        if error.is_none() && s.no_picture() && s.pos > req.start + 2.5 && opened.is_some_and(|t| t.elapsed() > Duration::from_secs(4)) {
            error = Some("Aucune image".to_string());
            s.mpv.call(json!(["quit"]));
        }
        if light && s.has_picture() {
            let count = s.num("frame-drop-count", 0.0);
            if finer.is_none() {
                finer = Some(s.props["video-params"]["w"].as_f64().unwrap_or(0.0) <= 2600.0);
                if finer == Some(true) { s.finer(true) }
                drops = (Instant::now(), count);
            } else if s.overlay() || first.is_some_and(|f| now.elapsed() < f + Duration::from_secs(6)) {
                // démarrage, changement de fréquence, saut ou menu : ces pertes-là ne disent rien de la carte graphique
                drops = (Instant::now(), count);
            } else if drops.0.elapsed() > Duration::from_secs(5) {
                // plus de deux images perdues par seconde
                if finer == Some(true) && count - drops.1 > 10.0 { finer = Some(false); s.finer(false) }
                drops = (Instant::now(), count);
            }
        }
        if !slow_told && s.pos > req.start + 3.0 && s.has_picture() {
            slow_told = true;
            let heavy = s.props["video-params"]["w"].as_f64().unwrap_or(0.0) > 2500.0;
            if heavy && s.props.get("hwdec-current").is_none_or(|h| h == "no") {
                s.say("La carte graphique n'aide pas : si l'image saccade, va dans Réglages, Codecs vidéo", 7.0);
            }
        }
        if draw || drawn.elapsed() > Duration::from_millis(250) {
            s.render();
            drawn = Instant::now();
        }
        if draw || s.pos as i64 != second {
            second = s.pos as i64;
            let view = s.snapshot(&req.id);
            let mut slot = snap.lock().unwrap();
            if slot.as_ref() != Some(&view) {
                *slot = Some(view);
                drop(slot);
                changed();
            }
        }
        if saved.elapsed() > Duration::from_secs(15) {
            saved = Instant::now();
            report(s.report(&req.id));
        }
    }
    if eof && s.no_picture() { (eof, error) = (false, Some("Aucune image".to_string())) }
    if error.as_deref() == Some("Aucune image") { s.pos = req.start } // l'essai suivant reprend au bon endroit
    let mut r = Report { done: true, eof, error, ..s.report(&req.id) };
    let total = now.elapsed();
    drop(screen_mode);                                         // l'écran retrouve sa fréquence sans attendre la fin de mpv
    // Affichage refusé ou pilote en panne : mpv s'arrête sans événement, seul son code de sortie le dit.
    let code = s.mpv.finish();
    if !r.eof && r.error.is_none() && code.is_some_and(|c| c != 0) { r.error = Some("Le lecteur s'est arrêté".into()) }
    log_line(&s.measures(way, first, total, finer, r.error.as_deref()));
    r
}

/// Ajoute la ligne à `lectures.log` et ne garde que les 200 dernières.
fn log_line(line: &str) {
    let path = crate::store::DATA.join("lectures.log");
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<&str> = old.lines().collect();
    lines.push(line);
    let _ = std::fs::write(&path, lines[lines.len().saturating_sub(200)..].join("\n") + "\n");
}

const KEYS: &[(&str, &str)] = &[("UP", "up"), ("DOWN", "down"), ("LEFT", "left"), ("RIGHT", "right"), ("ENTER", "ok"), ("KP_ENTER", "ok"),
    ("ESC", "back"), ("BS", "back"), ("SPACE", "playpause"), ("s", "subs"), ("a", "audio"), ("c", "chapters"), ("m", "menu"), ("v", "subtoggle"),
    ("i", "info"), ("PGUP", "prev"), ("PGDWN", "next"), ("+", "volup"), ("-", "voldown"), ("KP_ADD", "volup"), ("KP_SUBTRACT", "voldown"),
    ("0", "mute"), ("g", "subup"), ("G", "subdown"), ("q", "stop"), ("CLOSE_WIN", "stop"), ("PLAYPAUSE", "playpause"), ("VOLUME_UP", "volup"),
    ("VOLUME_DOWN", "voldown"), ("STOP", "stop"), ("WHEEL_UP", "volup"), ("WHEEL_DOWN", "voldown"), ("MBTN_RIGHT", "menu"), ("MBTN_BACK", "back"),
    ("MBTN_LEFT", "click"), ("f", "fullscreen"), ("d", "fps")];

// ---------- menus ----------
#[derive(Clone, Copy, PartialEq)]
enum Menu { Main, Subs, Audio, Chapters, Image }
#[derive(Clone, Copy)]
enum Knob { SubSize, SubDelay, SubPos, SubStyle, Volume, AudioDelay, Voice, Speed, Aspect, Fill, Light }
#[derive(Clone)]
enum Do { Go(Menu), Turn(Knob), Track(&'static str, i64), Chapter(usize), Fps, Restart, Quit, Online(Lang), Nothing }
struct Item { label: String, value: Option<String>, on: bool, sep: bool, act: Do }
#[derive(Clone, Copy)]
enum Zone { Bar, Act(&'static str), Row(usize) }

fn item(label: impl Into<String>, act: Do) -> Item { Item { label: label.into(), value: None, on: false, sep: false, act } }
fn knob(label: &str, value: String, k: Knob) -> Item { Item { value: Some(value), ..item(label, Do::Turn(k)) } }

const STYLES: [&str; 3] = ["Contour", "Fond noir", "Jaune"];
const ASPECTS: [(&str, &str); 4] = [("Automatique", "-1"), ("16:9", "16:9"), ("4:3", "4:3"), ("2,35:1", "2.35:1")];

// ---------- couleurs et dessin (format ASS) ----------
const ACCENT: u32 = 0xFF7A59;
const INK: u32 = 0x0D1417;
const PAPER: u32 = 0xEEF3EF;
const MUTED: u32 = 0xA9B8B6;
const GOLD: u32 = 0xF2C230;
const H: f64 = 720.0;
const FONT: &str = if cfg!(windows) { "Segoe UI" } else { "Noto Sans" };
/// (bouton de manette, touche du clavier, libellé, action, couleur du bouton)
const HINTS: [(&str, &str, &str, &str, u32); 6] = [("A", "Espace", "Pause", "playpause", 0x6CC04A), ("X", "S", "Sous-titres", "subs", 0x3E8EDE),
    ("Y", "A", "Audio", "audio", GOLD), ("LB RB", "Page haut / bas", "Chapitres", "chapters", 0), ("Start", "M", "Menu", "menu", 0),
    ("B", "Échap", "Quitter", "back", 0xE5484D)];

fn bgr(c: u32) -> String { format!("{:02X}{:02X}{:02X}", c & 255, c >> 8 & 255, c >> 16 & 255) }

pub fn clock(t: f64) -> String {
    let t = t.max(0.0) as i64;
    if t >= 3600 { format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60) } else { format!("{}:{:02}", t / 60, t % 60) }
}

/// Largeur approchée d'un texte, suffisante pour espacer les aides.
fn measure(s: &str, size: f64) -> f64 {
    s.chars().map(|c| match c { 'i' | 'l' | 'I' | '.' | ',' | '\'' | '|' | ':' | ' ' => 0.29, 'm' | 'w' | 'M' | 'W' => 0.85, _ => 0.55 }).sum::<f64>() * size
}

fn language(code: &str) -> Option<&'static str> {
    Some(match code.to_lowercase().split(['-', '_']).next().unwrap_or("") {
        "fr" | "fre" | "fra" => "Français", "en" | "eng" => "Anglais", "zh" | "chi" | "zho" => "Chinois", "ja" | "jpn" => "Japonais",
        "ko" | "kor" => "Coréen", "es" | "spa" => "Espagnol", "de" | "ger" | "deu" => "Allemand", "it" | "ita" => "Italien",
        "pt" | "por" => "Portugais", "ru" | "rus" => "Russe", "ar" | "ara" => "Arabe", "nl" | "dut" | "nld" => "Néerlandais",
        "pl" | "pol" => "Polonais", "sv" | "swe" => "Suédois", "da" | "dan" => "Danois", _ => return None,
    })
}

/// D'où vient un sous-titre : dans le film, dans un fichier posé à côté, ou téléchargé par Ciné Salon.
fn origin(t: &Value) -> &'static str {
    match t["external-filename"].as_str() {
        Some(p) if subs::is_downloaded(p) => if subs::describe(p).2 { "téléchargé" } else { "non garanti" },
        _ if t["external"] == true => "fichier",
        _ => "intégré",
    }
}
fn downloaded(t: &Value) -> bool { t["external-filename"].as_str().is_some_and(subs::is_downloaded) }
fn full_name(t: &Value) -> String { format!("{} · {}", track_name(t), origin(t)) }

fn track_name(t: &Value) -> String {
    if let Some(p) = t["external-filename"].as_str().filter(|p| subs::is_downloaded(p)) { return subs::describe(p).0.into() }
    let text = |k: &str| t[k].as_str().filter(|s| !s.is_empty()).map(String::from);
    let lang = text("lang").filter(|l| l != "und").map(|l| language(&l).map_or(l, String::from));
    // Pour un fichier à côté du film, le « titre » n'est qu'un bout de nom de fichier.
    let title = text("title").filter(|_| t["external"] != true || lang.is_none());
    let mut bits = vec![];
    match (&lang, &title) {
        (Some(l), Some(t)) if t.to_lowercase().contains(&l.to_lowercase()) => bits.push(t.clone()),
        (Some(l), t) => { bits.push(l.clone()); bits.extend(t.clone()) }
        (None, Some(t)) => bits.push(t.clone()),
        (None, None) => bits.push(format!("Piste {}", t["id"])),
    }
    if t["type"] == "audio" {
        match t["demux-channel-count"].as_i64() {
            Some(1) => bits.push("mono".into()), Some(2) => bits.push("stéréo".into()), Some(6) => bits.push("5.1".into()),
            Some(8) => bits.push("7.1".into()), Some(n) => bits.push(format!("{n} canaux")), None => {}
        }
    } else {
        if t["forced"] == true && !title.unwrap_or_default().to_lowercase().contains("forc") { bits.push("forcés".into()) }
        if is_image(t) { bits.push("image".into()) }
    }
    bits.join(" · ")
}
fn is_image(t: &Value) -> bool { t["codec"].as_str().is_some_and(|c| c.contains("pgs") || c.contains("dvd")) }

struct Session {
    mpv: Mpv,
    props: HashMap<String, Value>,
    title: String,
    menu: Vec<(Menu, usize)>,
    show: Instant,
    vol: Instant,
    quit: Instant,
    toast: Option<(String, Instant)>,
    pad: bool,
    style: i64,
    aspect: usize,
    zones: Vec<(f64, f64, f64, f64, Zone)>,
    width: f64,
    buf: String,
    sent: String,
    mouse: Option<(f64, f64)>,
    pos: f64,
    /// Hauteur des sous-titres voulue ; ils montent d'eux-mêmes au-dessus de la barre de lecture.
    sub_pos: f64,
    tx: Sender<Msg>,
    round: u64,
    imdb: String,
    file: String,
    subs_online: bool,
    sid: Option<i64>,
    subs_searching: Option<Lang>,
    /// Résultats pas encore essayés, garantis d'abord.
    subs_found: HashMap<Lang, Vec<Found>>,
    show_fps: bool,
    drawings: u32,
    /// Secondes demandées pas encore envoyées à mpv, et dernier envoi.
    jump: f64,
    jumped: Instant,
    /// Flèche du clavier maintenue : depuis quand, et dernière répétition.
    held: Option<(bool, Instant, Instant)>,
}

/// Bouton maintenu : au plus un saut toutes les 200 ms, le temps qu'une image 4K s'affiche entre deux.
const JUMP_PACE: Duration = Duration::from_millis(200);

impl Session {
    // ---------- valeurs ----------
    fn num(&self, p: &str, default: f64) -> f64 { self.props.get(p).and_then(Value::as_f64).unwrap_or(default) }
    fn yes(&self, p: &str) -> bool { self.props.get(p).and_then(Value::as_bool).unwrap_or(false) }
    fn set(&mut self, p: &str, v: impl Into<Value>) {
        let v = v.into();
        if self.mpv.call(json!(["set_property", p, v])).is_some() && !matches!(p, "sid" | "aid") { self.props.insert(p.into(), v); }
    }
    fn tracks(&self, kind: &str) -> Vec<Value> {
        self.props.get("track-list").and_then(Value::as_array).into_iter().flatten().filter(|t| t["type"] == kind).cloned().collect()
    }
    fn chapters(&self) -> Vec<Chapter> {
        self.props.get("chapter-list").and_then(Value::as_array).into_iter().flatten().enumerate().map(|(i, c)| Chapter {
            title: c["title"].as_str().filter(|t| !t.is_empty()).map_or_else(|| format!("Chapitre {}", i + 1), String::from),
            time: c["time"].as_f64().unwrap_or(0.0),
        }).collect()
    }
    fn current_sub(&self) -> Option<Value> { self.tracks("sub").into_iter().find(|t| t["selected"] == true) }
    fn subs_on(&self) -> bool { self.props.get("sub-visibility") != Some(&Value::Bool(false)) }

    /// Note une valeur reçue ; vrai si l'affichage doit être refait tout de suite.
    fn property(&mut self, name: &str, data: &Value) -> bool {
        if name == "mouse-pos" {
            if cfg!(test) { return false }
            let at = (data["x"].as_f64().unwrap_or(0.0), data["y"].as_f64().unwrap_or(0.0));
            let moved = self.mouse.is_some_and(|m| m != at) && data["hover"] == true;
            self.mouse = Some(at);
            if moved { self.pad = false; self.awake(2.0) }
            return moved;
        }
        // En se fermant, mpv vide ses valeurs et lâche ses pistes : on garde les derniers choix.
        let closing = name == "track-list" && !data.as_array().is_some_and(|l| l.iter().any(|t| t["selected"] == true));
        if closing || data.is_null() && name != "chapter" { return false }
        if name == "time-pos" { self.pos = data.as_f64().unwrap_or(self.pos); return false }
        self.props.insert(name.into(), data.clone());
        !matches!(name, "demuxer-cache-time" | "frame-drop-count")
    }

    fn finer(&mut self, on: bool) {
        for (name, fine, light) in FINER { self.mpv.call(json!(["set", name, if on { fine } else { light }])); }
    }

    /// Une ligne de mesures par lecture, sans le titre du film : de quoi régler le lecteur sur de vrais chiffres.
    fn measures(&self, way: Way, first: Option<Duration>, total: Duration, finer: Option<bool>, error: Option<&str>) -> String {
        let size = |k: &str| self.props.get("video-params").and_then(|v| v[k].as_i64()).unwrap_or(0);
        let codec = self.tracks("video").iter().find(|t| t["selected"] == true).and_then(|t| t["codec"].as_str().map(String::from)).unwrap_or_default();
        format!("{} | {way:?} | {codec} {}x{} {:.3} i/s | décodage {} | 1re image {} ms | {:.0} s ouvertes | {} images perdues | {} dessins | image fine {} | {}",
            chrono::Local::now().format("%Y-%m-%d %H:%M"), size("w"), size("h"), self.num("container-fps", 0.0),
            self.props.get("hwdec-current").and_then(Value::as_str).unwrap_or("?"), first.map_or("-".into(), |f| f.as_millis().to_string()),
            total.as_secs_f64(), self.num("frame-drop-count", 0.0), self.drawings,
            match finer { Some(true) => "oui", Some(false) => "non", None => "-" }, error.unwrap_or("ok"))
    }

    /// `video-params` peut valoir `null` quand le décodeur échoue ; seule une vraie largeur compte.
    fn has_picture(&self) -> bool {
        self.props.get("video-params").is_some_and(has_video_params)
    }

    fn no_picture(&self) -> bool {
        !self.has_picture() && self.tracks("video").iter().any(|t| t["albumart"] != true && t["image"] != true)
    }

    fn snapshot(&self, id: &str) -> Snapshot {
        let list = |kind: &str| self.tracks(kind).iter().map(|t| Track { id: t["id"].as_i64().unwrap_or(0), name: if kind == "sub" { full_name(t) } else { track_name(t) }, on: t["selected"] == true }).collect();
        Snapshot {
            id: id.into(), title: self.title.clone(), pos: self.pos as i64, duration: self.num("duration", 0.0) as i64, pause: self.yes("pause"),
            volume: self.num("volume", 0.0).round() as i64, mute: self.yes("mute"), sub_scale: (self.num("sub-scale", 1.0) * 100.0).round() as i64,
            sub_delay: (self.num("sub-delay", 0.0) * 10.0).round() / 10.0, subs_on: self.subs_on(), audio: list("audio"), subs: list("sub"),
            chapter: self.num("chapter", -1.0) as i64, chapters: self.chapters(),
        }
    }

    fn report(&self, id: &str) -> Report {
        // La liste des pistes dit laquelle joue vraiment ; « aid » peut valoir « auto ».
        let chosen = |kind: &str| self.tracks(kind).iter().find(|t| t["selected"] == true).and_then(|t| t["id"].as_i64());
        let sub = self.current_sub().filter(downloaded).map(|_| ONLINE).or_else(|| chosen("sub"));
        Report {
            id: id.into(), pos: self.pos, duration: self.num("duration", 0.0), aid: chosen("audio"),
            sid: if self.subs_on() { sub.or((!self.tracks("sub").is_empty()).then_some(0)) } else { Some(0) }, volume: self.num("volume", 80.0).round() as i64,
            sub_scale: self.num("sub-scale", 1.0), sub_style: self.style, ..Default::default()
        }
    }

    // ---------- petits réglages ----------
    fn awake(&mut self, s: f64) { self.show = self.show.max(Instant::now() + Duration::from_secs_f64(s)) }
    fn say(&mut self, s: impl Into<String>, d: f64) { self.toast = Some((s.into(), Instant::now() + Duration::from_secs_f64(d))) }
    fn visible(&self) -> bool { Instant::now() < self.show || self.yes("pause") }
    fn busy(&self) -> bool { self.overlay() || self.show_fps }
    fn overlay(&self) -> bool {
        let n = Instant::now();
        !self.menu.is_empty() || n < self.show || n < self.vol || self.toast.is_some() || !self.sent.is_empty()
    }
    fn volume(&mut self, d: f64) {
        if d > 0.0 && self.yes("mute") { self.set("mute", false) }
        self.set("volume", (self.num("volume", 100.0) + d).round().clamp(0.0, 150.0));
        self.vol = Instant::now() + Duration::from_millis(1600);
    }
    fn sub_size(&mut self, d: f64) {
        if self.current_sub().is_some_and(|t| is_image(&t)) { return self.say("Ces sous-titres sont des images : taille fixe", 2.0) }
        let v = ((self.num("sub-scale", 1.0) + d) * 10.0).round().clamp(4.0, 30.0) / 10.0;
        self.set("sub-scale", v);
        self.say(format!("Taille des sous-titres : {:.0} %", v * 100.0), 1.8);
    }
    fn apply_style(&mut self, n: i64) {
        self.style = n.rem_euclid(3);
        let boxed = self.style == 1;
        self.set("sub-color", if self.style == 2 { "#FFE45C" } else { "#FFFFFF" });
        self.set("sub-border-style", if boxed { "background-box" } else { "outline-and-shadow" });
        self.set("sub-back-color", if boxed { "#B0000000" } else { "#00000000" });
        self.set("sub-shadow-offset", if boxed { 6.0 } else { 0.0 });
    }
    fn pick(&mut self, prop: &str, id: i64) {
        if prop == "sid" && id > 0 {
            self.set("sub-visibility", true);
            // celui-ci sera repris la prochaine fois
            if let Some(t) = self.tracks("sub").iter().find(|t| t["id"] == id && downloaded(t)) { subs::touch(Path::new(t["external-filename"].as_str().unwrap_or(""))) }
        }
        self.set(prop, if id > 0 { json!(id) } else { json!("no") });
    }
    fn toggle_subs(&mut self) {
        let subs = self.tracks("sub");
        let on = match self.current_sub() {
            _ if subs.is_empty() => return self.say("Ce film n'a pas de sous-titres", 1.8),
            Some(_) if self.subs_on() => { self.set("sub-visibility", false); None }
            Some(t) => { self.set("sub-visibility", true); Some(t) }
            None => {
                let t = subs.iter().find(|t| t["lang"].as_str().and_then(language) == Some("Français") && t["forced"] != true).unwrap_or(&subs[0]).clone();
                self.pick("sid", t["id"].as_i64().unwrap_or(1));
                Some(t)
            }
        };
        self.say(on.map_or("Sous-titres masqués".into(), |t| format!("Sous-titres : {}", full_name(&t))), 1.8);
    }
    // ---------- sous-titres en ligne ----------
    fn has_french_sub(&self) -> bool {
        self.tracks("sub").iter().any(|t| t["lang"].as_str().and_then(language) == Some("Français"))
    }
    fn french_audio(&self) -> bool {
        self.tracks("audio").iter().find(|t| t["selected"] == true)
            .and_then(|t| t["lang"].as_str()).and_then(language) == Some("Français")
    }
    fn refresh_tracks(&mut self) {
        if let Some(v) = self.mpv.call(json!(["get_property", "track-list"])).filter(Value::is_array) { self.props.insert("track-list".into(), v); }
    }
    /// Ajoute un sous-titre téléchargé après toutes les autres pistes, dont les numéros ne bougent donc jamais.
    fn add_sub(&mut self, path: &Path, select: bool) -> bool {
        let p = path.to_string_lossy().to_string();
        let (name, code, _) = subs::describe(&p);
        self.mpv.call(json!(["sub-add", p, if select { "select" } else { "auto" }, name, code])).is_some()
    }
    /// Film ouvert : préfère les sous-titres texte légers (SRT/ASS) aux bitmaps PGS en 4K, puis remet ceux déjà téléchargés.
    fn loaded(&mut self) {
        self.refresh_tracks();
        // Les sous-titres PGS/DVD sont des images 4K dessinées par le CPU : si un SRT/ASS identique existe, il est bien plus fluide.
        if let Some(cur) = self.tracks("sub").into_iter().find(|t| t["selected"] == true) {
            if matches!(cur["codec"].as_str(), Some("hdmv_pgs_subtitle" | "dvd_subtitle")) {
                let lang = cur["lang"].as_str().unwrap_or("");
                let forced = cur["forced"] == true;
                if let Some(id) = self.tracks("sub").into_iter()
                    .find(|t| matches!(t["codec"].as_str(), Some("subrip" | "ass" | "ssa" | "webvtt"))
                        && t["lang"].as_str().unwrap_or("") == lang && (t["forced"] == true) == forced)
                    .and_then(|t| t["id"].as_i64())
                {
                    self.set("sid", id);
                    self.refresh_tracks();
                }
            }
        }
        let kept = subs::cached(&self.imdb, Path::new(&self.file));
        let wanted = self.sid == Some(ONLINE) || self.current_sub().is_none() && self.sid.map_or(!self.french_audio(), |s| s > 0);
        // un sous-titre non garanti reste proposé dans le menu, mais ne revient jamais tout seul
        let last = kept.iter().rposition(|k| subs::describe(&k.path.to_string_lossy()).2);
        for (i, k) in kept.iter().enumerate() { self.add_sub(&k.path, wanted && Some(i) == last); }
        self.refresh_tracks();
        if self.subs_online && last.is_none() && subs::valid_imdb(&self.imdb) && !self.french_audio() && !self.has_french_sub() {
            self.start_search(Lang::French);
        }
    }
    fn start_search(&mut self, lang: Lang) {
        if self.subs_searching.is_some() { return }
        self.subs_searching = Some(lang);
        self.say(format!("Je cherche des sous-titres en {} pour cette version du film…", lang.name()), 30.0);
        let (tx, round, imdb, file, duration) = (self.tx.clone(), self.round, self.imdb.clone(), self.file.clone(), self.num("duration", 0.0));
        let center = self.tracks("audio").iter().any(|t| t["demux-channel-count"].as_i64().is_some_and(|n| n >= 6));
        std::thread::spawn(move || {
            let list = subs::search(&imdb, Path::new(&file), lang, duration, center, || { let _ = tx.send(Msg::Listening(round, lang)); });
            let _ = tx.send(Msg::Subs(round, lang, list));
        });
    }
    /// Charge le résultat suivant. Un sous-titre non garanti ne part que sur demande (`any`).
    fn next_found(&mut self, lang: Lang, any: bool) {
        let name = lang.name();
        loop {
            let list = self.subs_found.entry(lang).or_default();
            let Some(first) = list.first() else { return self.say(format!("Pas d'autre sous-titre {name} pour ce film"), 4.0) };
            if !first.sure && !any { return self.say(format!("Aucun sous-titre {name} ne correspond parfaitement à cette version"), 5.0) }
            let f = list.remove(0);
            let Ok(path) = subs::save(&f, &self.imdb, Path::new(&self.file)) else { return self.say("Impossible d'enregistrer les sous-titres", 4.0) };
            if !self.add_sub(&path, true) { continue }
            self.set("sub-visibility", true);
            self.refresh_tracks();
            return self.say(if f.sure { format!("Sous-titres en {name} : synchronisés avec cette version") } else { format!("Sous-titres en {name} : version non garantie") }, 4.0);
        }
    }
    fn online(&mut self, lang: Lang) {
        if self.subs_searching.is_some() { return }
        if self.subs_found.contains_key(&lang) { self.next_found(lang, true) } else { self.start_search(lang) }
    }
    fn online_row(&self, lang: Lang) -> Item {
        let name = lang.name();
        let mut label = format!("Chercher en {name}");
        let value = match self.subs_found.get(&lang) {
            _ if self.subs_searching == Some(lang) => Some("recherche…".to_string()),
            None => None,
            Some(l) => match l.iter().filter(|f| f.sure).count() {
                0 if l.is_empty() => Some("rien d'autre".into()),
                0 => { label = format!("Essayer en {name}"); Some(format!("{} non garantis", l.len())) }
                n => { label = format!("Un autre en {name}"); Some(format!("{n} synchronisés")) }
            },
        };
        Item { value, ..item(label, Do::Online(lang)) }
    }
    fn seek(&mut self, d: f64, exact: bool) {
        self.mpv.call(json!(["seek", d, if exact { "relative+exact" } else { "relative+keyframes" }]));
        self.awake(2.5);
    }
    fn jump(&mut self, d: f64) {
        self.jump += d;
        self.awake(2.5);
    }
    fn flush_jump(&mut self) {
        if self.jump == 0.0 || self.jumped.elapsed() < JUMP_PACE { return }
        let d = std::mem::take(&mut self.jump);
        self.jumped = Instant::now();
        // un saut trop long ne doit pas terminer le film
        let left = self.num("duration", 0.0) - 5.0 - self.pos;
        let d = if self.num("duration", 0.0) > 0.0 { d.min(left.max(0.0)) } else { d };
        if d == 0.0 { return }
        self.seek(d, false);
        self.pos = (self.pos + d).max(0.0);                    // en attendant la vraie position
    }
    /// Le clavier ne compte pas ses répétitions : le temps d'appui donne l'équivalent. `None` : répétition trop rapprochée.
    fn hold(&mut self, right: bool) -> Option<f64> {
        let now = Instant::now();
        let since = match self.held {
            Some((side, _, last)) if side == right && now - last < Duration::from_millis(90) => return None,
            Some((side, since, last)) if side == right && now - last < Duration::from_millis(250) => since,
            _ => now,
        };
        self.held = Some((right, since, now));
        Some((now - since).as_secs_f64() * 8.0)
    }
    fn chapter(&mut self, d: i64) {
        if self.chapters().len() > 1 { self.mpv.call(json!(["add", "chapter", d])); }
        else {
            self.seek(d as f64 * 300.0, false);               // sans chapitres : saut de 5 minutes
            self.say(if d > 0 { "+ 5 minutes" } else { "- 5 minutes" }, 1.8);
        }
        self.awake(3.0);
    }

    // ---------- menus ----------
    fn items(&self, m: Menu) -> (&'static str, Vec<Item>) {
        let pct = |v: f64| format!("{:.0} %", v * 100.0);
        let sec = |v: f64, d: usize| format!("{:+.d$} s", if v.abs() < 0.001 { 0.0 } else { v }).replace('.', ",");
        match m {
            Menu::Main => ("Menu", vec![item("Sous-titres", Do::Go(Menu::Subs)), item("Audio", Do::Go(Menu::Audio)), item("Chapitres", Do::Go(Menu::Chapters)),
                item("Image et vitesse", Do::Go(Menu::Image)),
                Item { value: Some(if self.show_fps { "Oui" } else { "Non" }.into()), ..item("Compteur FPS", Do::Fps) },
                item("Reprendre depuis le début", Do::Restart), item("Quitter le film", Do::Quit)]),
            Menu::Subs => {
                let (vis, cur) = (self.subs_on(), self.current_sub());
                let mut v = vec![Item { on: cur.is_none() || !vis, ..item("Aucun", Do::Track("sid", 0)) }];
                let mut last = "";
                for t in &self.tracks("sub") {
                    let from = origin(t);
                    v.push(Item { on: vis && t["selected"] == true, value: Some(from.into()), sep: !last.is_empty() && from != last,
                        ..item(track_name(t), Do::Track("sid", t["id"].as_i64().unwrap_or(0))) });
                    last = from;
                }
                if subs::valid_imdb(&self.imdb) {
                    v.extend(Lang::ALL.iter().enumerate().map(|(i, l)| Item { sep: i == 0, ..self.online_row(*l) }));
                }
                v.push(Item { sep: true, ..knob("Taille", pct(self.num("sub-scale", 1.0)), Knob::SubSize) });
                v.push(knob("Décalage", sec(self.num("sub-delay", 0.0), 1), Knob::SubDelay));
                v.push(knob("Hauteur", format!("{:.0}", 100.0 - self.sub_pos), Knob::SubPos));
                v.push(knob("Style", STYLES[self.style as usize].into(), Knob::SubStyle));
                ("Sous-titres", v)
            }
            Menu::Audio => {
                let mut v: Vec<Item> = self.tracks("audio").iter()
                    .map(|t| Item { on: t["selected"] == true, ..item(track_name(t), Do::Track("aid", t["id"].as_i64().unwrap_or(0))) }).collect();
                v.push(Item { sep: true, ..knob("Volume", format!("{:.0} %", self.num("volume", 100.0)), Knob::Volume) });
                v.push(knob("Décalage du son", sec(self.num("audio-delay", 0.0), 2), Knob::AudioDelay));
                v.push(knob("Voix plus claires", if self.voice() { "Oui" } else { "Non" }.into(), Knob::Voice));
                ("Audio", v)
            }
            Menu::Chapters => {
                let cur = self.num("chapter", -1.0) as i64;
                let mut v: Vec<Item> = self.chapters().into_iter().enumerate()
                    .map(|(i, c)| Item { value: Some(clock(c.time)), on: cur == i as i64, ..item(c.title, Do::Chapter(i)) }).collect();
                if v.is_empty() { v.push(item("Ce film n'a pas de chapitres", Do::Nothing)) }
                ("Chapitres", v)
            }
            Menu::Image => ("Image et vitesse", vec![
                knob("Vitesse", format!("{:.2}x", self.num("speed", 1.0)).replace('.', ","), Knob::Speed),
                knob("Format", ASPECTS[self.aspect].0.into(), Knob::Aspect),
                knob("Remplir l'écran", pct(self.num("panscan", 0.0)), Knob::Fill),
                knob("Luminosité", format!("{:+.0}", self.num("brightness", 0.0)), Knob::Light)]),
        }
    }
    fn voice(&self) -> bool { self.props.get("af").and_then(Value::as_array).is_some_and(|a| !a.is_empty()) }
    fn open(&mut self, m: Menu) {                              // s'ouvre sur l'élément déjà actif
        let i = self.items(m).1.iter().position(|i| i.on).unwrap_or(0);
        self.menu.push((m, i));
    }
    fn toggle_menu(&mut self, m: Menu) {
        let same = self.menu.last().is_some_and(|t| t.0 == m);
        self.menu.clear();
        if !same { self.open(m) }
    }
    fn turn(&mut self, k: Knob, d: f64) {
        let step = |v: f64, s: f64| ((v + d * s) / s).round() * s;
        match k {
            Knob::SubSize => { self.sub_size(d * 0.1); if !self.current_sub().is_some_and(|t| is_image(&t)) { self.toast = None } }
            Knob::SubDelay => self.set("sub-delay", step(self.num("sub-delay", 0.0), 0.1)),
            Knob::SubPos => self.sub_pos = (self.sub_pos - d * 2.0).clamp(50.0, 100.0),
            Knob::SubStyle => self.apply_style(self.style + d as i64),
            Knob::Volume => { self.volume(d * 5.0); self.vol = Instant::now() }
            Knob::AudioDelay => self.set("audio-delay", step(self.num("audio-delay", 0.0), 0.05)),
            Knob::Voice => { let f = if self.voice() { "" } else { "lavfi=[dynaudnorm=f=250:g=15:p=0.9]" }; self.mpv.call(json!(["set", "af", f])); }
            Knob::Speed => self.set("speed", step(self.num("speed", 1.0), 0.05).clamp(0.5, 2.0)),
            Knob::Aspect => { self.aspect = (self.aspect as i64 + d as i64).rem_euclid(4) as usize; self.mpv.call(json!(["set", "video-aspect-override", ASPECTS[self.aspect].1])); }
            Knob::Fill => self.set("panscan", (self.num("panscan", 0.0) + d * 0.25).clamp(0.0, 1.0)),
            Knob::Light => self.set("brightness", (self.num("brightness", 0.0) + d * 2.0).clamp(-100.0, 100.0) as i64),
        }
    }
    fn run(&mut self, d: Do) {
        match d {
            Do::Go(m) => self.open(m),
            Do::Turn(k) => self.turn(k, 1.0),
            Do::Track(p, id) => self.pick(p, id),
            Do::Chapter(i) => { self.set("chapter", i as i64); self.menu.clear(); self.awake(3.0) }
            Do::Fps => { self.act("fps", 0.0); self.menu.clear(); self.awake(2.0) }
            Do::Restart => { self.mpv.call(json!(["seek", 0, "absolute"])); self.menu.clear(); self.awake(3.0) }
            Do::Quit => { self.mpv.call(json!(["quit"])); }
            Do::Online(l) => self.online(l),
            Do::Nothing => {}
        }
    }

    fn act(&mut self, a: &str, n: f64) {
        match a {
            "volup" => return self.volume(5.0),
            "voldown" => return self.volume(-5.0),
            "setvol" => { self.set("volume", n.clamp(0.0, 150.0)); self.vol = Instant::now() + Duration::from_millis(1600) }
            "mute" => { self.set("mute", !self.yes("mute")); self.vol = Instant::now() + Duration::from_millis(1600) }
            "subup" => self.sub_size(0.1),
            "subdown" => self.sub_size(-0.1),
            "subtoggle" => self.toggle_subs(),
            "subs" => self.toggle_menu(Menu::Subs),
            "audio" => self.toggle_menu(Menu::Audio),
            "chapters" => self.toggle_menu(Menu::Chapters),
            "sid" | "aid" => self.pick(a, n as i64),
            "subdelay" => self.turn(Knob::SubDelay, n),
            "chapter" => self.run(Do::Chapter(n as usize)),
            "menu" => if self.menu.is_empty() { self.open(Menu::Main) } else { self.menu.clear() },
            "rw" => self.jump(-n.max(5.0)),
            "ff" => self.jump(n.max(5.0)),
            "prev" => self.chapter(-1),
            "next" => self.chapter(1),
            "playpause" => { self.set("pause", !self.yes("pause")); self.awake(3.5) }
            "seekto" => { self.mpv.call(json!(["seek", n, "absolute"])); self.awake(3.5) }
            "info" => if Instant::now() < self.show { self.show = Instant::now() } else { self.awake(8.0) },
            "fullscreen" => self.set("fullscreen", !self.yes("fullscreen")),
            "fps" => {
                self.show_fps = !self.show_fps;
                // Pas d'osd-status-msg permanent (sur Vega 8, mpv le redessine à chaque image et ajoute ~50 drops).
                // Notre badge léger est dessiné dans draw() au plus 1 fois/seconde via osd-overlay.
                self.set("osd-level", 0);
                self.set("osd-status-msg", "");
                self.say(if self.show_fps { "Compteur FPS affiché (touche D)" } else { "Compteur FPS masqué" }, 1.6);
            }
            "stop" => { self.mpv.call(json!(["quit"])); }
            "click" => self.click(),
            _ if !self.menu.is_empty() => self.menu_act(a),
            "left" | "right" => {                              // plus on maintient, plus on avance vite (keyframes pour la 4K)
                let n = if n > 0.0 { n } else { match self.hold(a == "right") { Some(n) => n, None => return } };
                let step = if n > 24.0 { 60.0 } else if n > 8.0 { 30.0 } else { 10.0 };
                self.jump(if a == "left" { -step } else { step })
            }
            "up" => self.volume(5.0),
            "down" => self.volume(-5.0),
            "ok" => self.act("playpause", 0.0),
            "back" => {
                if Instant::now() < self.quit { self.mpv.call(json!(["quit"])); return }
                self.quit = Instant::now() + Duration::from_millis(2500);
                self.say("Appuie encore une fois pour quitter le film", 2.5);
            }
            _ => {}
        }
    }
    fn menu_act(&mut self, a: &str) {
        let Some(&(m, i)) = self.menu.last() else { return };
        let items = self.items(m).1;
        let i = i.min(items.len() - 1);
        let act = items[i].act.clone();
        let mut focus = i;
        match (a, act) {
            ("up", _) => focus = (i + items.len() - 1) % items.len(),
            ("down", _) => focus = (i + 1) % items.len(),
            ("left", Do::Turn(k)) => self.turn(k, -1.0),
            ("right", Do::Turn(k)) => self.turn(k, 1.0),
            ("left" | "back", _) => { self.menu.pop(); return }
            ("right", Do::Go(m)) => return self.open(m),
            ("ok", d) => return self.run(d),
            _ => {}
        }
        if let Some(t) = self.menu.last_mut() { t.1 = focus }
    }
    fn click(&mut self) {
        self.pad = false;
        let (Some((mx, my)), Some(dim)) = (self.mouse, self.props.get("osd-dimensions")) else { return };
        let k = H / dim["h"].as_f64().unwrap_or(H).max(1.0);
        let (mx, my) = (mx * k, my * k);
        match self.zones.iter().rev().find(|z| mx >= z.0 && mx <= z.2 && my >= z.1 && my <= z.3).copied() {
            Some((x, _, x2, _, Zone::Bar)) => { self.mpv.call(json!(["seek", (mx - x) / (x2 - x) * self.num("duration", 0.0), "absolute"])); self.awake(3.0) }
            Some((.., Zone::Act(a))) => { self.act(a, 0.0); self.awake(3.0) }
            Some((.., Zone::Row(i))) => {
                let Some(t) = self.menu.last_mut() else { return };
                t.1 = i;
                let left = mx < self.width - 100.0;
                let Some(act) = self.items(self.menu[self.menu.len() - 1].0).1.get(i).map(|it| it.act.clone()) else { return };
                match act {
                    Do::Turn(k) => self.turn(k, if left { -1.0 } else { 1.0 }),
                    d => self.run(d),
                }
            }
            None if !self.menu.is_empty() => self.menu.clear(),
            None => self.act("playpause", 0.0),
        }
    }

    // ---------- affichage ----------
    #[allow(clippy::too_many_arguments)]
    fn rect(&mut self, x: f64, y: f64, w: f64, h: f64, color: u32, alpha: u8, r: f64, blur: u32) {
        if w <= 0.0 || h <= 0.0 { return }
        let (r, x2, y2) = (r.min(h / 2.0).min(w / 2.0), x + w, y + h);
        let c = r * 0.4477;                                    // coin arrondi en courbe de Bézier
        self.buf += &format!("{{\\an7\\pos(0,0)\\bord0\\shad0\\blur{blur}\\1c&H{}&\\1a&H{alpha:02X}&\\p1}}m {:.1} {y:.1} l {:.1} {y:.1} \
            b {:.1} {y:.1} {x2:.1} {:.1} {x2:.1} {:.1} l {x2:.1} {:.1} b {x2:.1} {:.1} {:.1} {y2:.1} {:.1} {y2:.1} l {:.1} {y2:.1} \
            b {:.1} {y2:.1} {x:.1} {:.1} {x:.1} {:.1} l {x:.1} {:.1} b {x:.1} {:.1} {:.1} {y:.1} {:.1} {y:.1}{{\\p0}}\n",
            bgr(color), x + r, x2 - r, x2 - c, y + c, y + r, y2 - r, y2 - c, x2 - c, x2 - r, x + r, x + c, y2 - c, y2 - r, y + r, y + c, x + c, x + r);
    }
    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, an: u8, x: f64, y: f64, size: f64, s: &str, color: u32, bold: bool, clip: f64) {
        let clip = if clip > 0.0 { format!("\\clip({:.0},0,{:.0},{H:.0})", x - 2.0, x + clip) } else { String::new() };
        let s = s.replace('\\', "\\\u{2060}").replace('{', "\\{").replace('\n', " ");
        self.buf += &format!("{{\\an{an}\\pos({x:.1},{y:.1})\\q2\\fn{FONT}\\fs{size}\\b{}\\bord0\\shad0\\1c&H{}&\\1a&H00&{clip}}}{s}\n", if bold { 700 } else { 400 }, bgr(color));
    }

    fn controls(&mut self) {
        let (dur, pos, wide) = (self.num("duration", 0.0), self.pos.floor(), self.width);
        let (x, w, y) = (56.0, wide - 112.0, 618.0);
        self.rect(-80.0, 560.0, wide + 160.0, 260.0, 0, 70, 0.0, 55);
        let title = self.title.clone();
        self.text(4, x, 566.0, 38.0, &title, PAPER, true, w - 260.0);
        let chapters = self.chapters();
        if dur > 0.0 {
            let end = chrono::Local::now() + chrono::Duration::seconds(((dur - pos) / self.num("speed", 1.0).max(0.1)) as i64);
            self.text(6, wide - x, 570.0, 22.0, &end.format("Fin à %H:%M").to_string(), MUTED, false, 0.0);
            self.rect(x, y - 3.0, w, 6.0, PAPER, 190, 3.0, 0);
            let part = |t: f64| w * (t / dur).clamp(0.0, 1.0);
            let cache = self.num("demuxer-cache-time", 0.0);
            let cache = if cache - pos > 20.0 { (cache / 10.0).floor() * 10.0 } else { cache.floor() };
            if cache > pos { self.rect(x, y - 3.0, part(cache), 6.0, PAPER, 150, 3.0, 0) }
            self.rect(x, y - 3.0, part(pos), 6.0, ACCENT, 0, 3.0, 0);
            for c in chapters.iter().filter(|c| c.time > 1.0) { self.rect(x + part(c.time) - 1.0, y - 3.0, 2.0, 6.0, INK, 0, 0.0, 0) }
            self.rect(x + part(pos) - 8.0, y - 8.0, 16.0, 16.0, PAPER, 0, 8.0, 0);
            self.text(4, x, 645.0, 22.0, &clock(pos), PAPER, true, 0.0);
            self.text(6, wide - x, 645.0, 22.0, &format!("-{}", clock(dur - pos)), PAPER, false, 0.0);
            if let Some(c) = chapters.get(self.num("chapter", -1.0) as usize).filter(|_| self.num("chapter", -1.0) >= 0.0) {
                self.text(5, wide / 2.0, 645.0, 20.0, &c.title, MUTED, false, 0.0);
            }
            self.zones.push((x, y - 16.0, x + w, y + 16.0, Zone::Bar));
        }
        let (mut hx, hy) = (x, 686.0);
        for (pad, key, label, act, color) in HINTS {
            let key = if self.pad { pad } else { key };
            let label = if act == "playpause" && self.yes("pause") { "Lecture" } else { label };
            let tint = if self.pad && color != 0 { color } else { 0x2C3B3F };
            let (kw, lw) = ((measure(key, 17.0) + 14.0).max(26.0), measure(label, 20.0));
            self.rect(hx, hy - 13.0, kw, 26.0, tint, 0, 13.0, 0);
            self.text(5, hx + kw / 2.0, hy, 17.0, key, if tint == 0x2C3B3F { PAPER } else { INK }, true, 0.0);
            self.text(4, hx + kw + 8.0, hy, 20.0, label, PAPER, false, 0.0);
            self.zones.push((hx, hy - 18.0, hx + kw + 12.0 + lw, hy + 18.0, Zone::Act(act)));
            hx += kw + lw + 34.0;
        }
    }

    fn panel(&mut self, m: Menu, cur: usize) {
        let (title, items) = self.items(m);
        let cur = cur.min(items.len() - 1);
        let (pw, rows, rh) = (440.0, 11, 48.0);
        let (x, wide) = (self.width - pw, self.width);
        self.rect(x, -10.0, pw + 20.0, H + 20.0, INK, 24, 0.0, 0);
        self.text(4, x + 36.0, 56.0, 32.0, title, PAPER, true, 0.0);
        let first = cur.saturating_sub(5).min(items.len().saturating_sub(rows));
        let mut y = 100.0;
        for (i, it) in items.iter().enumerate().skip(first).take(rows) {
            let on = i == cur;
            if it.sep { self.rect(x + 36.0, y + 7.0, pw - 72.0, 1.0, PAPER, 200, 0.0, 0); y += 14.0 }
            if on { self.rect(x + 20.0, y + 2.0, pw - 40.0, rh - 4.0, PAPER, 0, 10.0, 0) }
            let color = if on { INK } else { PAPER };
            let mid = y + rh / 2.0;
            if it.on { self.rect(x + 32.0, mid - 5.0, 10.0, 10.0, ACCENT, 0, 5.0, 0) }
            let vw = it.value.as_ref().map_or(0.0, |v| measure(v, 21.0) + 46.0);
            self.text(4, x + 54.0, mid, 21.0, &it.label, color, it.on, pw - 84.0 - vw);
            match (&it.value, &it.act) {
                (Some(v), Do::Turn(_)) if on => self.text(6, wide - 36.0, mid, 21.0, &format!("‹  {v}  ›"), INK, false, 0.0),
                (Some(v), _) => self.text(6, wide - 36.0, mid, 21.0, v, if on { INK } else { MUTED }, false, 0.0),
                (None, Do::Go(_)) => self.text(6, wide - 36.0, mid, 21.0, "›", color, false, 0.0),
                _ => {}
            }
            self.zones.push((x + 20.0, y, x + pw - 20.0, y + rh, Zone::Row(i)));
            y += rh;
        }
        if items.len() > rows { self.text(4, x + 36.0, H - 40.0, 18.0, &format!("{} sur {}", cur + 1, items.len()), MUTED, false, 0.0) }
    }

    fn render(&mut self) {
        let Some((w, h)) = self.props.get("osd-dimensions").and_then(|d| Some((d["w"].as_f64()?, d["h"].as_f64()?))).filter(|d| d.1 > 0.0) else { return };
        self.width = H * w / h;
        let place = if self.menu.is_empty() && self.visible() { self.sub_pos.min(78.0) } else { self.sub_pos };
        if (self.num("sub-pos", 100.0) - place).abs() > 0.5 { self.set("sub-pos", place) }
        self.buf.clear();
        self.zones.clear();
        let now = Instant::now();
        match self.menu.last().copied() {
            Some((m, i)) => self.panel(m, i),
            None if self.visible() => self.controls(),
            None => {}
        }
        if now < self.vol {
            let (v, mute) = (self.num("volume", 0.0), self.yes("mute"));
            self.rect(48.0, 40.0, 330.0, 56.0, INK, 40, 14.0, 0);
            self.text(4, 68.0, 68.0, 21.0, &if mute { "Son coupé".into() } else { format!("Volume {v:.0}") }, PAPER, true, 0.0);
            self.rect(196.0, 65.0, 160.0, 6.0, PAPER, 180, 3.0, 0);
            if !mute { self.rect(196.0, 65.0, 160.0 * v / 150.0, 6.0, if v > 100.0 { GOLD } else { ACCENT }, 0, 3.0, 0) }
        }
        let note = if self.yes("paused-for-cache") { Some("Chargement…".to_string()) } else { self.toast.clone().filter(|t| now < t.1).map(|t| t.0) };
        if note.is_none() { self.toast = None }
        if let Some(t) = note {
            let tw = measure(&t, 23.0) + 48.0;
            self.rect((self.width - tw) / 2.0, 40.0, tw, 52.0, INK, 40, 14.0, 0);
            self.text(5, self.width / 2.0, 66.0, 23.0, &t, PAPER, true, 0.0);
        }
        if self.show_fps {
            let fps = self.num("container-fps", 0.0);
            let w = self.props.get("video-params").and_then(|v| v["w"].as_i64()).unwrap_or(0);
            let h = self.props.get("video-params").and_then(|v| v["h"].as_i64()).unwrap_or(0);
            let hw = self.props.get("hwdec-current").and_then(Value::as_str).unwrap_or("cpu");
            let drops = self.num("frame-drop-count", 0.0) as i64;
            let label = format!("{fps:.3} fps · {w}x{h} · {hw} · {drops} drops");
            let lw = measure(&label, 19.0) + 32.0;
            self.rect(28.0, 24.0, lw, 40.0, INK, 55, 10.0, 0);
            self.text(4, 44.0, 44.0, 19.0, &label, PAPER, false, 0.0);
        }
        if self.buf != self.sent {
            let kind = if self.buf.is_empty() { "none" } else { "ass-events" };
            self.mpv.call(json!({"name": "osd-overlay", "id": 1, "format": kind, "data": self.buf, "res_x": self.width.round() as i64, "res_y": H as i64, "z": 100}));
            self.sent = self.buf.clone();
            self.drawings += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play(file: &Path) -> Report {
        let (tx, rx) = channel();
        let p = Player::new(move |r| { let _ = tx.send(r); }, || {});
        p.play(Request { id: "t".into(), title: "Essai".into(), file: file.to_string_lossy().into(), volume: 80, sub_scale: 1.0, ..Default::default() });
        let limit = Instant::now() + Duration::from_secs(90);
        loop {
            let r = rx.recv_timeout(limit.saturating_duration_since(Instant::now())).expect("la lecture ne finit pas");
            if r.done { return r }
        }
    }

    /// Vrai mpv sur les vidéos de `essais.sh` : `CINE_ESSAIS=dossier cargo test -- --ignored vraies_lectures`
    #[test]
    #[ignore]
    fn vraies_lectures() {
        let dir = std::path::PathBuf::from(std::env::var("CINE_ESSAIS").unwrap());
        let mut n = 0;
        for f in std::fs::read_dir(&dir).unwrap().flatten().map(|f| f.path()) {
            let bad = f.extension().is_some_and(|e| e == "avi_");
            let r = play(&f);
            println!("{} : fin {}, erreur {:?}, {:.1} s", f.display(), r.eof, r.error, r.pos);
            if bad { assert_eq!(r.error.as_deref(), Some(UNREADABLE)) } else { assert!(r.eof && r.error.is_none(), "{}", f.display()) }
            n += 1;
        }
        assert!(n > 1);
    }

    /// Commandes affichées 8 s, puis flèche maintenue : `CINE_ESSAI=long.mkv cargo test -- --ignored mesure_lecteur`
    #[test]
    #[ignore]
    fn mesure_lecteur() {
        let (tx, rx) = channel();
        let p = Player::new(move |r| { let _ = tx.send(r); }, || {});
        p.play(Request { id: "t".into(), title: "Mesure".into(), file: std::env::var("CINE_ESSAI").unwrap(), volume: 80, sub_scale: 1.0, ..Default::default() });
        let t = Instant::now();
        while !p.snap.lock().unwrap().as_ref().is_some_and(|s| s.pos >= 6) { assert!(t.elapsed().as_secs() < 30); std::thread::sleep(Duration::from_millis(20)) }
        p.act("info", 0.0, "manette");
        std::thread::sleep(Duration::from_secs(8));
        for n in 1..=30 { p.act("right", n as f64, "manette"); std::thread::sleep(Duration::from_millis(40)) }
        std::thread::sleep(Duration::from_secs(2));
        println!("position après la flèche : {}", p.snap.lock().unwrap().as_ref().unwrap().pos);
        p.act("stop", 0.0, "manette");
        assert_eq!(rx.iter().find(|r| r.done).unwrap().error, None);
        println!("{}", std::fs::read_to_string(crate::store::DATA.join("lectures.log")).unwrap().lines().last().unwrap());
    }

    /// Le clavier ne donne pas de compteur : une touche brève saute de 10 s, une touche maintenue accélère.
    #[test]
    #[ignore]
    fn clavier_maintenu() {
        let (tx, rx) = channel();
        let p = Player::new(move |r| { let _ = tx.send(r); }, || {});
        p.play(Request { id: "t".into(), title: "Clavier".into(), file: std::env::var("CINE_ESSAI").unwrap(), volume: 80, sub_scale: 1.0, ..Default::default() });
        let pos = || p.snap.lock().unwrap().as_ref().map_or(0, |s| s.pos);
        let t = Instant::now();
        while pos() < 3 { assert!(t.elapsed().as_secs() < 30); std::thread::sleep(Duration::from_millis(20)) }
        let before = pos();
        p.act("right", 0.0, "clavier");
        std::thread::sleep(Duration::from_millis(1500));
        let tap = pos() - before;
        for _ in 0..90 { p.act("right", 0.0, "clavier"); std::thread::sleep(Duration::from_millis(33)) }
        std::thread::sleep(Duration::from_millis(1500));
        let held = pos() - before - tap;
        for _ in 0..120 { p.act("right", 0.0, "clavier"); std::thread::sleep(Duration::from_millis(33)) }
        std::thread::sleep(Duration::from_millis(500));
        assert!(p.active(), "maintenir la flèche ne doit pas finir le film");
        println!("au bout : {} s", pos());
        p.act("stop", 0.0, "clavier");
        assert_eq!(rx.iter().find(|r| r.done).unwrap().error, None);
        println!("touche brève : {tap} s, touche maintenue 3 s : {held} s");
        assert!((8..=16).contains(&tap) && (200..=1200).contains(&held));
    }

    /// Vrai mpv, vraie vidéo : `CINE_ESSAI=essai.mkv CINE_CAPTURES=dossier cargo test -- --ignored vrai_mpv`
    #[test]
    #[ignore]
    fn vrai_mpv() {
        let (file, out) = (std::env::var("CINE_ESSAI").unwrap(), std::env::var("CINE_CAPTURES").unwrap());
        let (tx, rx) = channel();
        let p = Player::new(move |r| { let _ = tx.send(r); }, || {});
        p.play(Request { id: "t".into(), title: "Le Boucher {essai}".into(), file, start: 20.0, volume: 80, sub_scale: 1.0, french: true, ..Default::default() });
        let snap = |what: &str, ok: &dyn Fn(&Snapshot) -> bool| -> Snapshot {
            let t = Instant::now();
            loop {
                if let Some(s) = p.snap.lock().unwrap().clone().filter(|s| ok(s)) { return s }
                assert!(t.elapsed().as_secs() < 12, "{what} : {:?}", p.snap.lock().unwrap());
                std::thread::sleep(Duration::from_millis(30));
            }
        };
        let shot = |name: &str| { std::thread::sleep(Duration::from_millis(500)); p.act("capture", 0.0, name.to_string().leak()); std::thread::sleep(Duration::from_millis(500)) };
        std::env::set_var("CINE_CAPTURES", &out);
        let s = snap("démarrage", &|s| s.duration > 0 && s.pos >= 20 && !s.audio.is_empty() && !s.chapters.is_empty());
        println!("{s:#?}");
        assert!(s.audio.iter().any(|t| t.on && t.name.contains("Français")), "la VF doit être choisie");
        assert_eq!((s.subs.len(), s.chapters.len()), (3, 3));
        shot("1-barre");
        p.act("volup", 0.0, "manette"); snap("volume", &|s| s.volume == 85);
        p.act("subtoggle", 0.0, "manette"); snap("sous-titres", &|s| s.subs.iter().any(|t| t.on && t.name.contains("Français")) && s.subs_on);
        p.act("subup", 0.0, "manette"); p.act("subup", 0.0, "manette"); snap("taille", &|s| s.sub_scale == 120);
        shot("2-taille"); assert_eq!(snap("x", &|_| true).subs[1].name, "Français · fichier");
        p.act("subs", 0.0, "manette"); shot("3-menu-sous-titres");
        p.act("up", 0.0, "manette"); p.act("ok", 0.0, "manette"); snap("piste", &|s| !s.subs.iter().any(|t| t.on && t.name.contains("Français") && s.subs_on));
        p.act("back", 0.0, "manette");
        p.act("next", 0.0, "manette"); snap("chapitre", &|s| s.chapter == 1);
        p.act("seekto", 100.0, "telephone"); snap("position", &|s| s.pos >= 99);
        p.act("left", 0.0, "manette"); snap("recul", &|s| s.pos < 96);
        p.act("menu", 0.0, "clavier"); shot("4-menu");
        p.act("back", 0.0, "manette");
        p.act("playpause", 0.0, "manette"); snap("pause", &|s| s.pause);
        p.act("back", 0.0, "manette"); assert!(p.active());
        std::thread::sleep(Duration::from_millis(200));
        assert!(p.active(), "un seul B ne doit pas quitter");
        p.act("back", 0.0, "manette");
        let r = rx.iter().find(|r| r.done).unwrap();
        println!("{r:?}");
        assert!(r.error.is_none() && !r.eof && r.pos > 83.0 && r.volume == 85);
        assert_eq!(r.aid, Some(2), "la piste son doit être retenue");
    }

    /// Vrai film, vrai serveur : `CINE_FILM=… CINE_IMDB=tt… CINE_CAPTURES=dossier cargo test -- --ignored vrais_sous_titres`
    #[test]
    #[ignore]
    fn vrais_sous_titres() {
        let (file, id) = (std::env::var("CINE_FILM").unwrap(), std::env::var("CINE_IMDB").unwrap());
        let (tx, rx) = channel();
        let p = Player::new(move |r| { let _ = tx.send(r); }, || {});
        let open = |sid: Option<i64>| p.play(Request { id: id.clone(), title: "Essai".into(), file: file.clone(), start: 1200.0, volume: 80, sub_scale: 1.0, sid, ..Default::default() });
        let snap = |what: &str, ok: &dyn Fn(&Snapshot) -> bool| {
            let t = Instant::now();
            while !p.snap.lock().unwrap().as_ref().is_some_and(ok) {
                assert!(t.elapsed().as_secs() < 45, "{what} : {:?}", p.snap.lock().unwrap());
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        open(None);
        snap("ouverture", &|s| s.pos > 1200);
        for (n, name) in [(2.0, "Chinois"), (1.0, "Anglais")] {
            p.act("chercher", n, "manette");
            snap(name, &|s| s.subs.iter().any(|t| t.on && t.name.contains(name) && t.name.ends_with("téléchargé")));
        }
        p.act("subs", 0.0, "manette");
        std::thread::sleep(Duration::from_millis(1500));
        p.act("capture", 0.0, "sous-titres");
        std::thread::sleep(Duration::from_millis(1500));
        p.act("stop", 0.0, "telephone");
        let r = rx.iter().find(|r| r.done).unwrap();
        assert_eq!((r.sid, r.error), (Some(ONLINE), None));
        // à la reprise, le dernier choisi revient tout seul
        open(r.sid);
        snap("reprise", &|s| s.subs.iter().any(|t| t.on && t.name == "Anglais · téléchargé") && s.subs.iter().any(|t| t.name.starts_with("Chinois") && t.name.ends_with("téléchargé")));
        println!("{:#?}", p.snap.lock().unwrap().as_ref().unwrap().subs);
        p.act("stop", 0.0, "telephone");
        rx.iter().find(|r| r.done).unwrap();
    }

    #[test]
    fn detecte_frequence_ecran_kscreen() {
        let sample = "\
Output: 1 HDMI-A-1 d537f481
\tenabled
\tconnected
\tModes:  1:1920x1080@60.00*!  2:1920x1080@60.00  3:1920x1080@59.94  4:1920x1080@50.00  5:1920x1080@30.00  6:1920x1080@29.97  7:1920x1080@24.00  8:1920x1080@23.98
";
        assert_eq!(parse_kscreen_mode(sample, 23.976), Some(("HDMI-A-1".into(), "1".into(), "8".into())));
        assert_eq!(parse_kscreen_mode(sample, 24.0), Some(("HDMI-A-1".into(), "1".into(), "7".into())));
        assert_eq!(parse_kscreen_mode(sample, 25.0), Some(("HDMI-A-1".into(), "1".into(), "4".into())));
        assert_eq!(parse_kscreen_mode(sample, 59.94), Some(("HDMI-A-1".into(), "1".into(), "3".into())));
        assert_eq!(parse_kscreen_mode(sample, 60.0), None);
    }

    #[test]
    fn detecte_image_absente_ou_nulle() {
        assert!(!has_video_params(&Value::Null));
        assert!(!has_video_params(&json!({})));
        assert!(!has_video_params(&json!({"w": 0, "h": 0})));
        assert!(has_video_params(&json!({"w": 3840, "h": 2160})));
    }

    #[test]
    fn noms_de_pistes() {
        assert_eq!(track_name(&json!({"id": 1, "type": "audio", "lang": "fre", "demux-channel-count": 6})), "Français · 5.1");
        assert_eq!(track_name(&json!({"id": 2, "type": "sub", "lang": "zh-CN", "external": true})), "Chinois");
        assert_eq!(full_name(&json!({"id": 4, "type": "sub", "lang": "zh-CN", "external": true, "external-filename": "/films/a.zh.srt"})), "Chinois · fichier");
        let mine = crate::store::DATA.join("sous-titres");
        let at = |n: &str| full_name(&json!({"id": 5, "type": "sub", "external": true, "external-filename": mine.join(n).to_string_lossy()}));
        assert_eq!(at("tt1-aaaaaaaa-7.ok.zho.srt"), "Chinois simplifié · téléchargé");
        assert_eq!(at("tt1-aaaaaaaa-7.nc.eng.srt"), "Anglais · non garanti");
        assert_eq!(full_name(&json!({"id": 6, "type": "sub", "lang": "fre"})), "Français · intégré");
        assert_eq!(track_name(&json!({"id": 3, "type": "sub", "lang": "eng", "title": "English SDH"})), "Anglais · English SDH");
        assert_eq!(clock(3725.4), "1:02:05");
    }
}
