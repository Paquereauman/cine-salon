//! L'écran : pages, sélection au joystick, clavier et souris. Le dessin des pages est dans pages.rs.
use crate::core::{resume_label, Core, Job, Ui};
use crate::images::Images;
use crate::library::{Catalog, Film};
use crate::names::fold;
use crate::paint::*;
use crate::sound::{self, Fx};
use crate::store::{self, Config};
use eframe::egui::{self, pos2, vec2, Align2, Color32, Context, Event, Key, Pos2, Rect, ViewportCommand};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const TABS: [&str; 8] = ["Accueil", "Films", "Sagas", "Réalisateurs", "Déjà vus", "À ranger", "Recherche", "Réglages"];
pub const HOME: usize = 0;
pub const FILMS: usize = 1;
pub const SAGAS: usize = 2;
pub const DIRECTORS: usize = 3;
pub const INBOX: usize = 5;
pub const SEARCH: usize = 6;
pub const SETTINGS: usize = 7;
/// Colonne des lettres : on y monte et descend, on en sort par le côté.
pub const RAIL: u64 = 1;

#[derive(Clone, PartialEq, Debug)]
pub enum Page {
    Tab(usize),
    Film(String),
    Person(String),
    Place(String),
    Fix(String),
    Folder(PathBuf, Vec<PathBuf>),
    Key,
    Path,
}

pub struct View {
    pub page: Page,
    pub focus: u64,
    pub scroll: f32,
    pub target: f32,
    pub text: String,
    /// Dernier élément visé hors de l'en-tête, pour y revenir
    below: u64,
}
impl View {
    fn new(page: Page) -> View { View { page, focus: 0, scroll: 0.0, target: 0.0, text: String::new(), below: 0 } }
}

/// Film proposé par la recherche Internet, avec son affiche déjà rapatriée.
#[derive(Clone)]
pub struct Hit { pub imdb: String, pub title: String, pub year: Option<i32>, pub poster: Option<PathBuf> }
pub type Hits = Arc<Mutex<(String, Option<Result<Vec<Hit>, String>>)>>;

pub struct App {
    pub core: Arc<Core>,
    rx: Receiver<Ui>,
    pub img: Images,
    pub stack: Vec<View>,
    kept: HashMap<usize, View>,
    pub items: Vec<Item>,
    /// Bords cliquables des rangées : (zone, rangée, décalage)
    pub edges: Vec<(Rect, u64, f32)>,
    pub rows: HashMap<u64, (f32, f32)>,
    size: egui::Vec2,
    pub frame: u64,
    follow: bool,
    last: Option<Rect>,
    pub since: Instant,
    pub mouse: Instant,
    pub toast: Option<(String, Instant)>,
    armed: Option<(u64, Instant)>,
    pub open_saga: Option<String>,
    pub hero: (Option<String>, Option<String>, Instant),
    pub big_letter: Option<(char, Instant)>,
    pub choice: (usize, usize),
    pub hits: Hits,
    asked: (String, Instant),
    pub url: String,
    pub qr: Option<(String, Vec<bool>, usize)>,
    #[cfg(debug_assertions)]
    script: Option<Script>,
}

fn load_fonts(ctx: &Context) {
    use egui::{FontData, FontDefinitions, FontFamily};
    let mut d = FontDefinitions::empty();
    macro_rules! face { ($n:literal, $w:literal) => {
        d.font_data.insert($n.into(), Arc::new(FontData::from_static(include_bytes!(concat!("../assets/bricolage-", $w, ".ttf")))));
        d.font_data.insert(concat!($n, "x").into(), Arc::new(FontData::from_static(include_bytes!(concat!("../assets/bricolage-ext-", $w, ".ttf")))));
        d.families.insert(FontFamily::Name($n.into()), vec![$n.into(), concat!($n, "x").into()]);
    } }
    face!("n", "400");
    face!("s", "600");
    face!("b", "800");
    for f in [FontFamily::Proportional, FontFamily::Monospace] { d.families.insert(f, vec!["n".into(), "nx".into()]); }
    ctx.set_fonts(d);
}

