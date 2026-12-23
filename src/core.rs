//! Le cœur partagé : réglages, bibliothèque, lecteur. L'écran, la manette et le téléphone s'y branchent.
use crate::library::{self, Catalog, Db, FileRec, Progress, States};
use crate::meta::{Fiche, Meta, MetaError};
use crate::player::{Player, Report, Request};
use crate::store::{self, now, Config};
use crate::{names, tidy};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub enum Job {
    /// Relire les dossiers ; `true` = retenter aussi les films inconnus
    Scan(bool),
    /// Chercher les dossiers de films sur les disques
    Find,
    Rebuild,
    /// (film, fiche choisie à la main)
    Fix(String, String),
    /// (film, destination choisie, nom choisi)
    Tidy(String, usize, usize),
    TidyAll,
    Leave(String),
    Undo,
    /// Photos de réalisateurs trouvées : (clé de la personne, fichier)
    Photos(Vec<(String, String)>),
}

pub enum Ui {
    Press(String, f64),
    Toast(String),
    Typed(String),
    Open(String),
    Ended(Box<Report>),
}

#[derive(Clone, Default)]
pub struct Status {
    pub scanning: bool,
    pub left: usize,
    pub total: usize,
    pub error: String,
    pub undo: Option<String>,
}

pub struct Core {
    pub cfg: Mutex<Config>,
    pub states: Mutex<States>,
    cat: Mutex<Arc<Catalog>>,
    pub status: Mutex<Status>,
    pub jobs: Sender<Job>,
    pub ui: Sender<Ui>,
    pub player: OnceLock<Player>,
    pub wake: OnceLock<Box<dyn Fn() + Send + Sync>>,
    pub focused: AtomicBool,
    pub pad: Mutex<Option<String>>,
    /// Champ en cours de saisie à l'écran : (libellé, texte), proposé au clavier du téléphone
    pub field: Mutex<Option<(String, String)>>,
    version: Mutex<u64>,
    bell: Condvar,
}

impl Core {
    pub fn start() -> (Arc<Core>, Receiver<Ui>) {
        let (jobs, jrx) = channel();
        let (ui, urx) = channel();
        let core = Arc::new(Core {
            cfg: Mutex::new(Config::load()), states: Mutex::new(store::load("vus.json")), cat: Default::default(), status: Default::default(),
            jobs, ui, player: OnceLock::new(), wake: OnceLock::new(), focused: AtomicBool::new(true), pad: Mutex::new(None), field: Mutex::new(None),
            version: Mutex::new(1), bell: Condvar::new(),
        });
        let (a, b) = (core.clone(), core.clone());
        let _ = core.player.set(Player::new(move |r| a.watched(r), move || b.changed()));
        let c = core.clone();
        std::thread::spawn(move || Worker::new(c).run(jrx));
        (core, urx)
    }

    pub fn catalog(&self) -> Arc<Catalog> { self.cat.lock().unwrap().clone() }
    pub fn player(&self) -> &Player { self.player.get().unwrap() }
    pub fn toast(&self, s: impl Into<String>) {
        let _ = self.ui.send(Ui::Toast(s.into()));
        self.changed();
    }

    /// Prévient l'écran et les téléphones que quelque chose a bougé.
    pub fn changed(&self) {
        *self.version.lock().unwrap() += 1;
        self.bell.notify_all();
        if let Some(w) = self.wake.get() { w() }
    }
    /// Attend une version plus récente que `seen`, `limit` au plus.
    pub fn wait(&self, seen: u64, limit: Duration) -> u64 {
        let v = self.version.lock().unwrap();
        *self.bell.wait_timeout_while(v, limit, |v| *v <= seen).unwrap().0
    }

    /// Un bouton, d'où qu'il vienne : au lecteur s'il tourne, sinon à l'écran.
    pub fn press(&self, action: &str, n: f64, source: &'static str) {
        if self.player().active() { return self.player().act(action, n, source) }
        if crate::bench::running() {
            if action == "back" { crate::bench::cancel() }
            return;
        }
        if source == "manette" && !self.focused.load(Ordering::Relaxed) { return }
        let _ = self.ui.send(Ui::Press(action.into(), n));
        self.changed();
    }

