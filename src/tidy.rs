//! Rangement : propose un nom propre et un dossier, applique, et sait tout annuler.
//! Format suivi : One-Shots/1966 - Titre.mkv, Réalisateurs/Nom/…, Sagas/Nom/…
//! En mode « lien », le fichier d'origine n'est jamais touché : on ajoute seulement un second nom.
use crate::library::{person_key, Catalog, Db};
use crate::names::fold;
use crate::store;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const SIDE: [&str; 8] = ["srt", "ass", "ssa", "sub", "idx", "sup", "vtt", "nfo"];

#[derive(Clone, Debug, PartialEq)]
pub struct Proposal {
    pub film: usize,
    pub from: String,
    /// Destinations possibles, la meilleure d'abord : (étiquette, dossier relatif)
    pub places: Vec<(String, PathBuf)>,
    /// Noms possibles sans extension, le meilleur d'abord
    pub names: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Op {
    pub from: String,
    pub to: String,
    pub link: bool,
    pub size: u64,
}
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Entry {
    pub at: i64,
    pub title: String,
    pub ops: Vec<Op>,
    pub dirs: Vec<String>,
}

fn sub(root: &Path, wanted: &str) -> PathBuf {
    let w = fold(wanted);
    std::fs::read_dir(root).ok().into_iter().flatten().flatten().find(|e| fold(&e.file_name().to_string_lossy()) == w)
        .map_or_else(|| PathBuf::from(wanted), |e| e.file_name().into())
}

/// Le dossier rangé : celui qui contient déjà One-Shots, Réalisateurs ou Sagas.
pub fn root(folders: &[String]) -> Option<PathBuf> {
    let ok = |p: &Path| ["One-Shots", "Réalisateurs", "Sagas"].iter().any(|n| p.join(n).is_dir());
    folders.iter().map(PathBuf::from).flat_map(|p| [p.clone(), p.join("Films rangés")]).find(|p| ok(p))
}

/// Rangé = dans un des quatre dossiers, pas simplement déposé à côté d'eux.
pub fn inside(root: &Path, file: &Path) -> bool {
    let Ok(rel) = file.strip_prefix(root) else { return false };
    let mut parts = rel.iter();
    let first = parts.next().map(|p| fold(&p.to_string_lossy())).unwrap_or_default();
    parts.next().is_some() && ["one shots", "realisateurs", "sagas", "series"].contains(&first.as_str())
}

/// Nom accepté par Windows comme par Linux.
pub fn clean(name: &str) -> String {
    let s: String = name.replace(" : ", " - ").replace(": ", " - ").chars()
        .map(|c| match c { ':' | '/' | '\\' | '|' => '-', '"' => '\'', c => c })
        .filter(|c| !"<>?*".contains(*c) && !c.is_control()).collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    s.trim_matches(['.', ' ']).chars().take(150).collect()
}

/// Films reconnus qui n'ont pas encore de place dans le dossier rangé.
pub fn proposals(c: &Catalog, db: &Db, folders: &[String]) -> Vec<Proposal> {
    let Some(first) = folders.first() else { return vec![] };
    let base = root(folders).unwrap_or_else(|| Path::new(first).join("Films rangés"));
    let (one, dirs, sagas) = (sub(&base, "One-Shots"), sub(&base, "Réalisateurs"), sub(&base, "Sagas"));
    let list = |p: &Path| -> Vec<String> {
        std::fs::read_dir(base.join(p)).ok().into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect()
    };
    let (have_dirs, have_sagas) = (list(&dirs), list(&sagas));
    let settled = store::now() - 12;             // un fichier encore en cours de copie attend son tour
    let mut out: Vec<Proposal> = c.films.iter().enumerate().filter_map(|(i, f)| {
        if !f.known || f.versions.iter().any(|v| v.tidy) || db.leave.contains(&f.id) { return None }
        let v = f.versions.iter().find(|v| db.files.get(&v.path).is_some_and(|r| r.mtime < settled))?;
        if c.offline.iter().any(|o| Path::new(&v.path).starts_with(o)) { return None }
        let mut places = vec![];
        if let Some(s) = &f.saga {
            let name = have_sagas.iter().find(|h| fold(h) == fold(s)).cloned().unwrap_or_else(|| clean(s));
            places.push((format!("Saga {name}"), sagas.join(name)));
        }
        let mut solo = vec![(String::from("Films seuls"), one.clone())];
        if let Some(d) = f.directors.first() {
            let known = have_dirs.iter().find(|h| person_key(h) == person_key(&d.name)).cloned();
            let many = c.directors.iter().any(|g| g.name == d.name && g.films.len() > 1);
            let place = known.clone().unwrap_or_else(|| clean(&d.name));
            solo.insert(if known.is_some() || many { 0 } else { 1 }, (format!("Réalisateur {place}"), dirs.join(place)));
        }
        places.extend(solo);
        let year = f.year.map(|y| format!("{y} - ")).unwrap_or_default();
        let mut names = vec![];
        for t in [&f.title, &f.original] {
            let n = format!("{year}{}", clean(t));
            if !names.contains(&n) { names.push(n) }
        }
        Some(Proposal { film: i, from: v.path.clone(), places, names })
    }).collect();
    out.sort_by_key(|p| std::cmp::Reverse(c.films[p.film].added));
    out
}

/// Sous-titres et fiches qui portent le même nom que le film (« Film.fr.srt »).
fn companions(video: &Path) -> Vec<(PathBuf, String)> {
    let (Some(dir), Some(stem)) = (video.parent(), video.file_stem().map(|s| s.to_string_lossy().to_string())) else { return vec![] };
    let entries: Vec<PathBuf> = std::fs::read_dir(dir).ok().into_iter().flatten().flatten().map(|e| e.path()).collect();
    let alone = entries.iter().filter(|p| crate::names::is_video(p)).count() == 1;
    entries.into_iter().filter_map(|p| {
        let name = p.file_name()?.to_string_lossy().to_string();
        let ext = p.extension()?.to_string_lossy().to_lowercase();
        if SIDE.contains(&ext.as_str()) {
            let tail = name.strip_prefix(&stem).filter(|t| t.starts_with('.')).map(String::from);
            // Seul film du dossier : tous ses sous-titres le suivent.
            return tail.or_else(|| (alone && ext != "nfo").then(|| format!(".{name}"))).map(|t| (p, t));
        }
        (alone && name.eq_ignore_ascii_case("poster.jpg")).then(|| (p.clone(), "/poster.jpg".into()))
    }).collect()
}

/// Les fichiers à créer pour une proposition, sans rien toucher.
pub fn plan(p: &Proposal, place: usize, name: usize, folders: &[String]) -> Option<Vec<(PathBuf, PathBuf)>> {
    let base = root(folders).or_else(|| folders.first().map(|f| Path::new(f).join("Films rangés")))?;
    let from = Path::new(&p.from);
    let (dir, name) = (base.join(&p.places.get(place)?.1), p.names.get(name)?);
    let ext = from.extension()?.to_string_lossy().to_lowercase();
    let extra = companions(from);
    let dir = if extra.is_empty() { dir } else { dir.join(name) };
    let mut out = vec![(from.to_path_buf(), dir.join(format!("{name}.{ext}")))];
    for (src, tail) in extra {
        let to = if let Some(f) = tail.strip_prefix('/') { dir.join(f) } else { dir.join(format!("{name}{tail}")) };
        if !out.iter().any(|(_, t)| *t == to) { out.push((src, to)) }
    }
    Some(out)
}

fn make_dirs(dir: &Path, made: &mut Vec<String>) -> std::io::Result<()> {
    if dir.is_dir() { return Ok(()) }
    if let Some(up) = dir.parent() { make_dirs(up, made)? }
    std::fs::create_dir(dir)?;
    made.push(dir.to_string_lossy().to_string());
    Ok(())
}

/// Applique le plan. À la moindre erreur, tout ce qui venait d'être fait est défait.
pub fn apply(title: &str, files: &[(PathBuf, PathBuf)], link: bool) -> Result<Entry, String> {
    if let Some((_, to)) = files.iter().find(|(_, to)| to.exists()) {
        return Err(format!("« {} » existe déjà", to.file_name().unwrap_or_default().to_string_lossy()));
    }
    let mut e = Entry { at: store::now(), title: title.into(), ..Default::default() };
    for (from, to) in files {
        let step = || -> std::io::Result<u64> {
            let size = std::fs::metadata(from)?.len();
            make_dirs(to.parent().unwrap_or(to), &mut e.dirs)?;
            if link { std::fs::hard_link(from, to)? } else { std::fs::rename(from, to)? }
            Ok(size)
        }();
        match step {
            Ok(size) => e.ops.push(Op { from: from.to_string_lossy().into(), to: to.to_string_lossy().into(), link, size }),
            Err(err) => {
                let _ = revert(&e);
                return Err(if link { format!("Lien impossible sur ce disque ({err})") } else { format!("Déplacement impossible ({err})") });
            }
        }
    }
    Ok(e)
}

/// Annule un rangement. Un lien n'est retiré que si l'original est toujours là, intact.
pub fn revert(e: &Entry) -> Result<(), String> {
    let mut kept = 0;
    for op in e.ops.iter().rev() {
        let (from, to) = (Path::new(&op.from), Path::new(&op.to));
        let done = if op.link {
            let same = |p: &Path| std::fs::metadata(p).is_ok_and(|m| m.len() == op.size);
            same(from) && same(to) && std::fs::remove_file(to).is_ok()
        } else {
            !from.exists() && from.parent().is_some_and(Path::is_dir) && std::fs::rename(to, from).is_ok()
        };
        if !done && to.exists() { kept += 1 }
    }
    for d in e.dirs.iter().rev() {
        let _ = std::fs::remove_dir(d);          // ne retire que les dossiers vides
    }
    if kept == 0 { Ok(()) } else { Err(format!("{kept} fichier(s) laissé(s) en place : l'original a changé")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cine-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("arrivee")).unwrap();
        std::fs::create_dir_all(d.join("range/One-Shots")).unwrap();
        for (f, t) in [("Hero.2002.mkv", "film"), ("Hero.2002.fr.srt", "st"), ("poster.jpg", "img")] {
            std::fs::write(d.join("arrivee").join(f), t).unwrap();
        }
        d
    }
    fn proposal(d: &Path) -> Proposal {
        Proposal { film: 0, from: d.join("arrivee/Hero.2002.mkv").to_string_lossy().into(),
            places: vec![("Réalisateur".into(), PathBuf::from("Réalisateurs/Zhang Yimou"))], names: vec!["2002 - Hero".into()] }
    }

    #[test]
    fn range_puis_annule() {
        for link in [true, false] {
            let d = sandbox(if link { "lien" } else { "move" });
            let files = plan(&proposal(&d), 0, 0, &[d.join("range").to_string_lossy().into()]).unwrap();
            assert_eq!(files.len(), 3);
            let e = apply("Hero", &files, link).unwrap();
            let dir = d.join("range/Réalisateurs/Zhang Yimou/2002 - Hero");
            assert!(dir.join("2002 - Hero.mkv").exists() && dir.join("2002 - Hero.fr.srt").exists() && dir.join("poster.jpg").exists());
            assert_eq!(d.join("arrivee/Hero.2002.mkv").exists(), link);
            assert!(apply("Hero", &files, link).is_err());        // jamais d'écrasement
            revert(&e).unwrap();
            assert!(d.join("arrivee/Hero.2002.mkv").exists() && d.join("arrivee/poster.jpg").exists());
            assert!(!d.join("range/Réalisateurs").exists());
            std::fs::remove_dir_all(&d).unwrap();
        }
    }

    #[test]
    fn lien_garde_si_original_disparu() {
        let d = sandbox("garde");
        let files = plan(&proposal(&d), 0, 0, &[d.join("range").to_string_lossy().into()]).unwrap();
        let e = apply("Hero", &files, true).unwrap();
        std::fs::remove_file(d.join("arrivee/Hero.2002.mkv")).unwrap();
        assert!(revert(&e).is_err());
        assert!(d.join("range/Réalisateurs/Zhang Yimou/2002 - Hero/2002 - Hero.mkv").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn depose_a_cote_nest_pas_range() {
        let r = Path::new("/films");
        assert!(inside(r, Path::new("/films/Réalisateurs/X/1970 - A.mkv")) && inside(r, Path::new("/films/One-Shots/A.mkv")));
        assert!(!inside(r, Path::new("/films/A.mkv")) && !inside(r, Path::new("/films/arrivee/A.mkv")) && !inside(r, Path::new("/autre/Sagas/A.mkv")));
    }

    #[test]
    fn noms_acceptes_partout() {
        assert_eq!(clean("Dune: Part Two"), "Dune - Part Two");
        assert_eq!(clean("Qui a peur ? 1/2 \"oui\"."), "Qui a peur 1-2 'oui'");
    }
}
