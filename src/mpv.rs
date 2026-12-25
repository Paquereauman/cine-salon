//! mpv : lancement du processus et canal JSON.
//! Deux connexions : l'une ne fait qu'écouter, l'autre envoie une commande et lit sa réponse
//! (sous Windows, un même canal ne sait pas lire et écrire en même temps).
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

#[cfg(windows)]
type Conn = std::fs::File;
#[cfg(unix)]
type Conn = std::os::unix::net::UnixStream;

fn connect(path: &str) -> std::io::Result<Conn> {
    #[cfg(windows)]
    return std::fs::OpenOptions::new().read(true).write(true).open(path);
    #[cfg(unix)]
    return Conn::connect(path);
}

pub fn find() -> Option<PathBuf> {
    let exe = if cfg!(windows) { "mpv.exe" } else { "mpv" };
    let mut places: Vec<PathBuf> = vec![];
    if cfg!(windows) {
        if let Some(h) = std::env::var_os("USERPROFILE") { places.push(PathBuf::from(h).join("scoop/apps/mpv/current/mpv.exe")) }
        places.extend(["C:/Program Files/mpv/mpv.exe", "C:/Program Files/MPV Player/mpv.exe"].map(PathBuf::from));
    }
    if let Some(p) = std::env::var_os("PATH") { places.extend(std::env::split_paths(&p).map(|d| d.join(exe))) }
    places.into_iter().find(|p| p.is_file())
}

/// Première ligne de `mpv --version`.
pub fn version() -> Option<String> {
    let mut c = Command::new(find()?);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // sans fenêtre noire
    let out = c.arg("--version").stdin(Stdio::null()).output().ok()?;
    String::from_utf8_lossy(&out.stdout).lines().next().map(String::from)
}

/// La version Flatpak de mpv embarque ses propres codecs : secours quand celle du système échoue.
pub fn flatpak() -> bool {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    cfg!(target_os = "linux") && [PathBuf::from("/var/lib/flatpak"), home.join(".local/share/flatpak")].iter().any(|d| d.join("app/io.mpv.Mpv/current").exists())
}

