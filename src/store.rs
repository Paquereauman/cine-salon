//! Réglages et stockage : tout vit dans ~/.cine-salon (même endroit sous Windows et Linux).
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::Write;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

pub static DATA: LazyLock<PathBuf> = LazyLock::new(|| {
    let dir = std::env::var_os("CINE_SALON_DATA").map(PathBuf::from).unwrap_or_else(|| {
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap_or_default();
        Path::new(&home).join(".cine-salon")
    });
    let _ = std::fs::create_dir_all(dir.join("img"));
    dir
});

pub fn img_path(name: &str) -> PathBuf {
    DATA.join("img").join(name)
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Config {
    pub folders: Vec<String>,
    /// Chercher tout seul les dossiers de films tant qu'il n'y en a aucun
    pub find_folders: bool,
    pub port: u16,
    /// "fr" = version française d'abord, "vo" = piste par défaut du fichier
    pub audio: String,
    pub volume: i64,
    pub sub_scale: f64,
    pub sub_style: i64,
    pub fullscreen: bool,
    /// Chercher en ligne des sous-titres français quand le film n'en a pas
    pub subs_online: bool,
    pub lan_ip: String,
    pub tmdb_key: String,
    pub remote_token: String,
    /// "lien" = l'original reste en place ; "deplacer" = le fichier change de dossier
    pub tidy_mode: String,
    pub tidy_auto: bool,
    /// Petits sons quand on se déplace, musique d'ambiance dans les menus
    pub sound_ui: bool,
    pub sound_ambient: bool,
    /// Style d'ambiance : "kalimba", "pluie", "salon" ou "off".
    #[serde(default = "default_ambient_style")]
    pub ambient_style: String,
    /// Adapte la fréquence de l'écran (ex. 23,98 Hz) au film pendant la lecture (KDE Wayland).
    #[serde(default = "default_true")]
    pub match_refresh: bool,
}

fn default_ambient_style() -> String { "kalimba".into() }
fn default_true() -> bool { true }

impl Default for Config {
    fn default() -> Self {
        Config {
            folders: vec![], find_folders: true, port: 8790, audio: "fr".into(), volume: 80, sub_scale: 1.0, sub_style: 0, fullscreen: true, subs_online: true,
            lan_ip: String::new(), tmdb_key: String::new(), remote_token: String::new(), tidy_mode: "lien".into(), tidy_auto: false, sound_ui: true, sound_ambient: true, ambient_style: default_ambient_style(), match_refresh: true,
        }
    }
}

impl Config {
    pub fn load() -> Self {
        let mut c: Config = load("config.json");
        if c.remote_token.len() < 12 {
            c.remote_token = token();
            c.save();
        }
        c
    }
    pub fn save(&self) {
        save("config.json", self);
    }
}

pub fn load<T: DeserializeOwned + Default>(name: &str) -> T {
    let path = DATA.join(name);
    let Ok(text) = std::fs::read_to_string(&path) else { return T::default() };
    serde_json::from_str(&text).unwrap_or_else(|_| {
        // Fichier abîmé : on le garde de côté au lieu de l'écraser.
        let _ = std::fs::rename(&path, path.with_extension("abime.json"));
        T::default()
    })
}

/// Écriture atomique : jamais de fichier à moitié écrit.
pub fn save<T: Serialize>(name: &str, value: &T) {
    let path = DATA.join(name);
    let tmp = path.with_extension("tmp");
    if let Ok(text) = serde_json::to_string(value) {
        // sync_all : si le PC se coupe net, on retrouve l'ancien fichier ou le nouveau, jamais un vide.
        let written = std::fs::File::create(&tmp).and_then(|mut f| { f.write_all(text.as_bytes())?; f.sync_all() });
        if written.is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Empreinte stable (FNV-1a) pour nommer images et films inconnus.
pub fn hash(s: &str) -> String {
    let h = s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    format!("{h:016x}")
}

/// Jeton imprévisible : RandomState est amorcé par le générateur du système.
fn token() -> String {
    (0..2).map(|i| {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(i);
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
        format!("{:016x}", h.finish())
    }).collect::<String>()[..20].to_string()
}
