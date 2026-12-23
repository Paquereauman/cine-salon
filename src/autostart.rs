//! Lancement de Ciné Salon à l'ouverture de la session.
use std::sync::{LazyLock, atomic::{AtomicBool, Ordering}};

const NAME: &str = "cine-salon";
// L'état vient du système, pas de nos réglages : il reste juste si l'utilisateur le change ailleurs.
static ON: LazyLock<AtomicBool> = LazyLock::new(|| AtomicBool::new(sys::enabled(NAME)));

pub fn enabled() -> bool { ON.load(Ordering::Relaxed) }

/// Renvoie faux si le système a refusé.
pub fn set(on: bool) -> bool {
    let done = sys::set(NAME, on, &crate::update::EXE.to_string_lossy());
    ON.store(sys::enabled(NAME), Ordering::Relaxed);
    done && enabled() == on
}

#[cfg(windows)]
mod sys {
    use std::os::windows::process::CommandExt;
    const RUN: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

    fn reg(args: &[&str]) -> bool {
        const NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("reg").args(args).creation_flags(NO_WINDOW).output().is_ok_and(|o| o.status.success())
    }
    pub fn enabled(name: &str) -> bool { reg(&["query", RUN, "/v", name]) }
    pub fn set(name: &str, on: bool, exe: &str) -> bool {
        if on { reg(&["add", RUN, "/v", name, "/t", "REG_SZ", "/d", &format!("\"{exe}\""), "/f"]) }
        else { !enabled(name) || reg(&["delete", RUN, "/v", name, "/f"]) }
    }
}

#[cfg(not(windows))]
mod sys {
    use std::path::PathBuf;

    fn file(name: &str) -> PathBuf {
        let config = std::env::var_os("XDG_CONFIG_HOME").filter(|d| !d.is_empty()).map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"));
        config.join("autostart").join(format!("{name}.desktop"))
    }
    pub fn enabled(name: &str) -> bool { file(name).exists() }
    pub fn set(name: &str, on: bool, exe: &str) -> bool {
        let f = file(name);
        if !on { return !f.exists() || std::fs::remove_file(f).is_ok() }
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        std::fs::write(f, format!("[Desktop Entry]\nType=Application\nName=Ciné Salon\nExec=\"{exe}\"\nIcon=cine-salon\nStartupWMClass=cine-salon\nTerminal=false\n")).is_ok()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn active_puis_retire() {
        let name = "cine-salon-essai";
        assert!(super::sys::set(name, true, "C:/un dossier/cine-salon.exe") && super::sys::enabled(name));
        #[cfg(windows)]
        {
            let o = std::process::Command::new("reg").args(["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", "/v", name]).output().unwrap();
            assert!(String::from_utf8_lossy(&o.stdout).contains("\"C:/un dossier/cine-salon.exe\""));
        }
        assert!(super::sys::set(name, false, "") && !super::sys::enabled(name));
        assert!(super::sys::set(name, false, ""));
    }
}