impl App {
    pub fn new(ctx: &Context, core: Arc<Core>, rx: Receiver<Ui>) -> App {
        load_fonts(ctx);
        // Sous Windows (eframe/winit), with_fullscreen(true) peut être ignoré à la création du HWND : on le redemande juste après.
        if core.cfg.lock().unwrap().fullscreen && std::env::var("CINE_SCRIPT").is_err() {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(true));
        }
        let c = ctx.clone();
        let _ = core.wake.set(Box::new(move || c.request_repaint()));
        let now = Instant::now();
        App {
            img: Images::new(ctx), core, rx, stack: vec![View::new(Page::Tab(HOME))], kept: HashMap::new(), items: vec![], edges: vec![],
            rows: HashMap::new(), size: vec2(1920.0, 1080.0), frame: 0, follow: true, last: None, since: now, mouse: now - Duration::from_secs(60),
            toast: None, armed: None, open_saga: None, hero: (None, None, now), big_letter: None, choice: (0, 0), hits: Default::default(),
            asked: (String::new(), now), url: String::new(), qr: None,
            #[cfg(debug_assertions)]
            script: Script::load(),
        }
    }

    pub fn view(&self) -> &View { self.stack.last().unwrap() }
    pub fn view_mut(&mut self) -> &mut View { self.stack.last_mut().unwrap() }
    pub fn tab(&self) -> Option<usize> { if let Page::Tab(t) = self.view().page { Some(t) } else { None } }
    fn item(&self, key: u64) -> Option<&Item> { self.items.iter().find(|i| i.key == key) }
    pub fn say(&mut self, s: impl Into<String>) { self.toast = Some((s.into(), Instant::now())) }

    // ---------- pages ----------
    pub fn push(&mut self, page: Page) {
        if self.view().page == page { return }
        self.stack.push(View::new(page));
        (self.follow, self.last, self.since) = (true, None, Instant::now());
    }
    pub fn pop(&mut self) {
        if self.stack.len() > 1 { self.stack.pop(); }
        (self.follow, self.last, self.since) = (true, None, Instant::now());
    }
    /// Change d'onglet ; chaque onglet se rouvre là où on l'avait laissé.
    pub fn go(&mut self, tab: usize, on_header: bool) {
        self.stack.truncate(1);
        if self.tab() != Some(tab) {
            let mut v = self.kept.remove(&tab).unwrap_or_else(|| View::new(Page::Tab(tab)));
            if tab == HOME { (v.focus, v.below, v.scroll, v.target) = (0, 0, 0.0, 0.0) }
            let old = std::mem::replace(self.view_mut(), v);
            if let Page::Tab(t) = old.page { self.kept.insert(t, old); }
            if tab == SETTINGS { self.url = crate::remote::url(&self.core.cfg.lock().unwrap()) }
        }
        let v = self.view_mut();
        v.focus = if on_header { key(TABS[tab]) } else { v.below };
        (self.follow, self.last, self.since) = (true, None, Instant::now());
    }
    pub fn open_film(&mut self, id: &str) { self.push(Page::Film(id.into())) }
    pub fn show_saga(&mut self, name: &str) {
        self.go(SAGAS, false);
        self.open_saga = Some(name.into());
        self.view_mut().focus = key(&format!("saga/{name}"));
    }

    /// Ouvre ou referme une saga sur place.
    pub fn unfold(&mut self, name: &str) {
        if self.open_saga.as_deref() == Some(name) { self.open_saga = None; return }
        self.open_saga = Some(name.into());
        let cat = self.core.catalog();
        if let Some(g) = cat.sagas.iter().find(|g| g.name == name) {
            let next = g.films.iter().find(|i| cat.films[**i].state.seen.is_none()).or(g.films.first());
            if let Some(i) = next { self.set_focus(key(&format!("in/{}", cat.films[*i].id))) }
        }
    }

    pub fn set_focus(&mut self, k: u64) {
        let v = self.view_mut();
        if v.focus != k { v.focus = k; self.since = Instant::now(); }
        self.follow = true;
    }

    /// Geste à confirmer : vrai au deuxième appui.
    pub fn confirm(&mut self, k: &str, ask: &str) -> bool {
        let k = key(k);
        if self.armed.take().is_some_and(|(a, t)| a == k && t.elapsed().as_secs() < 5) { return true }
        self.armed = Some((k, Instant::now()));
        self.say(ask);
        false
    }

    pub fn play(&mut self, id: &str, from_start: bool) { self.core.play(id, from_start) }
    pub fn config(&mut self, change: impl FnOnce(&mut Config)) {
        let mut c = self.core.cfg.lock().unwrap();
        change(&mut c);
        c.save();
    }
    pub fn add_folder(&mut self, dir: String) {
        let dir = dir.trim().trim_matches('"').to_string();
        if !std::path::Path::new(&dir).is_dir() { return self.say("Ce dossier n'est pas accessible") }
        self.config(|c| if !c.folders.contains(&dir) { c.folders.push(dir) });
        let _ = self.core.jobs.send(Job::Scan(false));
        self.stack.truncate(1);
        self.go(HOME, false);
        self.say("Dossier ajouté, je cherche les films");
    }
    pub fn save_key(&mut self) {
        let k = self.view().text.trim().to_string();
        self.config(|c| c.tmdb_key = k.clone());
        self.pop();
        if k.is_empty() { return self.say("Clé retirée") }
        self.say("Je vérifie la clé…");
        let core = self.core.clone();
        std::thread::spawn(move || match crate::meta::Meta::new(&k).check_key() {
            Ok(()) => { core.toast("Clé acceptée, je complète les fiches"); let _ = core.jobs.send(Job::Scan(true)); }
            Err(e) => core.toast(format!("Clé non acceptée : {e}")),
        });
    }

    /// Recherche Internet pour corriger un film, lancée quand la frappe se calme.
    pub fn ask(&mut self, ctx: &Context, q: &str) {
        if self.asked.0 != q { self.asked = (q.into(), Instant::now()) }
        let wait = Duration::from_millis(500).saturating_sub(self.asked.1.elapsed());
        if self.hits.lock().unwrap().0 == q { return }
        if !wait.is_zero() { return ctx.request_repaint_after(wait) }
        *self.hits.lock().unwrap() = (q.into(), None);
        if q.trim().len() < 2 { self.hits.lock().unwrap().1 = Some(Ok(vec![])); return }
        let (hits, core, q) = (self.hits.clone(), self.core.clone(), q.to_string());
        std::thread::spawn(move || {
            let meta = crate::meta::Meta::new(&core.cfg.lock().unwrap().tmdb_key);
            let put = |v| { let mut h = hits.lock().unwrap(); if h.0 == q { h.1 = Some(v) } drop(h); core.changed() };
            match meta.search(&q) {
                Err(e) => put(Err(e.to_string())),
                Ok(found) => {
                    let mut list: Vec<Hit> = found.iter().take(12).map(|f| Hit { imdb: f.imdb.clone(), title: f.title.clone(), year: f.year, poster: None }).collect();
                    put(Ok(list.clone()));
                    for (h, f) in list.iter_mut().zip(&found) { h.poster = f.poster.as_deref().and_then(|u| meta.image(u)).map(|n| store::img_path(&n)) }
                    put(Ok(list));
                }
            }
        });
    }

    /// Film visé en ce moment : celui sous la sélection, ou celui de la fiche ouverte.
    pub fn current(&self) -> Option<String> {
        self.item(self.view().focus).and_then(|i| i.film.clone()).or_else(|| match &self.view().page {
            Page::Film(id) | Page::Place(id) => Some(id.clone()),
            _ => None,
        })
    }

    // ---------- commandes ----------
    fn message(&mut self, m: Ui, ctx: &Context) {
        match m {
            Ui::Press(a, n) => self.press(&a, n, ctx),
            Ui::Toast(s) => self.say(s),
            Ui::Typed(s) => { self.view_mut().text = s }
            Ui::Open(id) => self.open_film(&id),
            Ui::Ended(r) => {
                ctx.send_viewport_cmd(ViewportCommand::Focus);
                if let Some(e) = r.error { return self.say(e) }
                let cat = self.core.catalog();
                let Some(i) = cat.find(&r.id) else { return };
                if !(r.eof || r.pos > r.duration * 0.92) { return self.say(format!("Tu reprendras à {}", crate::player::clock(r.pos))) }
                // La suite de la saga est prête à être lancée.
                let next = cat.sagas.iter().find(|g| g.films.contains(&i))
                    .and_then(|g| g.films.iter().skip_while(|j| **j != i).skip(1).find(|j| cat.films[**j].state.seen.is_none()));
                if let Some(j) = next {
                    self.stack.truncate(1);
                    self.open_film(&cat.films[*j].id);
                    self.say("La suite de la saga");
                }
            }
        }
    }

    /// Où l'on est : sert à savoir si une touche a vraiment fait bouger quelque chose.
    fn place(&self) -> (usize, Option<usize>, u64) { (self.stack.len(), self.tab(), self.view().focus) }

    pub fn press(&mut self, a: &str, n: f64, ctx: &Context) {
        let was = self.place();
        self.act(a, n, ctx);
        match a {
            "ok" | "menu" | "playpause" | "subs" | "audio" => sound::play(Fx::Ok),
            "back" => sound::play(Fx::Back),
            _ if self.place() != was => sound::play(Fx::Move),
            _ => {}
        }
    }

    fn act(&mut self, a: &str, n: f64, ctx: &Context) {
        self.mouse = Instant::now() - Duration::from_secs(60);
        ctx.request_repaint();
        match a {
            "up" | "down" | "left" | "right" => self.step(a),
            "volup" | "voldown" => for _ in 0..2 { self.step(if a == "volup" { "up" } else { "down" }) },
            "ok" => if let Some(f) = self.item(self.view().focus).map(|i| i.act.clone()) { f(self) },
            "back" => self.back(ctx),
            "info" | "home" => { self.open_saga = None; self.go(HOME, false) }
            "prev" | "next" => {
                let t = if let Page::Tab(t) = self.stack[0].page { t } else { 0 };
                self.go((t + if a == "next" { 1 } else { TABS.len() - 1 }) % TABS.len(), false);
            }
            "rw" | "ff" => self.jump(a == "ff"),
            "menu" | "playpause" => if let Some(id) = self.current() { self.play(&id, false) },
            "subs" => if let Some(id) = self.current() {
                let seen = self.core.states.lock().unwrap().get(&id).is_some_and(|s| s.seen.is_some());
                self.core.set_seen(&id, !seen);
                self.say(if seen { "Retiré des films déjà vus" } else { "Marqué comme déjà vu" });
            },
            "audio" => if let Some(id) = self.current() { self.open_film(&id) },
            "fullscreen" => {
                let full = !self.core.cfg.lock().unwrap().fullscreen;
                self.config(|c| c.fullscreen = full);
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(full));
            }
            _ => { let _ = n; }
        }
    }

    fn back(&mut self, ctx: &Context) {
        if self.stack.len() > 1 { return self.pop() }
        let (v, head) = (self.view(), self.item(self.view().focus).is_some_and(|i| i.fixed));
        let parent = self.item(v.focus).and_then(|i| i.parent);
        if let Some(p) = parent { self.open_saga = None; return self.set_focus(p) }
        match self.tab() {
            Some(HOME) if head || self.view().target < 1.0 => if self.confirm("quit", "Appuie encore une fois pour quitter Ciné Salon") { ctx.send_viewport_cmd(ViewportCommand::Close) },
            Some(HOME) => { let v = self.view_mut(); (v.focus, v.below) = (0, 0); self.follow = true }
            Some(_) if head => self.go(HOME, true),
            Some(t) => { self.open_saga = None; self.go(t, true) }
            None => {}
        }
    }

    /// Gâchettes : lettre précédente ou suivante, sinon une page plus loin.
    fn jump(&mut self, ahead: bool) {
        let cur = self.item(self.view().focus).map_or('#', |i| i.letter);
        let content = || self.items.iter().filter(|i| i.letter != ' ' && i.parent.is_none());
        let to = if ahead { content().find(|i| i.letter > cur && i.letter != '#') } else {
            let prev = content().filter(|i| i.letter < cur || i.letter == '#' && cur != '#').map(|i| i.letter).last();
            content().find(|i| Some(i.letter) == prev)
        }.map(|i| (i.key, i.letter));
        match to {
            Some((k, l)) => { self.big_letter = Some((l, Instant::now())); self.set_focus(k) }
            None if content().next().is_none() => for _ in 0..3 { self.step(if ahead { "down" } else { "up" }) },
            None => {}
        }
    }

    /// Va vers l'élément le plus proche dans une direction.
    fn step(&mut self, dir: &str) {
        let Some(cur) = self.item(self.view().focus).cloned() else { return };
        let flat = matches!(dir, "left" | "right");
        if cur.fixed {
            let t = self.tab().unwrap_or(0);
            match dir {
                "left" if t > 0 => self.go(t - 1, true),
                "right" if t + 1 < TABS.len() => self.go(t + 1, true),
                "down" => {
                    let below = self.view().below;
                    let k = self.item(below).or_else(|| self.items.iter().find(|i| !i.fixed)).map(|i| i.key);
                    if let Some(k) = k { self.set_focus(k) }
                }
                _ => {}
            }
            return;
        }
        let ahead = |r: &Rect| match dir {
            "up" => r.center().y < cur.nav.center().y - 4.0 && r.top() < cur.nav.top() - 2.0,
            "down" => r.center().y > cur.nav.center().y + 4.0 && r.bottom() > cur.nav.bottom() + 2.0,
            "left" => r.center().x < cur.nav.center().x - 4.0,
            _ => r.center().x > cur.nav.center().x + 4.0,
        };
        let gap = |a0: f32, a1: f32, b0: f32, b1: f32| (b0 - a1).max(a0 - b1).max(0.0);
        let score = |r: &Rect| {
            let (dx, dy) = ((r.center().x - cur.nav.center().x).abs(), (r.center().y - cur.nav.center().y).abs());
            if flat {
                let off = gap(cur.nav.top(), cur.nav.bottom(), r.top(), r.bottom());
                if off > 0.0 { f32::INFINITY } else { dx + dy * 0.35 }
            } else { dy + gap(cur.nav.left(), cur.nav.right(), r.left(), r.right()) * 1.2 + dx * 0.12 }
        };
        let locked = cur.row.is_some_and(|r| (r == RAIL) != flat);
        let best = self.items.iter().filter(|i| !i.fixed && i.key != cur.key && ahead(&i.nav))
            .filter(|i| if locked { i.row == cur.row } else { i.row != Some(RAIL) || dir == "right" })
            .map(|i| (score(&i.nav), i.key)).filter(|s| s.0.is_finite()).min_by(|a, b| a.0.total_cmp(&b.0));
        match best {
            Some((_, k)) => self.set_focus(k),
            None if dir == "up" && !locked => if let Some(t) = self.tab() { self.go(t, true) },
            None => {}
        }
    }

    // ---------- clavier et souris ----------
    fn typing(&self) -> Option<&'static str> {
        match self.view().page {
            Page::Tab(SEARCH) => Some("Rechercher un film, un réalisateur"),
            Page::Fix(_) => Some("Titre du film"),
            Page::Key => Some("Clé TMDB"),
            Page::Path => Some("Chemin du dossier"),
            _ => None,
        }
    }
    pub fn validate(&mut self) {
        match self.view().page {
            Page::Key => self.save_key(),
            Page::Path => { let t = self.view().text.clone(); self.add_folder(t) }
            _ => if let Some(k) = self.items.iter().find(|i| i.film.is_some() || i.letter == '+').map(|i| i.key) { self.set_focus(k) },
        }
    }

    fn inputs(&mut self, ctx: &Context) {
        let events = ctx.input(|i| i.events.clone());
        let typing = self.typing().is_some();
        for e in events {
            match e {
                Event::Key { key: k, pressed: true, modifiers: m, .. } => {
                    let a = match k {
                        Key::ArrowUp => "up", Key::ArrowDown => "down", Key::ArrowLeft => "left", Key::ArrowRight => "right",
                        Key::Enter => "ok", Key::Escape | Key::BrowserBack => "back", Key::Tab if m.shift => "prev", Key::Tab => "next",
                        Key::PageUp => "rw", Key::PageDown => "ff", Key::Home => "home", Key::F11 => "fullscreen",
                        Key::F5 => { let _ = self.core.jobs.send(Job::Scan(true)); "" }
                        Key::Backspace if typing && !self.view().text.is_empty() => { self.view_mut().text.pop(); "" }
                        Key::Backspace => "back",
                        _ => "",
                    };
                    if !a.is_empty() { self.press(a, 0.0, ctx) }
                }
                Event::Text(t) if self.typing().is_some() => self.view_mut().text.push_str(&t),
                Event::Paste(t) if self.typing().is_some() => self.view_mut().text.push_str(t.trim()),
                // Taper une lettre n'importe où lance la recherche.
                Event::Text(t) if self.stack.len() == 1 && t.chars().all(char::is_alphanumeric) => { self.go(SEARCH, false); self.view_mut().text = t }
                // essai automatique : la vraie souris ne doit pas dévier le scénario
                #[cfg(debug_assertions)]
                Event::PointerMoved(_) | Event::PointerButton { .. } if std::env::var("CINE_SCRIPT").is_ok() => {}
                Event::PointerMoved(p) => { self.mouse = Instant::now(); self.hover(p) }
                Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, .. } => self.click(pos),
                Event::PointerButton { button: egui::PointerButton::Secondary | egui::PointerButton::Extra1, pressed: false, .. } => self.back(ctx),
                _ => {}
            }
        }
        let wheel = ctx.input(|i| i.smooth_scroll_delta);
        if wheel != egui::Vec2::ZERO {
            self.mouse = Instant::now();
            let v = self.view_mut();
            v.target -= wheel.y * 1.6;
            v.scroll = v.target;
            let at = ctx.input(|i| i.pointer.latest_pos());
            if let Some(r) = at.and_then(|p| self.items.iter().find(|i| i.rect.contains(p))).and_then(|i| i.row).filter(|_| wheel.x != 0.0) {
                if let Some(s) = self.rows.get_mut(&r) { s.1 -= wheel.x * 1.6 }
            }
        }
    }
    fn under(&self, p: Pos2) -> Option<&Item> { self.items.iter().rev().find(|i| i.rect.contains(p)) }
    fn hover(&mut self, p: Pos2) {
        let Some((k, fixed)) = self.under(p).map(|i| (i.key, i.fixed)) else { return };
        if !fixed && self.view().focus != k { self.view_mut().focus = k; self.since = Instant::now(); sound::play(Fx::Move) }
    }
    fn click(&mut self, p: Pos2) {
        self.mouse = Instant::now();
        if let Some((_, row, by)) = self.edges.iter().find(|e| e.0.contains(p)).copied() {
            if let Some(s) = self.rows.get_mut(&row) { s.1 += by }
            return;
        }
        let Some((k, act)) = self.under(p).map(|i| (i.key, i.act.clone())) else { return };
        self.view_mut().focus = k;
        sound::play(Fx::Ok);
        act(self);
    }

    // ---------- une image de l'écran ----------
    fn draw(&mut self, ctx: &Context, p: egui::Painter) {
        self.frame += 1;
        let cat = self.core.catalog();
        let v = self.view();
        let home = v.page == Page::Tab(HOME) && !cat.films.is_empty();
        let top = if home { 610.0 } else if self.tab().is_some() { 112.0 } else { 0.0 };
        let view = Rect::from_min_max(pos2(0.0, top), self.size.to_pos2());
        let mut pen = Pen { p, ctx: ctx.clone(), img: self.img.clone(), items: vec![], focus: v.focus, scroll: v.scroll, top, view, size: self.size,
            frame: self.frame, ppp: ctx.pixels_per_point() };
        self.edges.clear();
        let height = self.page(&mut pen, &cat);
        if self.tab().is_some() { self.header(&mut pen, &cat) }
        self.overlay(&mut pen);
        self.items = std::mem::take(&mut pen.items);

        // La sélection a disparu (film rangé, liste filtrée…) : on prend l'élément le plus proche.
        if self.item(self.view().focus).is_none() {
            let near = self.last.and_then(|l| self.items.iter().filter(|i| !i.fixed && i.row != Some(RAIL))
                .min_by(|a, b| a.nav.center().distance(l.center()).total_cmp(&b.nav.center().distance(l.center()))));
            let k = near.or_else(|| self.items.iter().find(|i| !i.fixed)).or(self.items.first()).map(|i| i.key);
            if let Some(k) = k { self.set_focus(k); ctx.request_repaint() }
        }
        if let Some(i) = self.item(self.view().focus).cloned() {
            if !i.fixed { self.view_mut().below = i.key; self.last = Some(i.nav) }
            if self.follow {
                self.follow = false;
                self.reveal(&i, home, view.height());
            }
        }
        let max = (height - view.height()).max(0.0);
        let dt = ctx.input(|i| i.stable_dt).min(0.05);
        let ease = 1.0 - (-dt * 13.0).exp();
        let glide = |now: &mut f32, to: f32| if (to - *now).abs() > 0.5 { *now += (to - *now) * ease; ctx.request_repaint() } else { *now = to };
        let v = self.view_mut();
        v.target = v.target.clamp(0.0, max);
        glide(&mut v.scroll, v.target);
        self.rows.values_mut().for_each(|r| glide(&mut r.0, r.1));
        self.img.tidy(self.frame);
    }

    /// Fait défiler la page et la rangée pour montrer l'élément visé.
    fn reveal(&mut self, i: &Item, home: bool, h: f32) {
        if i.fixed { self.view_mut().target = 0.0; return }
        let w = self.size.x;
        if let Some(s) = i.row.and_then(|r| self.rows.get_mut(&r)) {
            let x0 = i.nav.left() + s.0;             // place dans la rangée, sans son défilement
            if x0 - s.1 < 90.0 { s.1 = (x0 - 90.0).max(0.0) }
            if x0 + i.nav.width() - s.1 > w - 230.0 { s.1 = x0 + i.nav.width() - w + 230.0 }
        }
        let v = self.view_mut();
        if home { v.target = (i.nav.top() - 62.0).max(0.0); return }
        if i.row == Some(RAIL) { return }
        let (above, under) = if i.nav.top() < h * 0.55 { (f32::INFINITY, 110.0) } else { (150.0, 110.0) };
        v.target = v.target.min((i.nav.top() - above).max(0.0)).max(i.nav.bottom() + under - h);
    }

    fn header(&mut self, pen: &mut Pen, cat: &Catalog) {
        let tab = self.tab().unwrap_or(0);
        let w = self.size.x;
        if tab != HOME { pen.rect(Rect::from_min_size(Pos2::ZERO, vec2(w, 104.0)), 0.0, INK) }
        else { pen.fade(Rect::from_min_size(Pos2::ZERO, vec2(w, 170.0)), INK.gamma_multiply(0.92), INK.gamma_multiply(0.0), true) }
        pen.text(pos2(90.0, 34.0), "Ciné Salon", 30.0, 2, PAPER);
        let mut x = 290.0;
        for (n, name) in TABS.iter().enumerate() {
            let k = key(name);
            let g = pen.galley(name, 24.0, 1, Color32::PLACEHOLDER, 300.0, 1);
            let count = if n == INBOX { cat.inbox.len() } else { 0 };
            let extra = if count > 0 { 44.0 } else { 0.0 };
            let r = Rect::from_min_size(pos2(x, 28.0), vec2(g.size().x + 34.0 + extra, 50.0));
            let (_, f) = pen.push(k, r.translate(vec2(0.0, -400.0)), r, true, move |a| { a.go(n, true); a.step("down") });
            pen.rect(r, 12.0, PAPER.gamma_multiply(f));
            let c = mix(if n == tab { PAPER } else { MUTED }, INK, f);
            pen.p.galley(pos2(x + 17.0, r.center().y - g.size().y / 2.0), g.clone(), c);
            if n == tab { pen.rect(Rect::from_min_size(pos2(x + 17.0, 84.0), vec2(g.size().x, 4.0)), 2.0, ACCENT) }
            if count > 0 {
                let b = Rect::from_min_size(pos2(x + 25.0 + g.size().x, 39.0), vec2(38.0, 28.0));
                pen.rect(b, 14.0, ACCENT);
                pen.line(b.center(), Align2::CENTER_CENTER, &count.min(99).to_string(), 18.0, 2, INK, 60.0);
            }
            x = r.right() + 4.0;
        }
        let now = chrono::Local::now();
        let clock = pen.line(pos2(w - 90.0, 34.0), Align2::RIGHT_TOP, &now.format("%H:%M").to_string(), 28.0, 1, PAPER, 200.0);
        let left = 60 - chrono::Timelike::second(&now) as u64;
        pen.ctx.request_repaint_after(Duration::from_secs(left.clamp(1, 60)));
        let s = self.core.status.lock().unwrap().clone();
        if s.scanning {
            let t = if s.total == 0 { "Lecture des dossiers…".into() } else { format!("Films à reconnaître : {}", s.left) };
            pen.line(clock.left_top() + vec2(-26.0, 6.0), Align2::RIGHT_TOP, &t, 20.0, 0, MUTED, 300.0);
        } else if !cat.offline.is_empty() {
            pen.line(clock.left_top() + vec2(-26.0, 6.0), Align2::RIGHT_TOP, "Disque des films absent", 20.0, 1, ACCENT, 300.0);
        }
    }

    fn overlay(&mut self, pen: &mut Pen) {
        let c = self.size.to_pos2();
        let shown = |t: Instant, secs: f32| { let left = secs - t.elapsed().as_secs_f32(); (left > 0.0).then_some((left * 4.0).min(1.0)) };
        if let Some((l, t)) = self.big_letter {
            if let Some(a) = shown(t, 0.8) {
                let r = Rect::from_center_size(pos2(c.x / 2.0, c.y / 2.0), vec2(220.0, 220.0));
                pen.rect(r, 28.0, INK.gamma_multiply(0.92 * a));
                pen.line(r.center(), Align2::CENTER_CENTER, &l.to_string(), 150.0, 2, PAPER.gamma_multiply(a), 300.0);
                pen.ctx.request_repaint();
            } else { self.big_letter = None }
        }
        if let Some((s, t)) = &self.toast {
            if let Some(a) = shown(*t, 4.0) {
                let g = pen.galley(s, 26.0, 1, INK, c.x - 300.0, 1);
                let r = Rect::from_center_size(pos2(c.x / 2.0, c.y - 84.0), g.size() + vec2(60.0, 34.0));
                pen.shadow(r, a);
                pen.rect(r, 16.0, PAPER.gamma_multiply(a));
                pen.p.galley_with_override_text_color(r.min + vec2(30.0, 17.0), g, INK.gamma_multiply(a));
                pen.ctx.request_repaint_after(Duration::from_secs_f32(if a < 1.0 { 0.016 } else { (3.75 - t.elapsed().as_secs_f32()).max(0.016) }));
            } else { self.toast = None }
        }
    }
}

