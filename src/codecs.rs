//! Codecs et décodage par la carte graphique : contrôle avec une vraie vidéo, puis installation sous Fedora et Nobara.
use crate::{core::Core, mpv, store::DATA};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SCRIPT: &str = include_str!("codecs.sh");
/// Une demi-seconde de HEVC 10 bits : le format des films 4K, absent d'un Fedora d'origine.
const SAMPLE: &[u8] = include_bytes!("media/hevc10.mkv");
static STATE: Mutex<State> = Mutex::new(State::Unknown);

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Health { pub player: bool, pub decoders: bool, pub gpu: bool }
impl Health {
    pub fn good(self) -> bool { self.player && self.decoders && self.gpu }
    fn text(self) -> &'static str {
        match self {
            Health { player: false, .. } => "Le lecteur mpv manque",
            Health { decoders: false, .. } => "Des codecs vidéo manquent",
            Health { gpu: false, .. } => "La carte graphique n'aide pas à la lecture",
            _ => "Codecs vidéo complets",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State { Unknown, Checking, Known(Health), Installing }

pub fn state() -> State { *STATE.lock().unwrap() }
fn set(core: &Core, s: State) {
    *STATE.lock().unwrap() = s;
    core.changed();
}

pub fn start(core: Arc<Core>) {
    if !cfg!(target_os = "linux") { return }
    std::thread::spawn(move || {
        set(&core, State::Checking);
        let h = check();
        if !h.good() { core.toast(format!("{} : va dans Réglages, Codecs vidéo", h.text())) }
        set(&core, State::Known(h));
    });
}

/// Le bouton de Réglages : installe ce qui manque et met à jour le reste.
pub fn press(core: &Arc<Core>) {
    let State::Known(before) = state() else { return };
    let core = core.clone();
    set(&core, State::Installing);
    std::thread::spawn(move || {
        let done = install(before, true);
        let h = check();
        core.toast(match done {
            Err(e) => e,
            Ok(()) if h.good() => "Codecs vidéo complets et à jour".into(),
            Ok(()) => format!("{}, malgré l'installation (détails dans codecs.log)", h.text()),
        });
        set(&core, State::Known(h));
    });
}

/// `cine-salon --codecs`, utilisé par l'installateur.
pub fn command_line() -> Result<String, String> {
    install(check(), false)?;
    let h = check();
    if h.player && h.decoders { Ok(h.text().into()) } else { Err(h.text().into()) }
}

fn install(h: Health, window: bool) -> Result<(), String> {
    let mut c = Command::new(if window { "pkexec" } else { "sudo" });
    c.args(["bash", "-c", SCRIPT, "codecs"]);
    if !h.decoders { c.arg("sw"); }
    if !h.gpu { c.arg("hw"); }
    if window {
        let log = std::fs::File::create(DATA.join("codecs.log")).map_err(|e| e.to_string())?;
        c.stdin(Stdio::null()).stderr(log.try_clone().map_err(|e| e.to_string())?).stdout(log);
    }
    match c.status().map(|s| s.code()) {
        Ok(Some(0)) => Ok(()),
        Ok(Some(126 | 127)) if window => Err("Installation annulée : le mot de passe est nécessaire".into()),
        Ok(Some(3)) => Err("Installation automatique prévue pour Nobara et Fedora seulement".into()),
        Ok(_) => Err("L'installation des codecs a échoué".into()),
        Err(_) => Err("Impossible de demander le mot de passe administrateur".into()),
    }
}

pub fn check() -> Health {
    let Some(exe) = mpv::find() else { return Health { player: false, decoders: false, gpu: !known_gpu() } };
    let file = DATA.join("essai-hevc.mkv");
    let _ = std::fs::write(&file, SAMPLE);
    let h = Health { player: true, decoders: decode(&exe, &file, "no").is_some(), gpu: !known_gpu() || decode(&exe, &file, "auto-copy").is_some_and(|hw| hw != "no") };
    let _ = std::fs::remove_file(&file);
    h
}

/// Carte AMD ou Intel : leur décodage dépend de paquets séparés.
fn known_gpu() -> bool {
    std::fs::read_dir("/sys/class/drm").into_iter().flatten().flatten()
        .filter_map(|e| std::fs::read_to_string(e.path().join("device/vendor")).ok())
        .any(|v| matches!(v.trim(), "0x1002" | "0x8086"))
}

/// Lit l'échantillon sans fenêtre et rend le décodeur matériel utilisé ; `None` si la vidéo est illisible.
fn decode(exe: &Path, file: &Path, hwdec: &str) -> Option<String> {
    let out = DATA.join("essai-codecs.txt");
    let mut child = Command::new(exe).args(["--no-config", "--vo=null", "--ao=null", "--load-scripts=no", "--msg-level=all=no,statusline=status",
        "--term-status-msg=DECODEUR=${hwdec-current} IMAGE=${video-params/w}\n"]).arg(format!("--hwdec={hwdec}")).arg("--").arg(file)
        .stdin(Stdio::null()).stdout(std::fs::File::create(&out).ok()?).stderr(Stdio::null()).spawn().ok()?;
    let limit = Instant::now() + Duration::from_secs(15);
    while child.try_wait().ok()?.is_none() {
        if Instant::now() > limit { let _ = child.kill(); let _ = child.wait(); break }
        std::thread::sleep(Duration::from_millis(30));
    }
    let text = std::fs::read_to_string(&out).unwrap_or_default();
    let _ = std::fs::remove_file(&out);
    decoder(&text)
}

fn decoder(text: &str) -> Option<String> {
    let line = text.lines().rev().find(|l| l.contains("IMAGE=640"))?;
    Some(line.split("DECODEUR=").nth(1)?.split_whitespace().next()?.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lit_le_decodeur() {
        assert_eq!(decoder("DECODEUR=(unavailable) IMAGE=(unavailable)\nDECODEUR=vaapi-copy IMAGE=640\n").as_deref(), Some("vaapi-copy"));
        assert_eq!(decoder("DECODEUR=no IMAGE=640").as_deref(), Some("no"));
        assert_eq!(decoder("DECODEUR=(unavailable) IMAGE=(unavailable)"), None);
    }
    /// Vrai mpv : `cargo test -- --ignored vrai_decodage`
    #[test]
    #[ignore]
    fn vrai_decodage() {
        let h = check();
        println!("{h:?}");
        assert!(h.player && h.decoders);
    }
}
