//! Bibliothèque : parcours des dossiers, fusion des doublons, sagas, réalisateurs, recommandations.
use crate::meta::{Fiche, Person};
use crate::names::{self, fold};
use crate::store::{hash, now};
use crate::tidy;
use regex_lite::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct FileRec {
    pub title: String,
    pub year: Option<i32>,
    pub director: Option<String>,
    pub saga: Option<String>,
    pub quality: Vec<String>,
    pub size: u64,
    pub mtime: i64,
    pub added: i64,
    pub root: String,
    pub poster: Option<String>,
}

impl FileRec {
    /// Une fiche par titre + année + saga : deux copies d'un film partagent la même.
    pub fn key(&self) -> String {
        format!("{}|{}|{}", fold(&self.title), self.year.map(|y| y.to_string()).unwrap_or_default(), fold(self.saga.as_deref().unwrap_or("")))
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Db {
    pub files: BTreeMap<String, FileRec>,
    pub fiches: HashMap<String, Fiche>,
    /// Films choisis à la main par l'utilisateur
    pub fixes: HashMap<String, String>,
    /// Films que l'utilisateur ne veut pas ranger
    pub leave: HashSet<String>,
    /// Photos des réalisateurs trouvées en ligne (vide = cherchée, introuvable)
    pub photos: HashMap<String, String>,
    /// Sources déjà essayées pour les photos : une nouvelle version relance les introuvables
    pub photos_v: u32,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Progress {
    pub seen: Option<i64>,
    pub pos: f64,
    pub at: i64,
    pub duration: f64,
    pub aid: Option<i64>,
    pub sid: Option<i64>,
}
pub type States = HashMap<String, Progress>;

#[derive(Clone)]
pub struct Version {
    pub path: String,
    pub size: u64,
    pub quality: Vec<String>,
    pub tidy: bool,
}

#[derive(Clone, Default)]
pub struct Film {
    pub id: String,
    pub title: String,
    pub original: String,
    pub year: Option<i32>,
    pub sort: String,
    pub letter: char,
    pub saga: Option<String>,
    pub directors: Vec<Person>,
    pub genres: Vec<String>,
    pub cast: Vec<String>,
    pub rating: Option<f32>,
    pub runtime: Option<u32>,
    pub plot: String,
    pub poster: Option<PathBuf>,
    pub backdrop: Option<PathBuf>,
    pub added: i64,
    pub known: bool,
    pub versions: Vec<Version>,
    pub state: Progress,
    names: Vec<(bool, String)>,
    title_fr: Option<String>,
    hint_saga: Option<String>,
    hint_director: Option<String>,
}

/// Saga ou réalisateur, avec ses films (positions dans `films`).
#[derive(Clone, Default)]
pub struct Group {
    pub name: String,
    pub sort: String,
    pub photo: Option<String>,
    /// Affiche d'un de ses films, montrée faute de photo
    pub art: Option<PathBuf>,
    pub films: Vec<usize>,
}

#[derive(Default)]
pub struct Catalog {
    pub films: Vec<Film>,
    pub sagas: Vec<Group>,
    pub directors: Vec<Group>,
    pub recos: Vec<(usize, String)>,
    pub inbox: Vec<tidy::Proposal>,
    pub offline: Vec<String>,
}
impl Catalog {
    pub fn find(&self, id: &str) -> Option<usize> {
        self.films.iter().position(|f| f.id == id)
    }
}

// ---------- parcours des dossiers ----------
pub fn walk(root: &Path) -> BTreeMap<String, FileRec> {
    let mut found = BTreeMap::new();
    walk_dir(root, root, 0, &mut found);
    found
}

fn walk_dir(root: &Path, dir: &Path, depth: usize, found: &mut BTreeMap<String, FileRec>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let (mut images, mut films) = (HashMap::new(), vec![]);
    for e in entries.flatten() {
        let (path, name) = (e.path(), e.file_name().to_string_lossy().to_string());
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() {
            if !name.starts_with(['.', '$', '@']) && depth < 8 { walk_dir(root, &path, depth + 1, found) }
            continue;
        }
        let low = name.to_lowercase();
        if low.ends_with(".jpg") || low.ends_with(".png") {
            images.insert(low, path.to_string_lossy().to_string());
        } else if names::is_video(&path) {
            let Ok(md) = std::fs::metadata(&path) else { continue };   // suit les liens symboliques
            let Some(p) = path.strip_prefix(root).ok().and_then(|rel| names::parse(rel, Some(md.len()))) else { continue };
            let mtime = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
            films.push((path.to_string_lossy().to_string(), FileRec {
                title: p.title, year: p.year, director: p.director, saga: p.saga, quality: p.quality,
                size: md.len(), mtime, added: 0, root: root.to_string_lossy().to_string(), poster: None,
            }));
        }
    }
    if let [(path, rec)] = &mut films[..] {      // affiche rangée à côté du film
        let stem = Path::new(path).file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
        rec.poster = [format!("{stem}-poster.jpg"), "poster.jpg".into(), "folder.jpg".into(), "cover.jpg".into(), format!("{stem}.jpg")]
            .iter().find_map(|n| images.get(n).cloned());
    }
    found.extend(films);
}

// ---------- construction du catalogue ----------
/// « Zhang Yimou » et « Yimou Zhang » sont la même personne.
pub fn person_key(name: &str) -> String {
    let f = fold(name);
    let mut w: Vec<&str> = f.split(' ').collect();
    w.sort_unstable();
    w.join(" ")
}

static SEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r":| - ").unwrap());
static PART: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(part|chapter|episode|vol(ume)?)\b.*$").unwrap());
static NUM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\s,]+(\d{1,2}|I{1,3}|IV|VI{0,3}|IX|X)$").unwrap());