impl eframe::App for App {
    /// Appelé même si la fenêtre est cachée derrière le film.
    fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.core.focused.store(ctx.input(|i| i.focused) || (cfg!(debug_assertions) && std::env::var_os("CINE_SCRIPT").is_some()), Ordering::Relaxed);
        while let Ok(m) = self.rx.try_recv() { self.message(m, ctx) }
        if crate::update::state() == crate::update::State::Ready && !self.core.player().active() {
            crate::update::ask_restart();
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        #[cfg(debug_assertions)]
        self.play_script(ctx);
        let field = self.typing().map(|l| (l.to_string(), self.view().text.clone()));
        let changed = std::mem::replace(&mut *self.core.field.lock().unwrap(), field.clone()) != field;
        if changed { self.core.changed() }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // L'écran fait toujours 1080 de haut (ou 1720 de large) : même mise en page sur une télé 4K et un portable.
        let real = ctx.viewport_rect().size() * ctx.pixels_per_point();
        let scale = (real.y / 1080.0).min(real.x / 1720.0).max(0.3);
        if (ctx.pixels_per_point() - scale).abs() > 0.002 { ctx.set_pixels_per_point(scale); ctx.request_repaint(); }
        self.size = ctx.viewport_rect().size();
        let p = ctx.layer_painter(egui::LayerId::background());
        p.rect_filled(ctx.viewport_rect(), 0.0, INK);
        if self.core.player().active() {
            p.text((self.size / 2.0).to_pos2(), Align2::CENTER_CENTER, "Lecture en cours", font(34.0, 1), MUTED);
            return;
        }
        if crate::bench::running() {
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) { crate::bench::cancel() }
            p.text((self.size / 2.0).to_pos2(), Align2::CENTER_CENTER, "Test de lecture en cours", font(34.0, 1), MUTED);
            return;
        }
        self.inputs(&ctx);
        self.draw(&ctx, p);
        ctx.set_cursor_icon(if self.mouse.elapsed().as_secs() < 3 { egui::CursorIcon::Default } else { egui::CursorIcon::None });
    }

    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] { INK.to_normalized_gamma_f32() }
}