    pub fn play(&self, id: &str, from_start: bool) {
        if crate::bench::running() { return self.toast("Test de lecture en cours") }
        let cat = self.catalog();
        let Some(f) = cat.find(id).map(|i| &cat.films[i]) else { return };
        let Some(v) = f.versions.iter().find(|v| Path::new(&v.path).exists()) else {
            return self.toast(if cat.offline.is_empty() { "Fichier introuvable" } else { "Le disque des films n'est pas joignable" });
        };
        let c = self.cfg.lock().unwrap().clone();
        self.player().play(Request {
            id: f.id.clone(), title: f.title.clone(), file: v.path.clone(), start: if from_start { 0.0 } else { f.state.pos },
            aid: f.state.aid, sid: f.state.sid, volume: c.volume, sub_scale: c.sub_scale, sub_style: c.sub_style,
            french: c.audio == "fr", fullscreen: c.fullscreen, subs_online: c.subs_online, match_refresh: c.match_refresh,
        });
    }

    pub fn set_seen(&self, id: &str, seen: bool) {
        let mut s = self.states.lock().unwrap();
        let p = s.entry(id.into()).or_default();
        (p.seen, p.pos) = (seen.then(now), 0.0);
        store::save("vus.json", &*s);
        drop(s);
        let _ = self.jobs.send(Job::Rebuild);
    }

    fn watched(&self, r: Report) {
        if r.error.is_none() && r.duration > 0.0 {
            let mut s = self.states.lock().unwrap();
            let p = s.entry(r.id.clone()).or_default();
            if r.eof || r.pos > r.duration * 0.92 {
                (p.seen, p.pos) = (Some(now()), 0.0);
            } else {
                p.pos = if r.pos > 60.0 { r.pos } else { 0.0 };
            }
            (p.at, p.duration, p.aid, p.sid) = (now(), r.duration, r.aid.or(p.aid), r.sid.or(p.sid));
            store::save("vus.json", &*s);
            drop(s);
            let mut c = self.cfg.lock().unwrap();
            (c.volume, c.sub_scale, c.sub_style) = (r.volume, r.sub_scale, r.sub_style);
            c.save();
        }
        if r.done {
            let _ = self.jobs.send(Job::Rebuild);
            let _ = self.ui.send(Ui::Ended(Box::new(r)));
            self.changed();
        }
    }
}

// ---------- fil de travail : lui seul touche aux fichiers et à leur index ----------
struct Worker {
    core: Arc<Core>,
    db: Db,
    offline: Vec<String>,
    todo: Vec<(String, FileRec)>,
    journal: Vec<tidy::Entry>,
    watcher: Option<notify::RecommendedWatcher>,
    watched: Vec<String>,
    touched: Arc<Mutex<Option<Instant>>>,
}

const BATCH: usize = 12;
/// À augmenter quand une source de photos est ajoutée.
const PHOTOS_V: u32 = 1;

impl Worker {
    fn new(core: Arc<Core>) -> Self {
        Worker { core, db: store::load("bibliotheque.json"), offline: vec![], todo: vec![], journal: store::load("journal.json"),
            watcher: None, watched: vec![], touched: Default::default() }
    }