/// « The Godfather Part II » → « the godfather » ; « Dune: Part Two » → « dune ».
fn saga_base(name: &str) -> String {
    let base = SEP.split(name).next().unwrap_or("");
    let base = PART.replace(base, "").trim().to_string();
    fold(&NUM.replace(&base, ""))
}

/// Le plus beau titre : celui déjà rangé, puis le titre français, puis le nom de fichier le plus soigné.
fn best_title(names: &[(bool, String)], title_fr: Option<&str>, original: &str) -> String {
    let score = |n: &str| {
        let caps = n.chars().skip(1).filter(|c| c.is_uppercase()).count() * 1000 / n.chars().count().max(1);
        (fold(n) != fold(original), n.chars().any(|c| !c.is_ascii() || c == '\'' || c == ','), -(caps as i64))
    };
    let best = |tidy: bool| names.iter().filter(|(t, _)| *t || !tidy).map(|(_, n)| n.as_str()).max_by_key(|n| score(n));
    let t = best(true).or(title_fr).or_else(|| best(false)).unwrap_or(original);
    let t = t.strip_suffix(" 1").filter(|r| !r.ends_with(|c: char| c.is_ascii_digit())).unwrap_or(t);
    let mut c = t.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn resolution(q: &[String]) -> i32 {
    q.iter().map(|q| match q.as_str() { "4K" => 3, "1080p" => 2, "720p" => 1, _ => 0 }).max().unwrap_or(0)
}

pub fn build(db: &Db, states: &States, folders: &[String], offline: Vec<String>) -> Catalog {
    let tidy_root = tidy::root(folders);
    let mut films: Vec<Film> = vec![];
    let mut index: HashMap<String, usize> = HashMap::new();
    for (path, f) in &db.files {
        let empty = Fiche::default();
        let fiche = db.fiches.get(&f.key()).unwrap_or(&empty);
        let id = fiche.imdb.clone().unwrap_or_else(|| format!("f{}", hash(&format!("{}{:?}", fold(&f.title), f.year))));
        let i = *index.entry(id.clone()).or_insert_with(|| {
            films.push(Film {
                original: if fiche.name.is_empty() { f.title.clone() } else { fiche.name.clone() },
                year: fiche.year, saga: fiche.saga.clone(), directors: fiche.directors.clone(), genres: fiche.genres.clone(),
                cast: fiche.cast.clone(), rating: fiche.rating, runtime: fiche.runtime, plot: fiche.plot.clone(),
                poster: fiche.poster.as_deref().map(crate::store::img_path), backdrop: fiche.backdrop.as_deref().map(crate::store::img_path),
                known: fiche.imdb.is_some(), state: states.get(&id).cloned().unwrap_or_default(), title_fr: fiche.title_fr.clone(),
                id, ..Default::default()
            });
            films.len() - 1
        });
        let film = &mut films[i];
        let tidy = tidy_root.as_ref().is_some_and(|r| tidy::inside(r, Path::new(path)));
        let v = Version { path: path.clone(), size: f.size, quality: f.quality.clone(), tidy };
        // Même taille au bit près : c'est le même fichier sous deux noms, on garde le nom rangé.
        match film.versions.iter_mut().find(|o| o.size == f.size) {
            Some(o) => {
                let mut quality = if o.quality.len() >= v.quality.len() { o.quality.clone() } else { v.quality.clone() };
                if tidy && !o.tidy { *o = v }
                std::mem::swap(&mut o.quality, &mut quality);
            }
            None => film.versions.push(v),
        }
        if f.year.is_some() && (tidy || !film.names.iter().any(|n| n.0)) { film.year = f.year }   // l'année de tes fichiers fait foi
        film.names.push((tidy, f.title.clone()));
        film.hint_saga = film.hint_saga.take().or(f.saga.clone());
        film.hint_director = film.hint_director.take().or(f.director.clone());
        film.added = film.added.max(f.added);
        if film.poster.is_none() { film.poster = f.poster.as_ref().map(PathBuf::from) }
    }
    for f in &mut films {
        f.versions.sort_by_key(|v| (-resolution(&v.quality), std::cmp::Reverse(v.size)));
        f.title = best_title(&f.names, f.title_fr.as_deref(), &f.original);
        f.sort = names::sort_key(&f.title);
        f.letter = names::letter(&f.title);
        if f.directors.is_empty() { f.directors.extend(f.hint_director.clone().map(|name| Person { name, photo: None })) }
    }
    films.sort_by(|a, b| (a.letter != '#', &a.sort, a.year).cmp(&(b.letter != '#', &b.sort, b.year)));
    let sagas = group_sagas(&mut films);
    let directors = group_directors(&mut films, &db.photos);
    let recos = recommend(&films, &sagas);
    let mut c = Catalog { films, sagas, directors, recos, inbox: vec![], offline };
    c.inbox = tidy::proposals(&c, db, folders);
    c
}

fn most_common<'a>(it: impl Iterator<Item = &'a String>) -> Option<String> {
    let mut n: BTreeMap<&String, usize> = BTreeMap::new();
    it.for_each(|s| *n.entry(s).or_default() += 1);
    n.into_iter().max_by_key(|(_, c)| *c).map(|(s, _)| s.clone())
}

