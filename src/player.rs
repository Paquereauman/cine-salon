//! Lecteur : pilote mpv et dessine ses menus. Manette, téléphone, clavier et souris
//! passent tous par les mêmes actions (« up », « ok », « subs », « volup »…).
use crate::mpv::{self, Mpv};
use crate::subs::{self, Sub};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
    Subs(u64, Result<Vec<Sub>, String>),
    SubFile(u64, Result<(PathBuf, bool), String>),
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
                let mut way = Way::Fast;
                let r = loop {
                    round += 1;
                    let mut r = session(&req, way, round, &tx, &rx, &snap, &report, &changed, &mut next);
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

const WATCHED: [&str; 27] = ["pause", "time-pos", "duration", "volume", "mute", "sub-scale", "sub-delay", "sub-pos", "sub-visibility",
    "sid", "aid", "track-list", "chapter", "chapter-list", "speed", "audio-delay", "af", "panscan", "brightness", "osd-dimensions",
    "mouse-pos", "demuxer-cache-time", "paused-for-cache", "fullscreen", "video-params", "hwdec-current", "frame-drop-count"];

/// Façons de lire, de la plus rapide à la plus tolérante.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Way { Fast, Plain, Boxed }
impl Way {
    fn next(self) -> Option<Way> {
        match self { Way::Fast => Some(Way::Plain), Way::Plain => mpv::flatpak().then_some(Way::Boxed), Way::Boxed => None }
    }
    fn options(self) -> &'static [&'static str] {
        match self {
            // réglages légers d'abord : une petite puce graphique (Vega 8) doit tenir la 4K HDR ; `finer` embellit ensuite la HD
            Way::Fast if cfg!(target_os = "linux") => &["--profile=fast", "--dither=fruit", "--vo=gpu-next,gpu", "--hwdec=auto-safe"],
            Way::Fast => &["--vo=gpu-next,gpu", "--hwdec=auto"],
            // sans la carte graphique pour décoder, avec l'affichage le plus simple
            Way::Plain if cfg!(windows) => &["--vo=gpu", "--hwdec=no", "--profile=fast"],
            Way::Plain => &["--vo=gpu,x11", "--hwdec=no", "--profile=fast"],
            Way::Boxed => &["--profile=fast", "--dither=fruit", "--vo=gpu-next,gpu", "--hwdec=auto-safe"],
        }
    }
}
/// Belle image quand la puce graphique a de la marge (jusqu'à 1440p), et retour aux réglages légers si elle décroche.
const FINER: [(&str, &str, &str); 5] = [("scale", "spline36", "bilinear"), ("dscale", "mitchell", "bilinear"), ("correct-downscaling", "yes", "no"),
    ("sigmoid-upscaling", "yes", "no"), ("deband", "yes", "no")];
const UNREADABLE: &str = if cfg!(target_os = "linux") { "Ce film ne peut pas être lu : essaie Réglages, Codecs vidéo" } else { "Ce fichier ne peut pas être lu" };

fn arguments(r: &Request, way: Way, cached_sub: Option<&Path>) -> Vec<String> {
    let mut a: Vec<String> = ["--no-config", "--force-window=immediate", "--idle=no", "--keep-open=no", "--osc=no", "--osd-level=0",
        "--osd-bar=no", "--input-default-bindings=no", "--input-vo-keyboard=yes", "--cache=yes",
        "--demuxer-max-bytes=300MiB", "--demuxer-readahead-secs=60", "--sub-auto=fuzzy", "--sub-file-paths=Subs:subs:Sous-titres",
        "--slang=fr,fre,fra,fr-FR", "--subs-with-matching-audio=forced", "--sub-font-size=44", "--cursor-autohide=1500",
        "--volume-max=150", "--load-scripts=no"].map(String::from).to_vec();
    a.extend(way.options().iter().map(|s| s.to_string()));
    // pour comprendre une vidéo qui refuse de s'ouvrir ; réécrit à chaque lecture
    a.push(format!("--log-file={}", crate::store::DATA.join(format!("lecteur-{way:?}.log").to_lowercase()).display()));
    a.push(if r.fullscreen { "--fs" } else { "--no-fs" }.into());
    if cfg!(test) || (cfg!(debug_assertions) && std::env::var_os("CINE_SCRIPT").is_some()) { a.extend(["--focus-on=never", "--geometry=+-4000+100", "--ao=null"].map(String::from)) }
    a.push(format!("--volume={}", r.volume));
    a.push(format!("--sub-scale={}", r.sub_scale));
    a.push(format!("--title={}", r.title.replace('$', "$$")));
    if r.french { a.push("--alang=fr,fre,fra,fr-FR,vff,vfi".into()) }
    if let Some(p) = cached_sub { a.push(format!("--sub-file={}", p.to_string_lossy())) }
    if r.start > 0.0 { a.push(format!("--start={}", r.start as i64)) }
    for (name, v) in [("aid", r.aid), ("sid", r.sid)] {
        if let Some(v) = v { a.push(if v > 0 { format!("--{name}={v}") } else { format!("--{name}=no") }) }
    }
    a
}