    fn run(mut self, rx: Receiver<Job>) {
        if self.db.photos_v < PHOTOS_V {
            self.db.photos.retain(|_, p| !p.is_empty());
            self.db.photos_v = PHOTOS_V;
        }
        let _ = std::fs::create_dir_all(store::DATA.join("photos-realisateurs"));
        self.rebuild();
        let mut next_scan = Instant::now();
        let mut next_look = Instant::now();
        loop {
            if Instant::now() >= next_look {
                next_look = Instant::now() + Duration::from_secs(20);
                let cfg = self.core.cfg.lock().unwrap().clone();
                if cfg.folders.is_empty() && cfg.find_folders { if self.find_folders() { next_scan = Instant::now() } }
                // un disque absent au démarrage vient d'être branché
                else if self.offline.iter().any(|f| Path::new(f).is_dir()) { next_scan = Instant::now() }
            }
            let job = if self.todo.is_empty() {
                match rx.recv_timeout(Duration::from_secs(2)) {
                    Ok(j) => Some(j),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(_) => return,
                }
            } else { rx.try_recv().ok() };
            // Un dossier a bougé puis s'est calmé : on regarde ce qui est arrivé.
            let quiet = self.touched.lock().unwrap().is_some_and(|t| t.elapsed() > Duration::from_secs(4));
            match job {
                Some(Job::Scan(retry)) => next_scan = self.scan(retry),
                Some(Job::Find) => if self.find_folders() { next_scan = self.scan(false) } else { self.core.toast("Aucun autre dossier de films trouvé") },
                Some(j) => { self.handle(j); }
                None if quiet || Instant::now() >= next_scan => next_scan = self.scan(false),
                None if !self.todo.is_empty() => self.fetch_batch(),
                None => {}
            }
        }
    }

    fn folders(&self) -> Vec<String> { self.core.cfg.lock().unwrap().folders.clone() }

    /// Ajoute les dossiers de films trouvés sur ce PC ; vrai s'il y en a de nouveaux.
    fn find_folders(&self) -> bool {
        let found = crate::discover::film_folders();
        let mut c = self.core.cfg.lock().unwrap();
        let new: Vec<String> = found.into_iter().filter(|f| !c.folders.iter().any(|k| Path::new(f).starts_with(k) || Path::new(k).starts_with(f))).collect();
        if new.is_empty() { return false }
        let n = new.len();
        c.folders.extend(new);
        c.save();
        drop(c);
        self.core.toast(if n == 1 { "Dossier de films trouvé, je cherche les films".into() } else { format!("{n} dossiers de films trouvés, je cherche les films") });
        true
    }

    fn rebuild(&self) {
        let states = self.core.states.lock().unwrap().clone();
        let cat = library::build(&self.db, &states, &self.folders(), self.offline.clone());
        *self.core.cat.lock().unwrap() = Arc::new(cat);
        let mut s = self.core.status.lock().unwrap();
        s.left = self.todo.len();
        s.undo = self.journal.last().map(|e| e.title.clone());
        drop(s);
        self.core.changed();
    }

    fn scan(&mut self, retry: bool) -> Instant {
        *self.touched.lock().unwrap() = None;
        self.core.status.lock().unwrap().scanning = true;
        self.core.changed();
        let folders = self.folders();
        self.offline.clear();
        let mut files = std::collections::BTreeMap::new();
        for root in &folders {
            if Path::new(root).is_dir() {
                files.extend(library::walk(Path::new(root)));
            } else {                             // disque débranché : on garde ce qu'on sait
                self.offline.push(root.clone());
                files.extend(self.db.files.iter().filter(|(_, f)| f.root == *root).map(|(p, f)| (p.clone(), f.clone())));
            }
        }
        for (p, f) in &mut files {
            f.added = self.db.files.get(p).map(|o| o.added).filter(|a| *a > 0).unwrap_or(f.mtime.min(now()));
        }
        let fresh = files.keys().filter(|p| !self.db.files.contains_key(*p)).count();
        let first = self.db.files.is_empty();
        let young = files.values().any(|f| f.mtime > now() - 16);
        self.db.files = files;
        self.watch(&folders);

        let has_key = !self.core.cfg.lock().unwrap().tmdb_key.is_empty();
        let mut todo = HashMap::new();
        for f in self.db.files.values() {
            let need = match self.db.fiches.get(&f.key()) {
                None => true,
                Some(k) if k.imdb.is_none() => retry,
                Some(k) => has_key && !k.tmdb,
            };
            if need { todo.entry(f.key()).or_insert_with(|| f.clone()); }
        }
        self.todo = todo.into_iter().collect();
        self.todo.sort_by_key(|(_, f)| f.added);  // les derniers ajoutés passent d'abord (pop par la fin)
        *self.core.status.lock().unwrap() = Status { scanning: !self.todo.is_empty(), left: self.todo.len(), total: self.todo.len(), ..Default::default() };
        store::save("bibliotheque.json", &self.db);
        self.rebuild();
        if fresh > 0 && !first && !self.todo.is_empty() { self.core.toast(if fresh == 1 { "Nouveau film détecté".into() } else { format!("{fresh} nouveaux films détectés") }) }
        if self.todo.is_empty() { self.settled() }
        Instant::now() + Duration::from_secs(if young { 15 } else { 600 })
    }

