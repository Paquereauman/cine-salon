//! Mise à jour depuis les versions publiées sur GitHub.
use crate::core::Core;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{atomic::{AtomicBool, Ordering}, Arc, LazyLock, Mutex};
use std::time::Duration;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const LATEST: &str = "https://api.github.com/repos/Paquereauman/cine-salon/releases/latest";
const ASSET: &str = if cfg!(windows) { "cine-salon.exe" } else { "cine-salon-linux" };
const LIMIT: u64 = 200 << 20;

/// Lu dès le départ : sous Linux, le chemin suit le fichier quand on le renomme.
pub static EXE: LazyLock<PathBuf> = LazyLock::new(|| std::env::current_exe().unwrap_or_default());
static STATE: Mutex<State> = Mutex::new(State::Idle);
static RESTART: AtomicBool = AtomicBool::new(false);

#[derive(Clone, PartialEq, Debug)]
pub enum State { Idle, Checking, Current, Available(Release), Loading(String), Failed, Ready }

#[derive(Clone, PartialEq, Debug)]
pub struct Release { pub version: String, url: String, sha256: String }

pub fn state() -> State { STATE.lock().unwrap().clone() }
fn set(core: &Core, s: State) {
    *STATE.lock().unwrap() = s;
    core.changed();
}

/// À appeler en premier dans `main`.
pub fn init() {
    let _ = std::fs::remove_file(beside(&EXE, "old"));
}
pub fn ask_restart() { RESTART.store(true, Ordering::Relaxed) }
/// Après la fermeture de la fenêtre : ouvre la nouvelle version.
pub fn restart_if_asked() {
    if RESTART.load(Ordering::Relaxed) { let _ = std::process::Command::new(&*EXE).spawn(); }
}

/// Regarde au démarrage puis toutes les six heures.
pub fn start(core: Arc<Core>) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(5));
        loop {
            if matches!(state(), State::Idle | State::Current | State::Failed) {
                if let Ok(Some(r)) = latest() {
                    core.toast(format!("Mise à jour {} disponible dans Réglages", r.version));
                    set(&core, State::Available(r));
                }
            }
            std::thread::sleep(Duration::from_secs(6 * 3600));
        }
    });
}

/// Le bouton de Réglages : chercher, puis installer.
pub fn press(core: &Arc<Core>) {
    let core = core.clone();
    match state() {
        State::Checking | State::Loading(_) | State::Ready => {}
        State::Available(r) => {
            set(&core, State::Loading(r.version.clone()));
            std::thread::spawn(move || match install(&r, &EXE) {
                Ok(()) => { core.toast("Mise à jour installée, Ciné Salon redémarre"); set(&core, State::Ready) }
                Err(e) => { core.toast(e); set(&core, State::Available(r)) }
            });
        }
        _ => {
            set(&core, State::Checking);
            std::thread::spawn(move || match latest() {
                Ok(Some(r)) => set(&core, State::Available(r)),
                Ok(None) => { core.toast("Ciné Salon est à jour"); set(&core, State::Current) }
                Err(e) => { core.toast(e); set(&core, State::Failed) }
            });
        }
    }
}

/// `cine-salon --update [--force]`
pub fn command_line(force: bool) -> Result<String, String> {
    match release()? {
        r if force || newer(&r.version, VERSION) => { install(&r, &EXE)?; Ok(format!("Version {} installée", r.version)) }
        _ => Ok(format!("Ciné Salon {VERSION} est à jour")),
    }
}

fn latest() -> Result<Option<Release>, String> { Ok(Some(release()?).filter(|r| newer(&r.version, VERSION))) }