/// Regroupe par dossier, par saga officielle et par début de titre.
fn group_sagas(films: &mut [Film]) -> Vec<Group> {
    let mut keys: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, f) in films.iter().enumerate() {
        if let Some(s) = &f.saga { keys.entry(format!("n{}", fold(s))).or_default().push(i) }
        if let Some(s) = &f.hint_saga { keys.entry(format!("n{}", fold(s))).or_default().push(i) }
        let base = saga_base(&f.original);
        if base.len() > 2 { keys.entry(format!("b{base}")).or_default().push(i) }
    }
    let mut parent: Vec<usize> = (0..films.len()).collect();
    fn top(p: &[usize], mut i: usize) -> usize { while p[i] != i { i = p[i] } i }
    for (k, ids) in &keys {
        // Même début de titre : il faut une vraie suite, pas un remake.
        if k.starts_with('b') && ids.iter().map(|i| fold(&films[*i].original)).collect::<HashSet<_>>().len() < 2 { continue }
        for w in ids.windows(2) {
            let (a, b) = (top(&parent, w[0]), top(&parent, w[1]));
            parent[b] = a;
        }
    }
    let mut members: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    (0..films.len()).for_each(|i| members.entry(top(&parent, i)).or_default().push(i));
    let mut out = vec![];
    for ids in members.into_values() {
        let name = most_common(ids.iter().filter_map(|i| films[*i].hint_saga.as_ref()))
            .or_else(|| most_common(ids.iter().filter_map(|i| films[*i].saga.as_ref())))
            .unwrap_or_else(|| {
                let short = ids.iter().map(|i| films[*i].title.as_str()).min_by_key(|t| t.len()).unwrap_or("");
                PART.replace(SEP.split(short).next().unwrap_or(short), "").trim().to_string()
            });
        let many = ids.len() > 1;
        ids.iter().for_each(|i| films[*i].saga = many.then(|| name.clone()));
        if many {
            let mut ids = ids;
            ids.sort_by_key(|i| films[*i].year);
            out.push(Group { sort: names::sort_key(&name), name, photo: None, art: None, films: ids });
        }
    }
    out.sort_by(|a, b| a.sort.cmp(&b.sort));
    out
}