    fn watch(&mut self, folders: &[String]) {
        let online: Vec<String> = folders.iter().filter(|f| !self.offline.contains(f)).cloned().collect();
        if online == self.watched { return }
        use notify::{EventKind, RecursiveMode, Watcher};
        let touched = self.touched.clone();
        self.watcher = notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
            if matches!(e, Ok(notify::Event { kind: EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(_), .. })) {
                *touched.lock().unwrap() = Some(Instant::now());
            }
        }).ok();
        if let Some(w) = &mut self.watcher {
            for f in &online { let _ = w.watch(Path::new(f), RecursiveMode::Recursive); }
        }
        self.watched = online;
    }

    /// Cherche les fiches manquantes, six à la fois.
    fn fetch_batch(&mut self) {
        let meta = Meta::new(&self.core.cfg.lock().unwrap().tmdb_key);
        let batch: Vec<_> = self.todo.split_off(self.todo.len().saturating_sub(BATCH));
        let work = Mutex::new(batch.into_iter());
        let (tx, rx) = channel();
        let db = &self.db;
        std::thread::scope(|s| {
            for _ in 0..6 {
                let (tx, work, meta) = (tx.clone(), &work, &meta);
                s.spawn(move || loop {
                    let Some((key, f)) = work.lock().unwrap().next() else { return };
                    let old = db.fiches.get(&key).and_then(|f| f.imdb.clone());
                    let known = db.fixes.get(&key).cloned().or(old);
                    let r = match known {
                        Some(id) => Ok(Some(id)),
                        None => meta.identify(&f.title, f.year, f.saga.as_deref()),
                    }.and_then(|id| match id { Some(id) => meta.fetch(&id), None => Ok(None) });
                    let _ = tx.send((key, r));
                });
            }
        });
        drop(tx);
        for (key, r) in rx {
            match r {
                Ok(f) => { self.db.fiches.insert(key, f.unwrap_or_default()); }
                Err(e) => {
                    self.core.status.lock().unwrap().error = e.to_string();
                    if matches!(e, MetaError::Refused(_)) { self.todo.clear() }   // inutile d'insister
                }
            }
        }
        store::save("bibliotheque.json", &self.db);   // à chaque lot : une coupure ne fait pas tout recommencer
        self.rebuild();
        if self.todo.is_empty() { self.settled() }
    }

    /// Tout est reconnu : ranger tout seul si l'utilisateur l'a demandé.
    fn settled(&mut self) {
        self.core.status.lock().unwrap().scanning = false;
        if self.core.cfg.lock().unwrap().tidy_auto && !self.core.catalog().inbox.is_empty() { self.tidy_all() }
        self.seek_portraits();
        self.core.changed();
    }

    /// Cherche en arrière-plan le visage des réalisateurs qui n'en ont pas encore, une seule fois chacun.
    fn seek_portraits(&self) {
        static BUSY: AtomicBool = AtomicBool::new(false);
        let want: Vec<(String, String)> = self.core.catalog().directors.iter().filter(|g| g.photo.is_none())
            .map(|g| (library::person_key(&g.name), g.name.clone())).filter(|(k, _)| !self.db.photos.contains_key(k)).collect();
        if want.is_empty() || BUSY.swap(true, Ordering::AcqRel) { return }
        let (jobs, meta) = (self.core.jobs.clone(), Meta::new(""));
        std::thread::spawn(move || {
            let mut failed = 0;
            for lot in want.chunks(8) {
                let mut found = vec![];
                for (k, name) in lot {
                    let photo = meta.portrait(name).and_then(|p| if p.is_empty() { meta.portrait_imdb(name) } else { Ok(p) });
                    match photo { Ok(p) => found.push((k.clone(), p)), 
                        Err(_) if failed < 3 => failed += 1,       // panne passagère : on réessaiera au prochain démarrage
                        Err(_) => { BUSY.store(false, Ordering::Release); let _ = jobs.send(Job::Photos(found)); return }
                    }
                    std::thread::sleep(Duration::from_millis(150));
                }
                let _ = jobs.send(Job::Photos(found));
            }
            BUSY.store(false, Ordering::Release);
        });
    }

    fn handle(&mut self, job: Job) {
        match job {
            Job::Scan(_) | Job::Find | Job::Rebuild => self.rebuild(),
            Job::Photos(list) => {
                self.db.photos.extend(list);
                store::save("bibliotheque.json", &self.db);
                self.rebuild();
            }
            Job::Fix(film, imdb) => {
                let cat = self.core.catalog();
                let Some(f) = cat.find(&film).map(|i| &cat.films[i]) else { return };
                let keys: Vec<(String, FileRec)> = f.versions.iter().filter_map(|v| self.db.files.get(&v.path)).map(|r| (r.key(), r.clone())).collect();
                // Les doublons fusionnés gardent leur propre clé : on corrige tous les fichiers du film.
                for (k, r) in keys {
                    self.db.fixes.insert(k.clone(), imdb.clone());
                    self.db.fiches.remove(&k);
                    self.todo.retain(|t| t.0 != k);
                    self.todo.push((k, r));
                }
                let mut s = self.core.states.lock().unwrap();
                if let Some(p) = s.remove(&film) { s.insert(imdb, p); }
                store::save("vus.json", &*s);
                drop(s);
                self.core.status.lock().unwrap().scanning = true;
                self.fetch_batch();
            }
            Job::Tidy(film, place, name) => {
                let cat = self.core.catalog();
                let Some(p) = cat.inbox.iter().find(|p| cat.films[p.film].id == film) else { return };
                match self.tidy(p, &cat, place, name) {
                    Ok(()) => self.core.toast(format!("« {} » est rangé", cat.films[p.film].title)),
                    Err(e) => self.core.toast(e),
                }
                self.after_tidy();
            }
            Job::TidyAll => self.tidy_all(),
            Job::Leave(film) => {
                self.db.leave.insert(film);
                store::save("bibliotheque.json", &self.db);
                self.rebuild();
            }
            Job::Undo => {
                let Some(e) = self.journal.pop() else { return };
                match tidy::revert(&e) {
                    Ok(()) => self.core.toast(format!("Rangement de « {} » annulé", e.title)),
                    Err(m) => self.core.toast(m),
                }
                self.after_tidy();
            }
        }
    }

    fn tidy_all(&mut self) {
        let cat = self.core.catalog();
        let (mut done, mut error) = (0, None);
        for p in &cat.inbox {
            match self.tidy(p, &cat, 0, 0) {
                Ok(()) => done += 1,
                Err(e) => error = Some(e),
            }
        }
        self.core.toast(match error {
            Some(e) => format!("{done} film(s) rangé(s). {e}"),
            None => format!("{done} film(s) rangé(s)"),
        });
        self.after_tidy();
    }

    fn tidy(&mut self, p: &tidy::Proposal, cat: &Catalog, place: usize, name: usize) -> Result<(), String> {
        let (folders, link) = (self.folders(), self.core.cfg.lock().unwrap().tidy_mode != "deplacer");
        let files = tidy::plan(p, place, name, &folders).ok_or("Rangement impossible")?;
        let film = &cat.films[p.film];
        let e = tidy::apply(&film.title, &files, link)?;
        // Le nouveau nom désigne le même film : pas besoin de le chercher à nouveau.
        let to = &files[0].1;
        let root = folders.iter().find(|r| to.starts_with(r));
        if let (Some(n), Some(old)) = (root.and_then(|r| names::parse(to.strip_prefix(r).ok()?, None)), self.db.files.get(&p.from).cloned()) {
            let rec = FileRec { title: n.title, year: n.year, director: n.director, saga: n.saga, root: root.cloned().unwrap_or_default(), ..old.clone() };
            if let Some(f) = self.db.fiches.get(&old.key()).cloned() {
                if let Some(id) = &f.imdb { self.db.fixes.insert(rec.key(), id.clone()); }
                self.db.fiches.insert(rec.key(), Fiche { ..f });
            }
            self.db.files.insert(to.to_string_lossy().into(), rec);
            if !link { self.db.files.remove(&p.from); }
        }
        self.journal.push(e);
        store::save("journal.json", &self.journal);
        Ok(())
    }

    fn after_tidy(&mut self) {
        store::save("journal.json", &self.journal);
        self.db.files.retain(|p, f| self.offline.contains(&f.root) || Path::new(p).exists());
        store::save("bibliotheque.json", &self.db);
        self.rebuild();
    }
}