fn get(url: &str, limit: u64, secs: u64) -> Result<Vec<u8>, String> {
    let agent = ureq::Agent::config_builder().https_only(true).timeout_connect(Some(Duration::from_secs(20)))
        .timeout_global(Some(Duration::from_secs(secs))).user_agent("CineSalon").build().new_agent();
    let mut last = String::new();
    for _ in 0..3 {
        match agent.get(url).call().and_then(|mut r| r.body_mut().with_config().limit(limit).read_to_vec()) {
            Ok(v) => return Ok(v),
            Err(ureq::Error::StatusCode(c)) => return Err(format!("GitHub a répondu {c}")),
            Err(e) => last = e.to_string(),
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    eprintln!("{url} : {last}");
    Err("GitHub n'est pas joignable, réessaie plus tard".into())
}

fn release() -> Result<Release, String> {
    let v = serde_json::from_slice(&get(LATEST, 4 << 20, 40)?).map_err(|_| "Réponse de GitHub illisible")?;
    parse(&v).ok_or_else(|| "Cette version n'a pas de programme pour ce PC".into())
}

fn parse(v: &serde_json::Value) -> Option<Release> {
    let a = v["assets"].as_array()?.iter().find(|a| a["name"] == ASSET)?;
    Some(Release {
        version: v["tag_name"].as_str()?.trim_start_matches('v').into(),
        url: a["browser_download_url"].as_str()?.into(),
        sha256: a["digest"].as_str()?.strip_prefix("sha256:")?.to_lowercase(),
    })
}

fn newer(a: &str, b: &str) -> bool {
    let n = |s: &str| s.split('.').map(|p| p.parse::<u32>().ok()).collect::<Option<Vec<_>>>();
    matches!((n(a), n(b)), (Some(a), Some(b)) if a > b)
}

fn install(r: &Release, exe: &Path) -> Result<(), String> {
    let data = get(&r.url, LIMIT, 1800)?;
    let sum: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    if sum != r.sha256 { return Err("Téléchargement abîmé, rien n'a été changé".into()) }
    swap(&data, exe).map_err(|e| format!("Mise à jour impossible : {e}"))
}

fn beside(exe: &Path, ext: &str) -> PathBuf {
    let mut n = exe.file_name().unwrap_or_default().to_os_string();
    n.push(format!(".{ext}"));
    exe.with_file_name(n)
}

/// Un programme ouvert ne peut pas être réécrit, mais il peut être renommé, sous Windows comme sous Linux.
fn swap(data: &[u8], exe: &Path) -> std::io::Result<()> {
    let (new, old) = (beside(exe, "new"), beside(exe, "old"));
    std::fs::write(&new, data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))?;
    }
    let _ = std::fs::remove_file(&old);
    std::fs::rename(exe, &old)?;
    if let Err(e) = std::fs::rename(&new, exe) {
        let _ = std::fs::rename(&old, exe);
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(newer("1.1.0", "1.0.9") && newer("1.10.0", "1.9.0") && newer("2.0.0", "1.9.9"));
        assert!(!newer("1.0.0", "1.0.0") && !newer("1.0.0", "1.1.0") && !newer("essai", "1.0.0"));
    }

    #[test]
    fn lit_une_version() {
        let mut v = serde_json::json!({"tag_name": "v1.2.0", "assets": [{"name": "autre"}, {"name": ASSET, "browser_download_url": "https://x/y", "digest": "sha256:AB"}]});
        assert_eq!(parse(&v), Some(Release { version: "1.2.0".into(), url: "https://x/y".into(), sha256: "ab".into() }));
        v["assets"][1]["digest"] = serde_json::Value::Null;      // sans empreinte, on n'installe pas
        assert_eq!(parse(&v), None);
    }

    #[test]
    fn remplace_le_programme() {
        let d = std::env::temp_dir().join(format!("cine-maj-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let exe = d.join("cine-salon.exe");
        std::fs::write(&exe, b"ancien").unwrap();
        swap(b"neuf", &exe).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"neuf");
        assert_eq!(std::fs::read(d.join("cine-salon.exe.old")).unwrap(), b"ancien");
        assert!(!d.join("cine-salon.exe.new").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
