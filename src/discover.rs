//! Trouve tout seul les dossiers de films : disques branchés et dossier personnel.
use crate::names::{fold, is_video};
use std::path::{Path, PathBuf};

fn words(name: &str) -> Vec<String> {
    fold(name).to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect()
}

/// « Films », « Films_Organises », « Mes films », « Movies »… mais pas « Filmora ».
fn named_like_films(name: &str) -> bool {
    let w = words(name);
    if w.iter().any(|w| ["xxx", "adulte", "adultes", "adult", "porn", "porno"].contains(&w.as_str())) { return false }
    let first = if w.first().is_some_and(|f| f == "mes" || f == "my") { w.get(1) } else { w.first() };
    first.is_some_and(|f| ["film", "films", "movie", "movies", "cinema"].contains(&f.as_str()))
}

fn dirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return vec![] };
    let mut v: Vec<_> = entries.flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && !e.file_name().to_string_lossy().starts_with(['.', '$', '@']))
        .map(|e| e.path()).collect();
    v.sort();
    v
}

fn direct_video(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|e| e.flatten().any(|e| is_video(&e.path())))
}

fn has_video(dir: &Path, depth: usize) -> bool {
    direct_video(dir) || depth > 0 && dirs(dir).iter().any(|d| has_video(d, depth - 1))
}

fn search(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth == 0 { return }
    for d in dirs(dir) {
        let hit = d.file_name().is_some_and(|n| named_like_films(&n.to_string_lossy()));
        if hit && direct_video(&d) { out.push(d); continue }
        // « Films/Movies » : le dossier le plus précis l'emporte
        let before = out.len();
        search(&d, if hit { 2 } else { depth - 1 }, out);
        if hit && out.len() == before && has_video(&d, 3) { out.push(d) }
    }
}

fn roots() -> Vec<(PathBuf, usize)> {
    let mut r = vec![];
    #[cfg(windows)]
    {
        r.extend(('D'..='Z').map(|c| (PathBuf::from(format!("{c}:\\")), 2)));
        if let Some(h) = std::env::var_os("USERPROFILE") { r.push((h.into(), 2)) }
    }
    #[cfg(not(windows))]
    {
        // /run/media/<utilisateur>/<disque>/<dossier>/<dossier>
        r.extend([("/run/media", 4), ("/media", 4), ("/mnt", 3)].map(|(p, d)| (PathBuf::from(p), d)));
        if let Some(h) = std::env::var_os("HOME") { r.push((h.into(), 2)) }
    }
    r
}

pub fn film_folders() -> Vec<String> { find(&roots()) }

fn find(roots: &[(PathBuf, usize)]) -> Vec<String> {
    let mut out = vec![];
    for (root, depth) in roots { search(root, *depth, &mut out) }
    let mut v: Vec<String> = out.iter().map(|p| p.to_string_lossy().to_string()).collect();
    v.sort();
    v.dedup();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noms() {
        for n in ["Films", "Films_Organises", "movies", "Mes films", "Cinéma", "Film HD"] { assert!(named_like_films(n), "{n}") }
        for n in ["Filmora", "Musique", "Other", "Films XXX", "Mes documents", ""] { assert!(!named_like_films(n), "{n}") }
    }

    #[test]
    fn trouve_les_bons_dossiers() {
        let t = std::env::temp_dir().join(format!("cine-decouverte-{}", std::process::id()));
        for f in ["bat/disque/Movies/Alien (1979)/Alien.mkv", "bat/disque/Films_Organises/A/B/C/x.mkv", "bat/disque/Other/y.mkv",
                  "bat/autre/Films/Films/Movies/z.mkv", "bat/disque2/Films/lisez.txt", "bat/disque2/.cache/Films/a.mkv"] {
            let p = t.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        }
        let got = find(&[(t.clone(), 4)]);
        let want: Vec<String> = ["bat/autre/Films/Films/Movies", "bat/disque/Films_Organises", "bat/disque/Movies"].iter()
            .map(|p| p.split('/').fold(t.clone(), |a, b| a.join(b)).to_string_lossy().to_string()).collect();
        let _ = std::fs::remove_dir_all(&t);
        assert_eq!(got, want);
    }
}