/// Son d'un extrait du film (mono, 16 bits), voie centrale seule si demandé : c'est là que sont les voix d'un film 5.1.
pub fn hear(file: &std::path::Path, at: f64, length: f64, center: bool, rate: usize) -> Option<Vec<i16>> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let dir = crate::store::DATA.join("sous-titres");
    std::fs::create_dir_all(&dir).ok()?;
    let out = dir.join(format!("extrait-{}-{}.pcm", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
    let exe = find();
    let mut start: Vec<std::ffi::OsString> = vec![];
    // le film en cours passe avant : disque et processeur au repos seulement
    if cfg!(target_os = "linux") && std::path::Path::new("/usr/bin/ionice").is_file() { start.extend(["/usr/bin/ionice", "-c3", "nice", "-n15"].map(Into::into)) }
    match exe {
        Some(e) => start.push(e.into()),
        None if flatpak() => {
            start.extend(["flatpak", "run", "--die-with-parent", "--filesystem=host:ro"].map(Into::into));
            start.push(format!("--filesystem={}", crate::store::DATA.display()).into());
            start.push("io.mpv.Mpv".into());
        }
        None => return None,
    }
    let mut c = Command::new(&start[0]);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_4000); // sans fenêtre noire, priorité basse
    c.args(&start[1..]).args(["--no-config", "--no-terminal", "--vid=no", "--sid=no", "--sub-auto=no", "--audio-file-auto=no", "--load-scripts=no", "--ytdl=no",
        "--hr-seek=yes", "--cache=no", "--demuxer-max-bytes=16MiB", "--audio-channels=mono", "--audio-format=s16", "--gapless-audio=yes", "--ao=pcm", "--ao-pcm-waveheader=no"])
        .arg(format!("--audio-samplerate={rate}")).arg(format!("--start={at:.3}")).arg(format!("--length={length}"));
    if center { c.arg("--af=lavfi=[pan=mono|c0=FC]"); }
    let mut named = std::ffi::OsString::from("--ao-pcm-file=");
    named.push(&out);
    let mut child = c.arg(named).arg("--").arg(file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()?;
    let limit = Instant::now() + Duration::from_secs(90);
    while child.try_wait().ok()?.is_none() {
        if Instant::now() > limit { let _ = child.kill(); let _ = child.wait(); break }
        std::thread::sleep(Duration::from_millis(50));
    }
    let b = std::fs::read(&out).ok();
    let _ = std::fs::remove_file(&out);
    Some(b?.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect())
}

pub struct Mpv {
    pub child: Child,
    rpc: BufReader<Conn>,
    id: u64,
    path: String,
}

impl Mpv {
    /// Lance mpv ; `on_event` reçoit chaque événement depuis un fil à part.
    pub fn start(boxed: bool, args: &[String], file: &str, watch: &[&str], on_event: impl Fn(Value) + Send + 'static) -> Result<Mpv, String> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let name = format!("cine-salon-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
        let path = if cfg!(windows) { format!(r"\\.\pipe\{name}") } else {
            // un chemin que le bac à sable de Flatpak voit aussi
            let dir = if boxed { crate::store::DATA.to_string_lossy().into_owned() } else { std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into()) };
            format!("{dir}/{name}")
        };
        let mut command = if boxed {
            let mut c = Command::new("flatpak");
            c.args(["run", "--die-with-parent", "--filesystem=host:ro"]).arg(format!("--filesystem={}", crate::store::DATA.display())).arg("io.mpv.Mpv");
            c
        } else { Command::new(find().ok_or("mpv n'est pas installé")?) };
        let mut child = command.arg(format!("--input-ipc-server={path}")).args(args).arg("--").arg(file)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| format!("mpv ne démarre pas : {e}"))?;
        let limit = Instant::now() + Duration::from_secs(20);
        let mut open = || loop {
            match connect(&path) {
                Ok(c) => return Ok(c),
                Err(_) if child.try_wait().ok().flatten().is_some() => return Err("Ce fichier ne peut pas être lu".to_string()),
                Err(e) if Instant::now() > limit => { let _ = child.kill(); let _ = child.wait(); return Err(format!("mpv ne répond pas : {e}")) }
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        };
        let (events, rpc) = (open()?, open()?);
        let mut m = Mpv { child, rpc: BufReader::new(rpc), id: 0, path }; // à partir d'ici, une erreur arrête aussi mpv
        let mut events = events;
        let mut asks = String::new();
        for (i, p) in watch.iter().enumerate() { asks += &format!("{}\n", json!({"command": ["observe_property", i + 1, p]})) }
        events.write_all(asks.as_bytes()).map_err(|e| e.to_string())?;
        std::thread::spawn(move || {
            for line in BufReader::new(events).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str::<Value>(&line) { if v.get("event").is_some() { on_event(v) } }
            }
            on_event(json!({"event": "gone"}));
        });
        m.call(json!(["disable_event", "all"]));
        Ok(m)
    }

    /// Envoie une commande sans attendre. Le prochain `call` jette sa réponse : à réserver aux courtes séries.
    pub fn send(&mut self, command: Value) {
        self.id += 1;
        let _ = self.rpc.get_ref().write_all(format!("{}\n", json!({"command": command, "request_id": self.id})).as_bytes());
    }

    /// Envoie une commande et attend sa réponse. `None` si mpv l'a refusée ou s'est fermé.
    pub fn call(&mut self, command: Value) -> Option<Value> {
        self.id += 1;
        let line = format!("{}\n", json!({"command": command, "request_id": self.id}));
        self.rpc.get_ref().write_all(line.as_bytes()).ok()?;
        let mut buf = String::new();
        loop {
            buf.clear();
            if self.rpc.read_line(&mut buf).ok()? == 0 { return None }
            let Ok(v) = serde_json::from_str::<Value>(&buf) else { continue };
            if v["request_id"] == self.id && v.get("error").is_some() {
                return (v["error"] == "success").then(|| v["data"].clone());
            }
        }
    }

    /// Attend la fin du processus, le tue s'il traîne.
    pub fn finish(&mut self) -> Option<i32> {
        let limit = Instant::now() + Duration::from_secs(5);
        let code = loop {
            match self.child.try_wait() {
                Ok(Some(s)) => break s.code().or(Some(-1)), // -1 : tué par un signal, donc planté
                Ok(None) if Instant::now() < limit => std::thread::sleep(Duration::from_millis(30)),
                _ => { let _ = self.child.kill(); let _ = self.child.wait(); break None }
            }
        };
        if cfg!(unix) { let _ = std::fs::remove_file(&self.path); }
        code
    }
}

/// Aucun mpv ne doit survivre à la lecture, même après une erreur.
impl Drop for Mpv {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) { let _ = self.child.kill(); let _ = self.child.wait(); }
    }
}
