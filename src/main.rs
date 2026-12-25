#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod autostart;
mod bench;
mod codecs;
mod core;
mod discover;
mod images;
mod library;
mod meta;
mod mkv;
mod mpv;
mod names;
mod pad;
mod pages;
mod paint;
mod player;
mod remote;
mod sound;
mod store;
mod subs;
mod tidy;
mod ui;
mod update;
mod voice;

const ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");
#[cfg(not(windows))]
const ICON_SVG: &[u8] = include_bytes!("../assets/icon.svg");

fn load_icon() -> Option<eframe::egui::IconData> {
    let img = image::load_from_memory(ICON_PNG).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(eframe::egui::IconData { rgba: img.into_raw(), width, height })
}

#[cfg(not(windows))]
fn install_icon(force: bool) {
    let base = std::env::var_os("XDG_DATA_HOME").filter(|d| !d.is_empty()).map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share"));
    let hicolor = base.join("icons/hicolor");
    let png = hicolor.join("256x256/apps/cine-salon.png");
    let svg = hicolor.join("scalable/apps/cine-salon.svg");
    let mut changed = false;
    for (path, bytes) in [(&png, ICON_PNG), (&svg, ICON_SVG)] {
        if !force && path.exists() { continue }
        if let Some(p) = path.parent() { let _ = std::fs::create_dir_all(p); }
        if std::fs::write(path, bytes).is_ok() { changed = true }
    }
    if changed {
        let _ = std::process::Command::new("gtk-update-icon-cache").args(["-f", "-t"]).arg(&hicolor)
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
    }
}

#[cfg(windows)]
fn install_icon(_force: bool) {}

fn main() {
    update::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version") => return println!("{}", update::VERSION),
        Some("--install-icon") => return install_icon(true),
        Some("--update") => match update::command_line(args.iter().any(|a| a == "--force")) {
            Ok(s) => return println!("{s}"),
            Err(e) => { eprintln!("{e}"); std::process::exit(1) }
        },
        Some("--codecs") => match codecs::command_line() {
            Ok(s) => return println!("{s}"),
            Err(e) => { eprintln!("{e}"); std::process::exit(1) }
        },
        _ => {}
    }
    if args.first().map(String::as_str) == Some("--scan") { return scan_report() }
    install_icon(false);

    let (core, rx) = core::Core::start();
    remote::start(core.clone());
    pad::start(core.clone());
    sound::start(core.clone());
    update::start(core.clone());
    codecs::start(core.clone());
    let full = core.cfg.lock().unwrap().fullscreen && std::env::var("CINE_SCRIPT").is_err();
    let mut window = eframe::egui::ViewportBuilder::default().with_title("Ciné Salon").with_app_id("cine-salon")
        .with_min_inner_size([640.0, 360.0]).with_fullscreen(full)
        .with_active(std::env::var("CINE_SCRIPT").is_err());
    if !full { window = window.with_inner_size([1280.0, 720.0]); }
    if let Some(icon) = load_icon() { window = window.with_icon(icon); }
    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions { viewport: window, persist_window: false, ..Default::default() };
    // essais automatiques : hors de l'écran, pour ne gêner personne
    #[cfg(debug_assertions)]
    if std::env::var("CINE_SCRIPT").is_ok() { options.viewport = options.viewport.with_position([-4000.0, 100.0]).with_taskbar(false) }
    let done = core.clone();
    if let Err(e) = eframe::run_native("cine-salon", options, Box::new(move |cc| Ok(Box::new(ui::App::new(&cc.egui_ctx, core, rx))))) {
        eprintln!("Affichage impossible : {e}");
    }
    done.player().act("stop", 0.0, "clavier");
    bench::stop();
    update::restart_if_asked();
}

/// Outil de contrôle : parcourt les dossiers et décrit ce qui est reconnu, sans rien modifier.
fn scan_report() {
    let (core, _ui) = core::Core::start();
    let t = std::time::Instant::now();
    loop {
        std::thread::sleep(std::time::Duration::from_millis(300));
        let s = core.status.lock().unwrap().clone();
        if !s.scanning && t.elapsed().as_secs() > 3 || t.elapsed().as_secs() > 170 { break }
    }
    let c = core.catalog();
    for f in &core.cfg.lock().unwrap().folders { println!("DOSSIER {f}") }
    println!("{} films en {:.0} s, erreur : {:?}, hors ligne : {:?}", c.films.len(), t.elapsed().as_secs_f32(), core.status.lock().unwrap().error, c.offline);
    for f in &c.films {
        println!("{} {} | {:?} | {} | {} | {:?} | {}", f.letter, f.title, f.year, f.original, f.directors.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", "), f.saga, if f.known { "" } else { "INCONNU" });
    }
    for s in &c.sagas { println!("SAGA {} : {}", s.name, s.films.iter().map(|i| c.films[*i].title.as_str()).collect::<Vec<_>>().join(" / ")) }
    for p in &c.inbox { println!("RANGER {} -> {} / {:?}", p.from, p.places[0].1.display(), p.names) }
    for (i, w) in &c.recos { println!("RECO {} ({w})", c.films[*i].title) }
}