#[allow(clippy::too_many_arguments)]
fn session(req: &Request, way: Way, round: u64, tx: &Sender<Msg>, rx: &Receiver<Msg>, snap: &Mutex<Option<Snapshot>>,
           report: &impl Fn(Report), changed: &impl Fn(), next: &mut Option<Box<Request>>) -> Report {
    let etx = tx.clone();
    let cached = subs::cached(&req.id);
    let mpv = match Mpv::start(way == Way::Boxed, &arguments(req, way, cached.as_deref()), &req.file, &WATCHED, move |e| { let _ = etx.send(Msg::Event(round, e)); }) {
        Ok(m) => m,
        Err(e) => return Report { id: req.id.clone(), pos: req.start, volume: req.volume, sub_scale: req.sub_scale, sub_style: req.sub_style,
            done: true, error: Some(e), ..Default::default() },
    };
    let now = Instant::now();
    let mut s = Session {
        mpv, props: HashMap::new(), title: req.title.clone(), menu: vec![], show: now + Duration::from_secs(5), vol: now, quit: now, toast: None,
        pad: true, style: req.sub_style, aspect: 0, zones: vec![], width: 1280.0, buf: String::new(), sent: String::new(), mouse: None, pos: req.start, sub_pos: 100.0,
        tx: tx.clone(), round, imdb: req.id.clone(), file: req.file.clone(), subs_online: req.subs_online, subs_cached: cached.is_some(),
        subs_auto_checked: false, subs_searching: false, subs_downloading: false, subs_candidates: None, subs_next: 0, subs_found: false,
    };
    for (key, action) in KEYS {
        let repeat = if matches!(*action, "up" | "down" | "left" | "right" | "volup" | "voldown" | "subup" | "subdown") { "repeatable " } else { "" };
        s.mpv.call(json!(["keybind", key, format!("{repeat}script-message cine {action}")]));
    }
    s.apply_style(req.sub_style);
    let (mut eof, mut error, mut saved, mut drawn) = (false, None, now, now);
    let light = cfg!(target_os = "linux") && way != Way::Plain;
    let (mut finer, mut drops) = (None, (now, 0.0));
    let mut slow_told = way != Way::Fast || !cfg!(target_os = "linux");
    if way != Way::Fast { s.say("Lecture difficile, j'essaie autrement…", 4.0) }
    loop {
        let wait = if s.busy() { 200 } else { 1000 };
        let msg = rx.recv_timeout(Duration::from_millis(wait));
        let mut draw = true;
        match msg {
            Ok(Msg::Play(r)) => { *next = Some(r); s.mpv.call(json!(["quit"])); }
            #[cfg(test)]
            Ok(Msg::Act(a, _, name)) if a == "capture" => {
                s.mpv.call(json!(["screenshot-to-file", format!("{}/{name}.png", std::env::var("CINE_CAPTURES").unwrap()), "window"]));
            }
            Ok(Msg::Act(a, n, from)) => { s.pad = from != "clavier"; s.act(&a, n) }
            Ok(Msg::Subs(r, res)) if r == round => {
                s.subs_searching = false;
                // celui déjà gardé pour ce film vient d'être refusé : ne pas le reproposer
                let known = subs::cached(&s.imdb).filter(|_| s.subs_cached);
                let res = res.map(|mut l| { l.retain(|c| known.as_deref() != Some(subs::path_of(c, &s.imdb).as_path())); l });
                match res {
                    Ok(list) if !list.is_empty() => { s.subs_candidates = Some(list); s.subs_next = 0; s.try_next(); }
                    _ => { s.subs_candidates = Some(vec![]); s.subs_next = 0; s.say("Pas de sous-titres français trouvés", 3.0); }
                }
            }
            Ok(Msg::SubFile(r, res)) if r == round => {
                s.subs_downloading = false;
                match res {
                    Ok((path, exact)) => {
                        let added = s.mpv.call(json!(["sub-add", path.to_string_lossy().to_string(), "select", "Français (en ligne)", "fre"])).is_some();
                        if added {
                            s.subs_found = true;
                            s.say(if exact { "Sous-titres français trouvés, ils correspondent exactement à ton fichier" } else { "Sous-titres français trouvés" }, 3.0);
                        } else if !s.try_next() { s.say("Pas de sous-titres français trouvés", 3.0) }
                    }
                    Err(_) => if !s.try_next() { s.say("Pas de sous-titres français trouvés", 3.0) },
                }
            }
            Ok(Msg::Event(r, e)) if r == round => match e["event"].as_str().unwrap_or("") {
                "property-change" => {
                    let name = e["name"].as_str().unwrap_or("");
                    draw = s.property(name, &e["data"]);
                    if name == "track-list" && !s.subs_auto_checked { s.auto_sub_search(); }
                }
                "client-message" if cfg!(test) => {} // la souris de la personne devant l'écran ne doit pas fausser un essai
                "client-message" if e["args"][0] == "cine" => { s.pad = false; s.act(e["args"][1].as_str().unwrap_or(""), 0.0) }
                "end-file" => match e["reason"].as_str() {
                    Some("eof") => eof = true,
                    Some("error") => error = Some("Ce fichier ne peut pas être lu".to_string()),
                    _ => {}
                },
                "gone" => break,
                _ => draw = false,
            },
            Ok(_) => draw = false,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        // Le son avance mais aucune image n'est sortie : décodeur absent ou pilote en panne.
        if error.is_none() && s.no_picture() && s.pos > req.start + 4.0 {
            error = Some("Aucune image".to_string());
            s.mpv.call(json!(["quit"]));
        }
        if light && s.props.contains_key("video-params") {
            let count = s.num("frame-drop-count", 0.0);
            if finer.is_none() {
                finer = Some(s.props["video-params"]["w"].as_f64().unwrap_or(0.0) <= 2600.0);
                if finer == Some(true) { s.finer(true) }
                drops = (Instant::now(), count);
            } else if drops.0.elapsed() > Duration::from_secs(5) {
                // plus de deux images perdues par seconde
                if finer == Some(true) && count - drops.1 > 10.0 { finer = Some(false); s.finer(false) }
                drops = (Instant::now(), count);
            }
        }
        if !slow_told && s.pos > req.start + 3.0 && s.props.contains_key("video-params") {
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
        let view = s.snapshot(&req.id);
        let mut slot = snap.lock().unwrap();
        if slot.as_ref() != Some(&view) {
            *slot = Some(view);
            drop(slot);
            changed();
        }
        if saved.elapsed() > Duration::from_secs(15) {
            saved = Instant::now();
            report(s.report(&req.id));
        }
    }
    if eof && s.no_picture() { (eof, error) = (false, Some("Aucune image".to_string())) }
    let r = Report { done: true, eof, error, ..s.report(&req.id) };
    s.mpv.finish();
    r
}

const KEYS: &[(&str, &str)] = &[("UP", "up"), ("DOWN", "down"), ("LEFT", "left"), ("RIGHT", "right"), ("ENTER", "ok"), ("KP_ENTER", "ok"),
    ("ESC", "back"), ("BS", "back"), ("SPACE", "playpause"), ("s", "subs"), ("a", "audio"), ("c", "chapters"), ("m", "menu"), ("v", "subtoggle"),
    ("i", "info"), ("PGUP", "prev"), ("PGDWN", "next"), ("+", "volup"), ("-", "voldown"), ("KP_ADD", "volup"), ("KP_SUBTRACT", "voldown"),
    ("0", "mute"), ("g", "subup"), ("G", "subdown"), ("q", "stop"), ("CLOSE_WIN", "stop"), ("PLAYPAUSE", "playpause"), ("VOLUME_UP", "volup"),
    ("VOLUME_DOWN", "voldown"), ("STOP", "stop"), ("WHEEL_UP", "volup"), ("WHEEL_DOWN", "voldown"), ("MBTN_RIGHT", "menu"), ("MBTN_BACK", "back"),
    ("MBTN_LEFT", "click"), ("f", "fullscreen")];

// ---------- menus ----------
#[derive(Clone, Copy, PartialEq)]
enum Menu { Main, Subs, Audio, Chapters, Image }
#[derive(Clone, Copy)]
enum Knob { SubSize, SubDelay, SubPos, SubStyle, Volume, AudioDelay, Voice, Speed, Aspect, Fill, Light }
#[derive(Clone)]
enum Do { Go(Menu), Turn(Knob), Track(&'static str, i64), Chapter(usize), Restart, Quit, Online, Nothing }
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

fn track_name(t: &Value) -> String {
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
        if t["external"] == true { bits.push("fichier".into()) }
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
    subs_cached: bool,
    subs_auto_checked: bool,
    subs_searching: bool,
    subs_downloading: bool,
    subs_candidates: Option<Vec<Sub>>,
    subs_next: usize,
    subs_found: bool,
}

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
        if name == "time-pos" { self.pos = data.as_f64().unwrap_or(self.pos) }
        self.props.insert(name.into(), data.clone());
        !matches!(name, "time-pos" | "demuxer-cache-time" | "frame-drop-count")
    }

    fn finer(&mut self, on: bool) {
        for (name, fine, light) in FINER { self.mpv.call(json!(["set", name, if on { fine } else { light }])); }
    }

    /// `video-params` n'arrive qu'avec la première image décodée.
    fn no_picture(&self) -> bool {
        !self.props.contains_key("video-params") && self.tracks("video").iter().any(|t| t["albumart"] != true && t["image"] != true)
    }

    fn snapshot(&self, id: &str) -> Snapshot {
        let list = |kind: &str| self.tracks(kind).iter().map(|t| Track { id: t["id"].as_i64().unwrap_or(0), name: track_name(t), on: t["selected"] == true }).collect();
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
        Report {
            id: id.into(), pos: self.pos, duration: self.num("duration", 0.0), aid: chosen("audio"),
            sid: if self.subs_on() { chosen("sub").or((!self.tracks("sub").is_empty()).then_some(0)) } else { Some(0) }, volume: self.num("volume", 80.0).round() as i64,
            sub_scale: self.num("sub-scale", 1.0), sub_style: self.style, ..Default::default()
        }
    }

    // ---------- petits réglages ----------
    fn awake(&mut self, s: f64) { self.show = self.show.max(Instant::now() + Duration::from_secs_f64(s)) }
    fn say(&mut self, s: impl Into<String>, d: f64) { self.toast = Some((s.into(), Instant::now() + Duration::from_secs_f64(d))) }
    fn visible(&self) -> bool { Instant::now() < self.show || self.yes("pause") }
    fn busy(&self) -> bool {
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
        if prop == "sid" && id > 0 { self.set("sub-visibility", true) }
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
        self.say(on.map_or("Sous-titres masqués".into(), |t| format!("Sous-titres : {}", track_name(&t))), 1.8);
    }
    // ---------- sous-titres en ligne ----------
    fn has_french_sub(&self) -> bool {
        self.tracks("sub").iter().any(|t| t["lang"].as_str().and_then(language) == Some("Français"))
    }
    fn french_audio(&self) -> bool {
        self.tracks("audio").iter().find(|t| t["selected"] == true)
            .and_then(|t| t["lang"].as_str()).and_then(language) == Some("Français")
    }
    fn tracks_known(&self) -> bool {
        self.props.get("track-list").and_then(Value::as_array).is_some_and(|a| !a.is_empty())
    }
    fn auto_sub_search(&mut self) {
        if self.subs_auto_checked || !self.tracks_known() { return }
        self.subs_auto_checked = true;
        if self.subs_online && !self.subs_cached && subs::valid_imdb(&self.imdb) && !self.french_audio() && !self.has_french_sub() {
            self.say("Je cherche des sous-titres français…", 8.0);
            self.start_search();
        }
    }
    fn start_search(&mut self) {
        if self.subs_searching || self.subs_downloading { return }
        self.subs_searching = true;
        self.subs_candidates = None;
        self.subs_next = 0;
        let (tx, round, imdb, file) = (self.tx.clone(), self.round, self.imdb.clone(), self.file.clone());
        std::thread::spawn(move || {
            let r = subs::candidates(&imdb, Path::new(&file));
            let _ = tx.send(Msg::Subs(round, r));
        });
    }
    fn try_next(&mut self) -> bool {
        let Some(sub) = self.subs_candidates.as_ref().and_then(|l| l.get(self.subs_next)).cloned() else { return false };
        self.subs_next += 1;
        self.subs_downloading = true;
        let (tx, round, imdb, duration) = (self.tx.clone(), self.round, self.imdb.clone(), self.num("duration", 0.0));
        std::thread::spawn(move || {
            let r = subs::download(&sub, &imdb, duration).map(|p| (p, sub.exact));
            let _ = tx.send(Msg::SubFile(round, r));
        });
        true
    }
    fn online(&mut self) {
        if self.subs_searching || self.subs_downloading { return }
        if self.subs_candidates.as_ref().is_some_and(|l| self.subs_next < l.len()) {
            self.try_next();
            return;
        }
        self.say("Je cherche des sous-titres français…", 8.0);
        self.start_search();
    }
    fn seek(&mut self, d: f64, exact: bool) {
        self.mpv.call(json!(["seek", d, if exact { "relative+exact" } else { "relative+keyframes" }]));
        self.awake(2.5);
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
                item("Image et vitesse", Do::Go(Menu::Image)), item("Reprendre depuis le début", Do::Restart), item("Quitter le film", Do::Quit)]),
            Menu::Subs => {
                let (vis, cur) = (self.subs_on(), self.current_sub());
                let mut v = vec![Item { on: cur.is_none() || !vis, ..item("Aucun", Do::Track("sid", 0)) }];
                v.extend(self.tracks("sub").iter().map(|t| Item { on: vis && t["selected"] == true, ..item(track_name(t), Do::Track("sid", t["id"].as_i64().unwrap_or(0))) }));
                v.push(Item { sep: true, ..knob("Taille", pct(self.num("sub-scale", 1.0)), Knob::SubSize) });
                v.push(knob("Décalage", sec(self.num("sub-delay", 0.0), 1), Knob::SubDelay));
                v.push(knob("Hauteur", format!("{:.0}", 100.0 - self.sub_pos), Knob::SubPos));
                v.push(knob("Style", STYLES[self.style as usize].into(), Knob::SubStyle));
                if subs::valid_imdb(&self.imdb) {
                    v.push(item(if self.subs_found || self.subs_cached { "Essayer un autre sous-titre" } else { "Chercher en ligne" }, Do::Online));
                }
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
            Do::Restart => { self.mpv.call(json!(["seek", 0, "absolute"])); self.menu.clear(); self.awake(3.0) }
            Do::Quit => { self.mpv.call(json!(["quit"])); }
            Do::Online => self.online(),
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
            "rw" => self.seek(-n.max(5.0), false),
            "ff" => self.seek(n.max(5.0), false),
            "prev" => self.chapter(-1),
            "next" => self.chapter(1),
            "playpause" => { self.set("pause", !self.yes("pause")); self.awake(3.5) }
            "seekto" => { self.mpv.call(json!(["seek", n, "absolute"])); self.awake(3.5) }
            "info" => if Instant::now() < self.show { self.show = Instant::now() } else { self.awake(8.0) },
            "fullscreen" => self.set("fullscreen", !self.yes("fullscreen")),
            "stop" => { self.mpv.call(json!(["quit"])); }
            "click" => self.click(),
            _ if !self.menu.is_empty() => self.menu_act(a),
            "left" | "right" => {                              // plus on maintient, plus on avance vite
                let step = if n > 24.0 { 60.0 } else if n > 8.0 { 30.0 } else { 10.0 };
                self.seek(if a == "left" { -step } else { step }, step == 10.0)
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
                match self.items(self.menu[self.menu.len() - 1].0).1.swap_remove(i).act {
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
        let (dur, pos, wide) = (self.num("duration", 0.0), self.pos, self.width);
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
        if self.buf != self.sent {
            let kind = if self.buf.is_empty() { "none" } else { "ass-events" };
            self.mpv.call(json!({"name": "osd-overlay", "id": 1, "format": kind, "data": self.buf, "res_x": self.width.round() as i64, "res_y": H as i64, "z": 100}));
            self.sent = self.buf.clone();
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
        assert!(r.error.is_none() && !r.eof && r.pos > 85.0 && r.volume == 85);
        assert_eq!(r.aid, Some(2), "la piste son doit être retenue");
    }

    #[test]
    fn noms_de_pistes() {
        assert_eq!(track_name(&json!({"id": 1, "type": "audio", "lang": "fre", "demux-channel-count": 6})), "Français · 5.1");
        assert_eq!(track_name(&json!({"id": 2, "type": "sub", "lang": "zh-CN", "external": true})), "Chinois · fichier");
        assert_eq!(track_name(&json!({"id": 3, "type": "sub", "lang": "eng", "title": "English SDH"})), "Anglais · English SDH");
        assert_eq!(clock(3725.4), "1:02:05");
    }
}
