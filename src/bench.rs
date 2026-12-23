//! Test de lecture : joue des extraits avec plusieurs réglages et écrit `mesures.txt`.
//! Aucun titre de film n'y figure.
use crate::{core::Core, mpv::{self, Mpv}, player::{self, Request, ScreenMode, Way}, store::DATA};
use serde_json::{json, Value};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

static RUNNING: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);
/// Le démarrage et l'adaptation de l'écran perdent des images qui ne disent rien des réglages.
const WARM_UP: Duration = Duration::from_secs(5);
const WINDOW: Duration = Duration::from_secs(10);

pub fn running() -> bool { RUNNING.load(Ordering::Relaxed) }

pub fn cancel() { CANCEL.store(true, Ordering::Relaxed) }

/// À la fermeture de l'application : ne pas laisser le film ouvert ni l'écran sur un autre mode.
pub fn stop() {
    cancel();
    let t = Instant::now();
    while running() && t.elapsed() < Duration::from_secs(8) { std::thread::sleep(Duration::from_millis(50)) }
}

/// Le bouton de Réglages.
pub fn press(core: &Arc<Core>) {
    if core.player().active() { return core.toast("Un film est en cours de lecture") }
    if RUNNING.swap(true, Ordering::Relaxed) { return }
    CANCEL.store(false, Ordering::Relaxed);
    core.changed();
    let core = core.clone();
    std::thread::spawn(move || {
        let films = pick(&core);
        core.toast(if films.is_empty() { "Aucun film disponible pour le test".to_string() } else {
            let adapt = core.cfg.lock().unwrap().match_refresh;
            let (text, message) = run(&films, adapt, &cases());
            match save(&text) { Ok(()) => message, Err(e) => format!("Mesures non enregistrées : {e}") }
        });
        RUNNING.store(false, Ordering::Relaxed);
        core.changed();
    });
}

/// Le plus gros fichier 4K et le plus gros 1080p : les plus durs à lire de chaque sorte.
fn pick(core: &Core) -> Vec<(&'static str, String)> {
    let cat = core.catalog();
    ["4K", "1080p"].into_iter().filter_map(|q| {
        cat.films.iter().flat_map(|f| &f.versions)
            .filter(|v| v.quality.iter().any(|x| x == q) && std::path::Path::new(&v.path).exists())
            .max_by_key(|v| v.size).map(|v| (q, v.path.clone()))
    }).collect()
}