/// Photos déposées par l'utilisateur : « Louis Clichy.jpg » dans le dossier photos-realisateurs. Elles passent avant les autres.
fn own_photos() -> HashMap<String, String> {
    let Ok(dir) = std::fs::read_dir(crate::store::DATA.join("photos-realisateurs")) else { return HashMap::new() };
    dir.flatten().map(|e| e.path()).filter(|p| p.extension().and_then(|e| e.to_str())
        .is_some_and(|e| ["jpg", "jpeg", "png", "webp"].contains(&e.to_lowercase().as_str())))
        .filter_map(|p| Some((person_key(p.file_stem()?.to_str()?), p.to_str()?.to_string()))).collect()
}

fn group_directors(films: &mut [Film], found: &HashMap<String, String>) -> Vec<Group> {
    let mut names: HashMap<String, BTreeMap<String, usize>> = HashMap::new();
    let mut photos: HashMap<String, String> = HashMap::new();
    for f in films.iter() {
        for p in &f.directors {
            let k = person_key(&p.name);
            if let Some(ph) = &p.photo { photos.entry(k.clone()).or_insert_with(|| ph.clone()); }
            *names.entry(k).or_default().entry(p.name.clone()).or_default() += 1;
        }
        if let Some(d) = &f.hint_director {      // l'orthographe de tes dossiers l'emporte
            *names.entry(person_key(d)).or_default().entry(d.clone()).or_default() += 100;
        }
    }
    let mine = own_photos();
    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    for (i, f) in films.iter_mut().enumerate() {
        let mut keys: Vec<String> = f.directors.iter().map(|p| person_key(&p.name)).collect();
        keys.dedup();
        f.directors = keys.into_iter().map(|k| {
            let name = names[&k].iter().max_by_key(|(_, n)| **n).map(|(s, _)| s.clone()).unwrap_or_default();
            let photo = mine.get(&k).or_else(|| photos.get(&k)).or_else(|| found.get(&k).filter(|p| !p.is_empty())).cloned();
            groups.entry(k).or_insert_with(|| Group { sort: fold(&name), name: name.clone(), photo: photo.clone(), art: None, films: vec![] }).films.push(i);
            Person { name, photo }
        }).collect();
    }
    let mut out: Vec<Group> = groups.into_values().collect();
    for g in &mut out {
        g.films.sort_by_key(|i| films[*i].year);
        g.art = g.films.iter().find_map(|i| films[*i].poster.clone());
    }
    out.sort_by(|a, b| a.sort.cmp(&b.sort));
    out
}