/// « 1 h 52 »
pub fn hours(min: u32) -> String { if min < 60 { format!("{min} min") } else { format!("{} h {:02}", min / 60, min % 60) } }

pub fn meta_line(f: &Film) -> String {
    let mut v = vec![];
    if let Some(y) = f.year { v.push(y.to_string()) }
    if let Some(d) = f.directors.first() { v.push(d.name.clone()) }
    if let Some(m) = f.runtime { v.push(hours(m)) }
    v.extend(f.genres.iter().take(2).cloned());
    if let Some(r) = f.rating { v.push(format!("{r:.1}/10").replace('.', ",")) }
    v.join("   ")
}

pub fn play_label(f: &Film) -> String { if f.state.pos > 0.0 { resume_label(&f.state) } else { "Lire".into() } }

pub fn search(cat: &Catalog, q: &str) -> Vec<usize> {
    let words: Vec<String> = fold(q).split_whitespace().map(String::from).collect();
    if words.is_empty() { return vec![] }
    let mut out: Vec<(bool, usize)> = cat.films.iter().enumerate().filter_map(|(i, f)| {
        let t = fold(&f.title);
        let all = format!("{t} {} {} {} {}", fold(&f.original), f.directors.iter().map(|p| fold(&p.name)).collect::<String>(), fold(f.saga.as_deref().unwrap_or("")),
            f.cast.iter().map(|c| fold(c)).collect::<Vec<_>>().join(" "));
        words.iter().all(|w| all.contains(w.as_str())).then_some((!t.contains(words[0].as_str()), i))
    }).collect();
    out.sort();
    out.into_iter().map(|o| o.1).collect()
}