struct Case { name: &'static str, way: Way, extra: Vec<String>, adapt: bool }

fn cases() -> Vec<Case> {
    let list = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let look = |fine: bool| player::FINER.iter().map(|(n, f, l)| format!("--{n}={}", if fine { f } else { l })).collect::<Vec<_>>();
    let case = |name, extra| Case { name, way: Way::Fast, extra, adapt: true };
    let copy = if cfg!(windows) { "--hwdec=d3d11va-copy" } else { "--hwdec=vaapi-copy" };
    let mut v = vec![case("réglages de départ", vec![]), case("image légère", look(false)), case("image fine", look(true)),
        case("décodage avec copie", list(&[copy])), case("ancien moteur d'affichage", list(&["--vo=gpu"])),
        case("calé sur l'écran", list(&["--video-sync=display-resample"])),
        Case { name: "mode de secours", way: Way::Plain, extra: vec![], adapt: true }];
    if mpv::flatpak() { v.push(Case { name: "lecteur Flatpak", way: Way::Boxed, extra: vec![], adapt: true }) }
    if cfg!(target_os = "linux") { v.push(Case { name: "écran non adapté", way: Way::Fast, extra: vec![], adapt: false }) }
    v
}

/// Rend le rapport et le message à afficher.
fn run(films: &[(&str, String)], adapt: bool, cases: &[Case]) -> (String, String) {
    let total = films.len() * cases.len();
    let mut out = machine();
    let mut summary = vec![];
    let mut n = 0;
    'all: for (quality, file) in films {
        let _ = writeln!(out, "\n== {quality}");
        let mut screen = None;
        for c in cases {
            n += 1;
            if !c.adapt { screen = None }
            match one(file, c, n, total, adapt && c.adapt, &mut screen) {
                Ok((line, lost)) => {
                    let _ = writeln!(out, "{} : {line}", c.name);
                    if c.name == cases[0].name { summary.push(format!("{quality} : {lost} images perdues")) }
                }
                Err(e) => { let _ = writeln!(out, "{} : ÉCHEC, {e}", c.name); }
            }
            if CANCEL.load(Ordering::Relaxed) { let _ = writeln!(out, "(test arrêté)"); break 'all }
        }
    }
    let message = if CANCEL.load(Ordering::Relaxed) { "Test arrêté".into() } else { format!("Test terminé. {}", summary.join(", ")) };
    (out, message)
}

fn one(file: &str, c: &Case, n: usize, total: usize, adapt: bool, screen: &mut Option<Option<ScreenMode>>) -> Result<(String, i64), String> {
    let req = Request { title: "Test de lecture".into(), file: file.into(), fullscreen: !cfg!(test), sub_scale: 1.0, ..Default::default() };
    let mut args = player::arguments(&req, c.way);
    args.extend(["--start=30%", "--sid=no"].map(String::from));
    args.extend(c.extra.iter().cloned());
    let begun = Instant::now();
    let mut m = Mpv::start(c.way == Way::Boxed, &args, file, &[], |_| {})?;
    for key in ["ESC", "q", "CLOSE_WIN"] { m.call(json!(["keybind", key, "quit 4"])); }
    let result = follow(&mut m, begun, n, total, adapt, screen);
    m.call(json!(["quit"]));
    // code 4 : la personne a demandé l'arrêt
    if m.finish() == Some(4) { CANCEL.store(true, Ordering::Relaxed) }
    result
}

fn follow(m: &mut Mpv, begun: Instant, n: usize, total: usize, adapt: bool, screen: &mut Option<Option<ScreenMode>>) -> Result<(String, i64), String> {
    let num = |m: &mut Mpv, k: &str| get(m, k).as_f64().unwrap_or(0.0);
    while get(m, "video-out-params")["w"].as_i64().unwrap_or(0) == 0 {
        alive(m)?;
        if begun.elapsed() > Duration::from_secs(25) { return Err("aucune image".into()) }
        std::thread::sleep(Duration::from_millis(20));
    }
    let first = begun.elapsed().as_millis();
    if adapt && screen.is_none() {
        let fps = num(m, "container-fps");
        if fps > 10.0 { *screen = Some(ScreenMode::apply(fps)) }
    }
    m.call(json!(["show-text", format!("Test de lecture {n}/{total}\nÉchap ou B pour arrêter"), 3000, 0]));
    wait(m, WARM_UP, |_| {})?;

    const COUNTS: [&str; 4] = ["frame-drop-count", "decoder-frame-drop-count", "vo-delayed-frame-count", "mistimed-frame-count"];
    let before = COUNTS.map(|k| num(m, k));
    let (from, cpu, clock) = (num(m, "time-pos"), cpu_ticks(), Instant::now());
    let (mut gpu, mut sync) = (vec![], 0f64);
    wait(m, WINDOW, |m| {
        gpu.extend(gpu_busy());
        sync = sync.max(get(m, "avsync").as_f64().unwrap_or(0.0).abs());
    })?;
    let after = COUNTS.map(|k| num(m, k));
    let lost: [i64; 4] = std::array::from_fn(|i| (after[i] - before[i]) as i64);
    let pace = (num(m, "time-pos") - from) / clock.elapsed().as_secs_f64();
    let cpu = match (cpu, cpu_ticks()) {
        (Some(a), Some(b)) if b.1 > a.1 => format!("{:.0} %", 100.0 * (b.0 - a.0) as f64 / (b.1 - a.1) as f64),
        _ => "?".into(),
    };
    let gpu = if gpu.is_empty() { "?".into() } else { format!("{} % (max {})", gpu.iter().sum::<u64>() / gpu.len() as u64, gpu.iter().max().unwrap()) };
    // temps de calcul moyen d'une image par la carte graphique, en millisecondes
    let passes = get(m, "vo-passes");
    let sum = |k: &str| passes[k].as_array().map_or(0.0, |l| l.iter().map(|p| p["avg"].as_f64().unwrap_or(0.0)).sum::<f64>() / 1e6);
    let p = get(m, "video-params");
    let codec = get(m, "current-tracks/video/codec");
    let text = |v: Value| v.as_str().unwrap_or("?").to_string();
    let (vo, context, hwdec) = (text(get(m, "current-vo")), text(get(m, "current-gpu-context")), text(get(m, "hwdec-current")));
    let line = format!("{} perdues à l'affichage, {} au décodage, {} en retard, {} décalées | vitesse {pace:.3} | calcul {:.1} ms par image, {:.1} ms par répétition | carte graphique {gpu} | processeur {cpu} | 1re image {first} ms | son décalé de {:.0} ms max | {} {}x{} {} {} {:.3} i/s | écran {:.3} Hz ({:.3} mesuré), gigue {:.4} | {vo} {context} {hwdec} | fenêtre {}x{}",
        lost[0], lost[1], lost[2], lost[3], sum("fresh"), sum("redraw"), sync * 1000.0,
        text(codec), p["w"], p["h"], p["pixelformat"].as_str().unwrap_or("?"), p["gamma"].as_str().unwrap_or("?"), num(m, "container-fps"),
        num(m, "display-fps"), num(m, "estimated-display-fps"), num(m, "vsync-jitter"), num(m, "osd-width"), num(m, "osd-height"));
    Ok((line, lost[0] + lost[1]))
}

fn get(m: &mut Mpv, name: &str) -> Value { m.call(json!(["get_property", name])).unwrap_or_default() }

fn alive(m: &mut Mpv) -> Result<(), String> {
    if CANCEL.load(Ordering::Relaxed) { return Err("arrêté".into()) }
    match m.child.try_wait() { Ok(None) => Ok(()), _ => Err("le lecteur s'est fermé".into()) }
}

fn wait(m: &mut Mpv, time: Duration, mut each: impl FnMut(&mut Mpv)) -> Result<(), String> {
    let t = Instant::now();
    while t.elapsed() < time {
        alive(m)?;
        each(m);
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(())
}

/// (occupé, total) depuis le démarrage, tous cœurs confondus. Linux seulement.
fn cpu_ticks() -> Option<(u64, u64)> { parse_cpu(&std::fs::read_to_string("/proc/stat").ok()?) }
fn parse_cpu(s: &str) -> Option<(u64, u64)> {
    let v: Vec<u64> = s.lines().next()?.split_whitespace().skip(1).take(8).filter_map(|x| x.parse().ok()).collect();
    let total = v.iter().sum::<u64>();
    Some((total - v.get(3)? - v.get(4)?, total))
}

fn gpu_busy() -> Option<u64> {
    std::fs::read_dir("/sys/class/drm").ok()?.flatten()
        .filter_map(|e| std::fs::read_to_string(e.path().join("device/gpu_busy_percent")).ok()?.trim().parse().ok()).max()
}

fn machine() -> String {
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    let field = |text: &str, key: &str| text.lines().find(|l| l.starts_with(key)).and_then(|l| l.split_once([':', '='])).map_or("?".into(), |(_, v)| v.trim().trim_matches('"').to_string());
    let mut s = format!("===== {} | Ciné Salon {}\n", chrono::Local::now().format("%Y-%m-%d %H:%M"), crate::update::VERSION);
    if cfg!(target_os = "linux") {
        let _ = writeln!(s, "{} | noyau {}", field(&read("/etc/os-release"), "PRETTY_NAME"), read("/proc/sys/kernel/osrelease").trim());
        let _ = writeln!(s, "{} | mémoire {} | régulateur {}", field(&read("/proc/cpuinfo"), "model name"), field(&read("/proc/meminfo"), "MemTotal"),
            read("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor").trim());
        let _ = writeln!(s, "session {} {}", std::env::var("XDG_SESSION_TYPE").unwrap_or_default(), std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default());
    } else { let _ = writeln!(s, "{}", std::env::consts::OS); }
    if let Some(v) = mpv::version() { let _ = writeln!(s, "{v}"); }
    s
}

fn save(text: &str) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::OpenOptions::new().create(true).append(true).open(DATA.join("mesures.txt"))?.write_all(format!("{text}\n").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charge_du_processeur() {
        assert_eq!(parse_cpu("cpu  10 0 5 80 5 0 0 0 0 0\ncpu0 1 2 3"), Some((15, 100)));
        assert_eq!(parse_cpu("cpu 1 2"), None);
        assert_eq!(parse_cpu(""), None);
    }

    /// `CINE_ESSAI=film.mkv CINE_CAS=secours cargo test -- --ignored test_de_lecture`
    #[test]
    #[ignore]
    fn test_de_lecture() {
        let only = std::env::var("CINE_CAS").unwrap_or_default();
        let list: Vec<Case> = cases().into_iter().filter(|c| c.name.contains(&only)).collect();
        assert!(!list.is_empty());
        let (text, message) = run(&[("essai", std::env::var("CINE_ESSAI").unwrap())], false, &list);
        println!("{text}\n{message}");
        save(&text).unwrap();
        assert!(!text.contains("ÉCHEC"));
    }
}