// ---------- recommandations ----------
fn recommend(films: &[Film], sagas: &[Group]) -> Vec<(usize, String)> {
    let started = |f: &Film| f.state.seen.is_some() || f.state.pos > 0.0;
    let mut tasted: Vec<&Film> = films.iter().filter(|f| started(f)).collect();
    tasted.sort_by_key(|f| f.state.at.max(f.state.seen.unwrap_or(0)));
    let (mut liked_dirs, mut genres): (HashMap<&str, &str>, HashMap<&str, usize>) = Default::default();
    for f in &tasted {
        f.directors.iter().for_each(|p| { liked_dirs.insert(&p.name, &f.title); });
        f.genres.iter().for_each(|g| *genres.entry(g).or_default() += 1);
    }
    let total = genres.values().sum::<usize>().max(1) as f32;
    let mut next = HashMap::new();               // prochain épisode d'une saga commencée
    for s in sagas {
        if s.films.iter().any(|i| films[*i].state.seen.is_some()) {
            if let Some(i) = s.films.iter().find(|i| films[**i].state.seen.is_none()) { next.insert(*i, &s.name); }
        }
    }
    let day = now() / 86400;                     // la sélection tourne chaque jour
    let mut out: Vec<(f32, usize, String)> = films.iter().enumerate().filter(|(_, f)| !started(f)).map(|(i, f)| {
        let dice = (u64::from_str_radix(&hash(&format!("{day}{}", f.id)), 16).unwrap_or(0) % 1000) as f32 / 1000.0;
        let (mut score, mut why) = (f.rating.unwrap_or(6.0) / 3.0 + dice * 1.2, String::new());
        if let Some(g) = f.genres.iter().filter(|g| genres.contains_key(g.as_str())).max_by_key(|g| genres[g.as_str()]) {
            score += (6.0 * f.genres.iter().filter_map(|g| genres.get(g.as_str())).sum::<usize>() as f32 / total).min(2.0);
            why = format!("Tu regardes souvent : {}", g.to_lowercase());
        }
        if let Some(t) = f.directors.iter().find_map(|p| liked_dirs.get(p.name.as_str())) {
            score += 2.0;
            why = format!("Du même réalisateur que « {t} »");
        }
        if let Some(s) = next.get(&i) {
            score += 4.0;
            why = format!("La suite de ta saga {s}");
        }
        if let (true, Some(r)) = (why.is_empty(), f.rating.filter(|r| *r >= 8.0)) {
            why = format!("Très bien noté : {}/10", format!("{r:.1}").replace('.', ","));
        }
        (score, i, why)
    }).collect();
    out.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut per_dir: HashMap<&str, usize> = HashMap::new();
    out.into_iter().filter(|(_, i, _)| {         // pas plus de 3 films d'un même réalisateur
        let n = per_dir.entry(films[*i].directors.first().map_or(films[*i].id.as_str(), |p| p.name.as_str())).or_default();
        *n += 1;
        *n <= 3
    }).map(|(_, i, w)| (i, w)).take(20).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(title: &str, year: i32, size: u64) -> FileRec {
        FileRec { title: title.into(), year: Some(year), size, ..Default::default() }
    }
    fn fiche(id: &str, name: &str, dir: &str) -> Fiche {
        Fiche { imdb: Some(id.into()), name: name.into(), directors: vec![Person { name: dir.into(), photo: None }], rating: Some(8.5), ..Default::default() }
    }

    #[test]
    fn regroupe_sagas_realisateurs_et_doublons() {
        let mut db = Db::default();
        for (p, r, f) in [
            ("a/Dune.mkv", rec("Dune", 2021, 1), fiche("tt1", "Dune", "Denis Villeneuve")),
            ("a/Dune2.mkv", rec("Dune Part Two", 2024, 2), fiche("tt2", "Dune: Part Two", "Denis Villeneuve")),
            ("a/Hero.mkv", rec("Hero", 2002, 3), fiche("tt3", "Hero", "Yimou Zhang")),
            ("b/Hero.mkv", rec("Hero", 2002, 3), fiche("tt3", "Hero", "Yimou Zhang")),
            ("b/Vivre.mkv", rec("Vivre!", 1994, 4), fiche("tt4", "To Live", "Zhang Yimou")),
        ] {
            db.fiches.insert(r.key(), f);
            db.files.insert(p.into(), r);
        }
        let mut st = States::new();
        st.insert("tt1".into(), Progress { seen: Some(5), ..Default::default() });
        let c = build(&db, &st, &["a".into(), "b".into()], vec![]);
        assert_eq!(c.films.len(), 4);
        assert_eq!(c.films[c.find("tt3").unwrap()].versions.len(), 1);
        assert_eq!(c.sagas.len(), 1);
        assert_eq!(c.sagas[0].films.len(), 2);
        assert_eq!(c.directors.len(), 2);
        assert_eq!(c.films[c.recos[0].0].id, "tt2");
        assert!(c.recos[0].1.starts_with("La suite de ta saga"));
    }

    #[test]
    fn titres() {
        assert_eq!(saga_base("The Godfather Part II"), "the godfather");
        assert_eq!(saga_base("Dune: Part Two"), "dune");
        assert_eq!(best_title(&[(false, "l'ange exterminateur".into())], None, "The Exterminating Angel"), "L'ange exterminateur");
        assert_eq!(best_title(&[(false, "Schindlers List".into()), (true, "La Liste de Schindler".into())], None, "Schindler's List"), "La Liste de Schindler");
    }
}