/// Essais automatiques : CINE_SCRIPT="wait 2;shot accueil;next;right 3;shot films" enregistre des captures.
#[cfg(debug_assertions)]
struct Script { steps: Vec<String>, at: Instant, dir: PathBuf }
#[cfg(debug_assertions)]
impl Script {
    fn load() -> Option<Script> {
        let s = std::env::var("CINE_SCRIPT").ok()?;
        Some(Script { steps: s.split(';').rev().map(|s| s.trim().into()).collect(), at: Instant::now() + Duration::from_millis(1500), dir: std::env::var("CINE_CAPTURES").ok()?.into() })
    }
}
#[cfg(debug_assertions)]
impl App {
    fn play_script(&mut self, ctx: &Context) {
        let Some(s) = &mut self.script else { return };
        ctx.request_repaint_after(Duration::from_millis(60));
        if Instant::now() < s.at { return }
        let Some(step) = s.steps.pop() else { return ctx.send_viewport_cmd(ViewportCommand::Close) };
        let (a, n) = step.split_once(' ').unwrap_or((&step, "1"));
        s.at = Instant::now() + Duration::from_millis(if a == "shot" { 250 } else { 60 });
        match a {
            "wait" => s.at = Instant::now() + Duration::from_secs_f32(n.parse().unwrap()),
            "shot" => {
                let out = s.dir.join(format!("{n}.png"));
                ctx.request_screenshot(move |i| {
                    let raw: Vec<u8> = i.pixels().iter().flat_map(|p| [p.r(), p.g(), p.b()]).collect();
                    let _ = image::RgbImage::from_raw(i.width() as u32, i.height() as u32, raw).unwrap().save(out);
                });
            }
            "type" => self.view_mut().text = n.into(),
            "tab" => self.go(n.parse().unwrap(), false),
            a => for _ in 0..n.parse().unwrap_or(1) { self.press(a, 0.0, ctx); }
        }
    }
}