pub fn resume_label(p: &Progress) -> String {
    format!("Reprendre à {}", crate::player::clock(p.pos))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parcours complet avec Internet : `cargo test -- --ignored bout_en_bout`
    #[test]
    #[ignore]
    fn bout_en_bout() {
        let d = std::env::temp_dir().join(format!("cine-bout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (data, films) = (d.join("data"), d.join("films"));
        for p in [&data, &films.join("arrivee"), &films.join("One-Shots")] { std::fs::create_dir_all(p).unwrap() }
        std::env::set_var("CINE_SALON_DATA", &data);
        store::save("config.json", &Config { folders: vec![films.to_string_lossy().into()], ..Default::default() });
        let old = std::fs::File::create(films.join("One-Shots/1997 - Gattaca.mkv")).unwrap();
        old.set_len(900 << 20).unwrap();
        let (core, ui) = Core::start();
        let until = |what: &str, ok: &dyn Fn(&Catalog) -> bool| {
            let t = Instant::now();
            while !ok(&core.catalog()) { assert!(t.elapsed().as_secs() < 100, "trop long : {what}"); std::thread::sleep(Duration::from_millis(200)) }
            println!("{what} : {:.1} s", t.elapsed().as_secs_f32());
        };
        until("premier film", &|c| c.films.iter().any(|f| f.known));
        // Un fichier arrive pendant que l'application tourne.
        let src = films.join("arrivee/The.Matrix.1999.MULTi.1080p.BluRay.x264-GRP.mkv");
        std::fs::File::create(&src).unwrap().set_len(900 << 20).unwrap();
        until("nouveau film reconnu", &|c| c.films.iter().any(|f| f.year == Some(1999) && f.known));
        until("proposition de rangement", &|c| c.inbox.len() == 1);
        let c = core.catalog();
        println!("{:?}", c.inbox[0]);
        let id = c.films[c.inbox[0].film].id.clone();
        core.jobs.send(Job::Tidy(id.clone(), 0, 0)).unwrap();
        until("rangé", &|c| c.inbox.is_empty());
        let versions: Vec<_> = core.catalog().films.iter().find(|f| f.id == id).unwrap().versions.iter().map(|v| v.path.clone()).collect();
        println!("{versions:?}");
        assert!(src.exists() && versions.iter().any(|v| v.contains("1999 - ")));
        assert_eq!(core.catalog().films.len(), 2, "le lien ne doit pas créer de doublon");
        core.jobs.send(Job::Undo).unwrap();
        until("annulé", &|c| c.inbox.len() == 1);
        assert!(src.exists() && !versions.iter().any(|v| Path::new(v).exists()));
        for m in ui.try_iter() { if let Ui::Toast(t) = m { println!("toast : {t}") } }
        let _ = std::fs::remove_dir_all(&d);
    }
}
