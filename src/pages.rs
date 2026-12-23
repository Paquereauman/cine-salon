//! Les pages : accueil, grilles, fiches, recherche, rangement et réglages.
use crate::core::Job;
use crate::library::{Catalog, Film, Group};
use crate::paint::*;
use crate::tidy;
use crate::ui::{meta_line, play_label, App, Page, DIRECTORS, FILMS, HOME, INBOX, RAIL, SAGAS, SEARCH, SETTINGS};
use chrono::{Datelike, TimeZone};
use eframe::egui::{pos2, vec2, Align2, Color32, Id, Rect, ViewportCommand};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

static PLAN: Mutex<Option<(String, String)>> = Mutex::new(None);
const MOIS: [&str; 12] = ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"];

#[derive(Clone, Copy)]
enum Cell { Film(usize), Saga(usize) }
enum Row { Films(Vec<usize>), Sagas(Vec<usize>) }

fn r(x: f32, y: f32, w: f32, h: f32) -> Rect { Rect::from_min_size(pos2(x, y), vec2(w, h)) }

fn seen_date(ts: i64) -> String {
    match chrono::Local.timestamp_opt(ts, 0).single() {
        Some(d) => format!("vu le {} {}", d.day(), MOIS[(d.month() as usize).saturating_sub(1).min(11)]),
        None => "vu".into(),
    }
}

fn field(pen: &Pen, nav: Rect, text: &str) {
    let sr = pen.at(nav);
    if !pen.seen(sr) { return; }
    pen.rect(sr, 14.0, PANEL);
    let (shown, col) = if text.is_empty() { ("Tape ici…", MUTED) } else { (text, PAPER) };
    let g = pen.galley(shown, 26.0, 1, col, sr.width() - 36.0, 1);
    pen.p.galley(pos2(sr.left() + 18.0, sr.center().y - g.size().y / 2.0), g.clone(), col);
    let tw = if text.is_empty() { 0.0 } else { g.size().x };
    let cx = (sr.left() + 18.0 + tw).min(sr.right() - 18.0);
    pen.rect(r(cx, sr.center().y - 19.0, 3.0, 38.0), 1.5, ACCENT);
}

fn key_button(pen: &mut Pen, label: &str, nav: Rect, act: impl Fn(&mut App) + 'static) {
    let (rect, f) = pen.item(key(label), nav, act);
    if !pen.seen(rect) { return; }
    pen.rect(rect, 10.0, mix(PANEL, PAPER, f));
    pen.ring(rect, 10.0, f);
    pen.line(rect.center(), Align2::CENTER_CENTER, label, 22.0, 1, mix(PAPER, INK, f), rect.width() - 8.0);
}

fn button_flow(pen: &mut Pen, label: &str, strong: bool, x: &mut f32, y: &mut f32, x0: f32, right: f32, act: impl Fn(&mut App) + 'static) {
    let gw = pen.galley(label, 25.0, 1, Color32::PLACEHOLDER, 900.0, 1).size().x + 52.0;
    if *x + gw > right && *x > x0 { *x = x0; *y += 74.0; }
    pen.button(label, *x, *y, label, strong, act);
    *x += gw + 16.0;
}

fn final_path(p: &tidy::Proposal, place: usize, name: usize, folders: &[String]) -> String {
    let k = format!("{}|{place}|{name}|{}", p.from, folders.join("\n"));
    if let Ok(mut cache) = PLAN.lock() {
        if let Some((a, b)) = cache.as_ref() { if *a == k { return b.clone() } }
        let v = tidy::plan(p, place, name, folders).and_then(|f| f.into_iter().next()).map(|(_, to)| to.display().to_string()).unwrap_or_else(|| "Rangement impossible".into());
        *cache = Some((k, v.clone()));
        return v;
    }
    tidy::plan(p, place, name, folders).and_then(|f| f.into_iter().next()).map(|(_, to)| to.display().to_string()).unwrap_or_else(|| "Rangement impossible".into())
}

impl App {
    pub fn page(&mut self, pen: &mut Pen, cat: &Catalog) -> f32 {
        match self.view().page.clone() {
            Page::Tab(t) => match t {
                HOME => self.home(pen, cat),
                FILMS => self.films_page(pen, cat),
                SAGAS => self.sagas_page(pen, cat),
                DIRECTORS => self.directors_page(pen, cat),
                4 => self.seen_page(pen, cat),
                INBOX => self.inbox_page(pen, cat),
                SEARCH => self.search_page(pen, cat),
                SETTINGS => self.settings_page(pen, cat),
                _ => 0.0,
            },
            Page::Film(id) => self.film_page(pen, cat, &id),
            Page::Person(nom) => self.person_page(pen, cat, &nom),
            Page::Place(id) => self.place_page(pen, cat, &id),
            Page::Fix(id) => self.fix_page(pen, cat, &id),
            Page::Folder(chemin, entrees) => self.folder_page(pen, &chemin, &entrees),
            Page::Key => self.key_page(pen),
            Page::Path => self.path_page(pen),
        }
    }

    // ---------- accueil ----------
    fn home(&mut self, pen: &mut Pen, cat: &Catalog) -> f32 {
        let w = pen.size.x;
        if cat.films.is_empty() {
            let scanning = self.core.status.lock().unwrap().scanning;
            let h = pen.view.height();
            let y0 = (h * 0.5 - 190.0).max(30.0);
            let tr = pen.at(r(90.0, y0, w - 180.0, 80.0));
            if pen.seen(tr) { pen.line(tr.min, Align2::LEFT_TOP, "Bienvenue dans Ciné Salon", 52.0, 2, PAPER, w - 180.0); }
            let pr = pen.at(r(90.0, y0 + 90.0, w - 180.0, 44.0));
            if pen.seen(pr) { pen.line(pr.min, Align2::LEFT_TOP, "Tes films, tes sagas et tes réalisateurs, réunis au même endroit.", 26.0, 0, MUTED, 820.0); }
            if scanning {
                let sr = pen.at(r(90.0, y0 + 190.0, w - 180.0, 44.0));
                if pen.seen(sr) { pen.line(sr.min, Align2::LEFT_TOP, "Je cherche les films dans tes dossiers…", 25.0, 1, ACCENT, 820.0); }
            } else {
                pen.button("Choisir le dossier des films", 90.0, y0 + 190.0, "Choisir le dossier des films", true, |a| a.browse(PathBuf::new()));
            }
            return y0 + 330.0;
        }

        let any_seen = cat.films.iter().any(|f| f.state.seen.is_some());
        let mut rows: Vec<(String, Row)> = vec![];
        let mut reprise: Vec<usize> = cat.films.iter().enumerate().filter(|(_, f)| f.state.pos > 0.0).map(|(i, _)| i).collect();
        reprise.sort_by_key(|i| std::cmp::Reverse(cat.films[*i].state.at));
        if !reprise.is_empty() { rows.push(("Reprendre".into(), Row::Films(reprise))); }
        if !cat.recos.is_empty() {
            let titre = if any_seen { "Pour toi" } else { "Ce soir, pourquoi pas" };
            rows.push((titre.into(), Row::Films(cat.recos.iter().map(|(i, _)| *i).collect())));
        }
        let mut recents: Vec<usize> = (0..cat.films.len()).collect();
        recents.sort_by_key(|i| std::cmp::Reverse(cat.films[*i].added));
        recents.truncate(20);
        if !recents.is_empty() { rows.push(("Ajoutés récemment".into(), Row::Films(recents))); }
        if !cat.sagas.is_empty() { rows.push(("Sagas".into(), Row::Sagas((0..cat.sagas.len()).collect()))); }
        let mut vus: Vec<usize> = cat.films.iter().enumerate().filter(|(_, f)| f.state.seen.is_some()).map(|(i, _)| i).collect();
        vus.sort_by_key(|i| std::cmp::Reverse(cat.films[*i].state.seen.unwrap_or(0)));
        vus.truncate(20);
        if !vus.is_empty() { rows.push(("Déjà vus".into(), Row::Films(vus))); }

        let first_film = rows.iter().find_map(|(_, row)| match row {
            Row::Films(v) => v.first().map(|i| cat.films[*i].id.clone()),
            Row::Sagas(v) => v.first().and_then(|si| cat.sagas[*si].films.first()).map(|i| cat.films[*i].id.clone()),
        });

        let mut y = 0.0;
        for (titre, row) in &rows {
            match row {
                Row::Films(ids) => self.film_row(pen, cat, titre, y, ids),
                Row::Sagas(si) => self.saga_row(pen, cat, titre, y, si),
            }
            y += 430.0;
        }
        let height = y + 200.0;

        let focus = self.view().focus;
        let target = pen.items.iter().rev().find(|i| i.key == focus).and_then(|i| i.film.clone());
        let mut actual = self.hero.0.clone().filter(|id| cat.find(id).is_some());
        if actual.is_none() {
            if let Some(id) = first_film {
                self.hero = (Some(id.clone()), None, Instant::now());
                actual = Some(id);
            }
        }
        let wanted = target.or_else(|| actual.clone());
        if let (Some(w2), Some(a2)) = (wanted, actual.clone()) {
            if a2 != w2 {
                let waited = self.since.elapsed();
                if waited >= Duration::from_millis(250) {
                    self.hero = (Some(w2.clone()), Some(a2), Instant::now());
                    actual = Some(w2);
                } else {
                    pen.ctx.request_repaint_after(Duration::from_millis(250).saturating_sub(waited));
                }
            }
        }

        let elapsed = Instant::now().saturating_duration_since(self.hero.2).as_secs_f32();
        let fade = (elapsed / 0.35).clamp(0.0, 1.0);
        let fading = fade < 1.0;
        if fading { pen.ctx.request_repaint(); }

        let banner = r(0.0, 0.0, w, 610.0);
        pen.rect(banner, 0.0, INK);
        let ix = w * 0.38;
        let iw = w - ix;
        let ir = r(ix, 0.0, iw, 610.0);
        if fading {
            if let Some(prev) = self.hero.1.as_deref().and_then(|id| cat.find(id)).map(|i| &cat.films[i]) {
                pen.picture(prev.backdrop.as_deref(), ir, 0.0, 1.0, 0.0);
            }
        }
        if let Some(f) = actual.as_deref().and_then(|id| cat.find(id)).map(|i| &cat.films[i]) {
            if fade > 0.0 {
                pen.picture(f.backdrop.as_deref(), ir, 0.0, if fading { fade } else { 1.0 }, 0.0);
            }
            if fading && f.backdrop.is_none() {
                pen.rect(banner, 0.0, INK.gamma_multiply(fade));
            }
            let clear = INK.gamma_multiply(0.0);
            pen.fade(r(ix, 0.0, 360.0f32.min(iw), 610.0), INK, clear, false);
            pen.fade(r(ix, 390.0, iw, 220.0), clear, INK, true);
            let a = fade;
            let tc = mix(INK, PAPER, a);
            let mc = mix(INK, MUTED, a);
            let ac = mix(INK, ACCENT, a);
            let long = f.title.chars().count() > 27;
            pen.line(pos2(90.0, if long { 198.0 } else { 184.0 }), Align2::LEFT_TOP, &f.title, if long { 44.0 } else { 58.0 }, 2, tc, 1100.0);
            pen.line(pos2(90.0, 266.0), Align2::LEFT_TOP, &meta_line(f), 24.0, 1, mc, 820.0);
            let ph = pen.para(pos2(90.0, 310.0), &f.plot, 25.0, 0, tc, 820.0, 3);
            let reason = cat.recos.iter().find(|(i, _)| cat.films[*i].id == f.id).map(|(_, why)| why.as_str()).unwrap_or("");
            if !reason.is_empty() {
                pen.line(pos2(90.0, 310.0 + ph + 18.0), Align2::LEFT_TOP, reason, 24.0, 1, ac, 820.0);
            }
        }
        height
    }

    fn row_view(&mut self, pen: &Pen, title: &str, y: f32, count: usize) -> (u64, f32) {
        let w = pen.size.x;
        let row_key = key(title);
        let total = count as f32 * 200.0 + (count as f32 - 1.0).max(0.0) * 28.0;
        let max = (90.0 + total + 230.0 - w).max(0.0);
        let off = {
            let s = self.rows.entry(row_key).or_default();
            s.1 = s.1.clamp(0.0, max);
            s.0
        };
        let tr = pen.at(r(90.0, y, w - 180.0, 42.0));
        if pen.seen(tr) { pen.line(tr.min, Align2::LEFT_TOP, title, 28.0, 1, PAPER, 800.0); }
        let band = pen.at(r(0.0, y + 58.0, w, 300.0)).intersect(pen.view);
        if band.height() > 1.0 {
            if 90.0 + total - off > w - 1.0 {
                self.edges.push((Rect::from_min_max(pos2(w - 70.0, band.top()), pos2(w, band.bottom())), row_key, 900.0));
            }
            if off > 0.5 {
                self.edges.push((Rect::from_min_max(pos2(0.0, band.top()), pos2(70.0, band.bottom())), row_key, -900.0));
            }
        }
        (row_key, off)
    }

    fn film_row(&mut self, pen: &mut Pen, cat: &Catalog, title: &str, y: f32, films: &[usize]) {
        if films.is_empty() { return; }
        let (row_key, off) = self.row_view(pen, title, y, films.len());
        for (n, fi) in films.iter().enumerate() {
            let f = &cat.films[*fi];
            let nav = r(90.0 + n as f32 * 228.0 - off, y + 58.0, 200.0, 300.0);
            let id = f.id.clone();
            let k = key(&format!("{title}/{id}"));
            let act = { let id = id.clone(); move |a: &mut App| a.open_film(&id) };
            let (rect, sel) = pen.item(k, nav, act);
            {
                let it = pen.last();
                it.film = Some(id);
                it.letter = f.letter;
                it.row = Some(row_key);
            }
            if pen.seen(rect) { pen.film_tile(rect, f, sel); }
        }
    }

    fn saga_row(&mut self, pen: &mut Pen, cat: &Catalog, title: &str, y: f32, groups: &[usize]) {
        if groups.is_empty() { return; }
        let (row_key, off) = self.row_view(pen, title, y, groups.len());
        for (n, si) in groups.iter().enumerate() {
            let g = &cat.sagas[*si];
            let nav = r(90.0 + n as f32 * 228.0 - off, y + 58.0, 200.0, 300.0);
            let name = g.name.clone();
            let k = key(&format!("{title}/{name}"));
            let act = { let name = name.clone(); move |a: &mut App| a.show_saga(&name) };
            let (rect, sel) = pen.item(k, nav, act);
            {
                let it = pen.last();
                it.film = g.films.first().map(|i| cat.films[*i].id.clone());
                it.letter = crate::names::letter(&g.name);
                it.row = Some(row_key);
            }
            if pen.seen(rect) {
                let fs: Vec<&Film> = g.films.iter().map(|i| &cat.films[*i]).collect();
                pen.saga_tile(rect, &fs, sel);
            }
        }
    }

    // ---------- grilles ----------
    fn films_page(&mut self, pen: &mut Pen, cat: &Catalog) -> f32 {
        let mut list: Vec<(bool, String, i32, Cell)> = vec![];
        for (i, f) in cat.films.iter().enumerate() {
            if f.saga.is_some() { continue; }
            list.push((f.letter != '#', f.sort.clone(), f.year.unwrap_or(0), Cell::Film(i)));
        }
        for (si, g) in cat.sagas.iter().enumerate() {
            if g.films.len() < 2 { continue; }
            let l = crate::names::letter(&g.name);
            list.push((l != '#', g.sort.clone(), 0, Cell::Saga(si)));
        }
        list.sort_by(|a, b| (a.0, &a.1, a.2).cmp(&(b.0, &b.1, b.2)));
        let cells: Vec<Cell> = list.into_iter().map(|x| x.3).collect();
        self.grid(pen, cat, &cells, true)
    }

    fn sagas_page(&mut self, pen: &mut Pen, cat: &Catalog) -> f32 {
        let cells: Vec<Cell> = (0..cat.sagas.len()).map(Cell::Saga).collect();
        self.grid(pen, cat, &cells, true)
    }

    fn grid(&mut self, pen: &mut Pen, cat: &Catalog, cells: &[Cell], rail: bool) -> f32 {
        let w = pen.size.x;
        let cols = (((w - 204.0) / 236.0).floor() as usize).max(1);
        let step = (w - 204.0) / cols as f32;
        let row_h = 396.0;
        let open = self.open_saga.clone();
        let open_idx = open.as_ref().and_then(|name| cells.iter().position(|c| matches!(c, Cell::Saga(si) if cat.sagas[*si].name == *name)));
        let open_row = open_idx.map(|i| i / cols);
        let target_h = if open_row.is_some() { 420.0 } else { 0.0 };
        let ah = pen.ctx.animate_value_with_time(Id::unique("saga-panel"), target_h, 0.18);
        if (ah - target_h).abs() > 0.5 { pen.ctx.request_repaint(); }

        let mut y = 14.0;
        let mut row = 0usize;
        let mut start = 0usize;
        while start < cells.len() {
            let end = (start + cols).min(cells.len());
            for (col, idx) in (start..end).enumerate() {
                let x = 90.0 + col as f32 * step;
                let nav = r(x, y, 200.0, 300.0);
                match cells[idx] {
                    Cell::Film(fi) => {
                        let f = &cat.films[fi];
                        let id = f.id.clone();
                        let k = key(&format!("film/{id}"));
                        let act = { let id = id.clone(); move |a: &mut App| a.open_film(&id) };
                        let (rect, sel) = pen.item(k, nav, act);
                        {
                            let it = pen.last();
                            it.film = Some(id);
                            it.letter = f.letter;
                        }
                        if pen.seen(rect) { pen.film_tile(rect, f, sel); }
                        let tr = pen.at(r(x, y + 310.0, 200.0, 26.0));
                        if pen.seen(tr) { pen.line(tr.min, Align2::LEFT_TOP, &f.title, 20.0, 1, PAPER, 200.0); }
                        if let Some(yr) = f.year {
                            let yr_r = pen.at(r(x, y + 338.0, 200.0, 24.0));
                            if pen.seen(yr_r) { pen.line(yr_r.min, Align2::LEFT_TOP, &yr.to_string(), 18.0, 0, MUTED, 200.0); }
                        }
                    }
                    Cell::Saga(si) => {
                        let g = &cat.sagas[si];
                        let name = g.name.clone();
                        let k = key(&format!("saga/{name}"));
                        let act = { let name = name.clone(); move |a: &mut App| a.unfold(&name) };
                        let (rect, sel) = pen.item(k, nav, act);
                        {
                            let it = pen.last();
                            it.film = g.films.first().map(|i| cat.films[*i].id.clone());
                            it.letter = crate::names::letter(&g.name);
                        }
                        if pen.seen(rect) {
                            let fs: Vec<&Film> = g.films.iter().map(|i| &cat.films[*i]).collect();
                            pen.saga_tile(rect, &fs, sel);
                        }
                        let tr = pen.at(r(x, y + 310.0, 200.0, 26.0));
                        if pen.seen(tr) { pen.line(tr.min, Align2::LEFT_TOP, &g.name, 20.0, 1, PAPER, 200.0); }
                        let cr = pen.at(r(x, y + 338.0, 200.0, 24.0));
                        if pen.seen(cr) {
                            let s = if g.films.len() == 1 { "1 film".into() } else { format!("{} films", g.films.len()) };
                            pen.line(cr.min, Align2::LEFT_TOP, &s, 18.0, 0, MUTED, 200.0);
                        }
                    }
                }
            }
            start = end;
            y += row_h;
            if open_row == Some(row) {
                if let Some(name) = &open {
                    if let Some(si) = cat.sagas.iter().position(|g| g.name == *name) {
                        let g = &cat.sagas[si];
                        let pw = (w - 180.0).max(200.0);
                        let panel = r(90.0, y, pw, ah.max(0.0));
                        let ps = pen.at(panel);
                        if ah > 0.5 && pen.seen(ps) { pen.rect(ps, 18.0, PANEL); }
                        let show = ah > 400.0;
                        let pk = key(&format!("saga/{name}"));
                        let x0 = 120.0;
                        let py = y + 26.0;
                        for (n, fi) in g.films.iter().enumerate() {
                            let f = &cat.films[*fi];
                            let id = f.id.clone();
                            let k = key(&format!("in/{id}"));
                            let nav = r(x0 + n as f32 * 228.0, py, 200.0, 300.0);
                            let act = { let id = id.clone(); move |a: &mut App| a.open_film(&id) };
                            let (rect, sel) = pen.item(k, nav, act);
                            {
                                let it = pen.last();
                                it.film = Some(id);
                                it.letter = f.letter;
                                it.parent = Some(pk);
                            }
                            if show && pen.seen(rect) { pen.film_tile(rect, f, sel); }
                            if show {
                                let tr = pen.at(r(x0 + n as f32 * 228.0, py + 310.0, 200.0, 26.0));
                                if pen.seen(tr) { pen.line(tr.min, Align2::LEFT_TOP, &f.title, 20.0, 1, PAPER, 200.0); }
                                if let Some(yr) = f.year {
                                    let yr_r = pen.at(r(x0 + n as f32 * 228.0, py + 338.0, 200.0, 24.0));
                                    if pen.seen(yr_r) { pen.line(yr_r.min, Align2::LEFT_TOP, &yr.to_string(), 18.0, 0, MUTED, 200.0); }
                                }
                            }
                        }
                        y += ah;
                    }
                }
            }
            row += 1;
        }

        if rail {
            let mut letters: Vec<(char, u64)> = vec![];
            for c in cells {
                let (l, k) = match *c {
                    Cell::Film(fi) => (cat.films[fi].letter, key(&format!("film/{}", cat.films[fi].id))),
                    Cell::Saga(si) => (crate::names::letter(&cat.sagas[si].name), key(&format!("saga/{}", cat.sagas[si].name))),
                };
                if !letters.iter().any(|(x, _)| *x == l) { letters.push((l, k)); }
            }
            let y0 = 142.0;
            for (n, (l, first)) in letters.iter().enumerate() {
                let center = pos2(w - 70.0, y0 + n as f32 * 34.0);
                let rect = Rect::from_center_size(center, vec2(46.0, 32.0));
                let nav = rect.translate(vec2(0.0, pen.scroll - pen.top));
                let (ch, k) = (*l, *first);
                let (rr, f) = pen.push(key(&format!("letter/{ch}")), nav, rect, false, move |a| {
                    a.big_letter = Some((ch, Instant::now()));
                    a.set_focus(k);
                });
                pen.last().row = Some(RAIL);
                pen.last().letter = ' ';
                if pen.seen(rr) {
                    pen.line(rr.center(), Align2::CENTER_CENTER, &ch.to_string(), 21.0, 1, mix(MUTED, PAPER, f), 40.0);
                }
            }
        }
        y + 200.0
    }

    // ---------- réalisateurs ----------
    fn directors_page(&mut self, pen: &mut Pen, cat: &Catalog) -> f32 {
        let w = pen.size.x;
        let cols = (((w - 144.0) / 236.0).floor() as usize).max(1);
        let step = (w - 144.0) / cols as f32;
        let row_h = 356.0;
        let n = cat.directors.len();
        let focus = self.view().focus;
        let mut focused: Option<(usize, Rect)> = None;
        for (i, g) in cat.directors.iter().enumerate() {
            let x = 90.0 + (i % cols) as f32 * step;
            let y = 14.0 + (i / cols) as f32 * row_h;
            let nav = r(x, y, 200.0, 260.0);
            let name = g.name.clone();
            let k = key(&format!("dir/{name}"));
            let act = { let name = name.clone(); move |a: &mut App| a.push(Page::Person(name.clone())) };
            let (rect, sel) = pen.item(k, nav, act);
            pen.last().letter = crate::names::letter(&g.name);
            if pen.seen(rect) { pen.director_tile(rect, g, sel); }
            let nr = pen.at(r(x, y + 270.0, 200.0, 26.0));
            if pen.seen(nr) { pen.line(nr.min, Align2::LEFT_TOP, &g.name, 20.0, 1, PAPER, 200.0); }
            let cr = pen.at(r(x, y + 298.0, 200.0, 24.0));
            if pen.seen(cr) {
                let s = if g.films.len() == 1 { "1 film".into() } else { format!("{} films", g.films.len()) };
                pen.line(cr.min, Align2::LEFT_TOP, &s, 18.0, 0, MUTED, 200.0);
            }
            if focus == k { focused = Some((i, rect)); }
        }
        let height = (n.div_ceil(cols).max(1)) as f32 * row_h + 200.0;
        if let Some((fi, rect)) = focused {
            let waited = self.since.elapsed();
            if waited >= Duration::from_millis(450) {
                self.director_card(pen, cat, &cat.directors[fi], rect);
            } else {
                pen.ctx.request_repaint_after(Duration::from_millis(450).saturating_sub(waited));
            }
        }
        height
    }

    fn director_card(&self, pen: &Pen, cat: &Catalog, g: &Group, tile: Rect) {
        let n = g.films.len();
        let show = n.min(5);
        let more = n.saturating_sub(5);
        let (pw, ph, gap) = (120.0, 180.0, 12.0);
        let card_w = (48.0 + show as f32 * pw + show.saturating_sub(1) as f32 * gap).max(330.0);
        let card_h = 78.0 + ph + if more > 0 { 34.0 } else { 0.0 };
        let w = pen.size.x;
        let x = if tile.right() + 18.0 + card_w <= w - 20.0 { tile.right() + 18.0 } else { (tile.left() - 18.0 - card_w).max(20.0) };
        let y = (tile.top() - 10.0).clamp(120.0, (pen.size.y - card_h - 20.0).max(120.0));
        let card = r(x, y, card_w, card_h);
        pen.shadow(card, 0.9);
        pen.rect(card, 18.0, PANEL2);
        pen.line(card.min + vec2(24.0, 16.0), Align2::LEFT_TOP, &g.name, 24.0, 1, PAPER, card_w - 48.0);
        let mut px = card.left() + 24.0;
        let py = card.top() + 60.0;
        for fi in g.films.iter().take(5) {
            pen.poster(r(px, py, pw, ph), &cat.films[*fi], 0.0);
            px += pw + gap;
        }
        if more > 0 {
            pen.line(pos2(card.left() + 24.0, py + ph + 12.0), Align2::LEFT_TOP, &format!("+{more}"), 22.0, 1, MUTED, card_w - 48.0);
        }
    }

    // ---------- déjà vus ----------
    fn seen_page(&mut self, pen: &mut Pen, cat: &Catalog) -> f32 {
        let w = pen.size.x;
        let mut list: Vec<usize> = cat.films.iter().enumerate().filter(|(_, f)| f.state.seen.is_some()).map(|(i, _)| i).collect();
        list.sort_by_key(|i| std::cmp::Reverse(cat.films[*i].state.seen.unwrap_or(0)));
        if list.is_empty() {
            let sr = pen.at(r(90.0, 24.0, w - 180.0, 50.0));
            if pen.seen(sr) { pen.line(sr.min, Align2::LEFT_TOP, "Aucun film vu pour l'instant", 26.0, 0, MUTED, w - 180.0); }
            return 220.0;
        }
        let cols = (((w - 180.0) / 236.0).floor() as usize).max(1);
        let row_h = 396.0;
        for (n, fi) in list.iter().enumerate() {
            let x = 90.0 + (n % cols) as f32 * 236.0;
            let y = 14.0 + (n / cols) as f32 * row_h;
            let f = &cat.films[*fi];
            let id = f.id.clone();
            let k = key(&format!("film/{id}"));
            let nav = r(x, y, 200.0, 300.0);
            let act = { let id = id.clone(); move |a: &mut App| a.open_film(&id) };
            let (rect, sel) = pen.item(k, nav, act);
            {
                let it = pen.last();
                it.film = Some(id);
                it.letter = f.letter;
            }
            if pen.seen(rect) { pen.film_tile(rect, f, sel); }
            let tr = pen.at(r(x, y + 310.0, 200.0, 26.0));
            if pen.seen(tr) { pen.line(tr.min, Align2::LEFT_TOP, &f.title, 20.0, 1, PAPER, 200.0); }
            if let Some(ts) = f.state.seen {
                let dr = pen.at(r(x, y + 338.0, 200.0, 24.0));
                if pen.seen(dr) { pen.line(dr.min, Align2::LEFT_TOP, &seen_date(ts), 18.0, 0, MUTED, 200.0); }
            }
        }
        (list.len().div_ceil(cols)) as f32 * row_h + 200.0
    }

    // ---------- à ranger ----------
    fn inbox_page(&mut self, pen: &mut Pen, cat: &Catalog) -> f32 {
        let w = pen.size.x;
        let undo = self.core.status.lock().unwrap().undo.clone();
        let mut bx = 90.0;
        let bw = pen.button("Tout ranger", bx, 0.0, "Tout ranger", true, |a| {
            if a.confirm("tout ranger", "Appuie encore pour tout ranger") {
                let _ = a.core.jobs.send(Job::TidyAll);
            }
        });
        bx += bw + 16.0;
        if let Some(t) = undo {
            pen.button("Annuler le dernier", bx, 0.0, "Annuler le dernier", false, move |a| {
                if a.confirm("annuler le dernier", &format!("Appuie encore pour annuler le rangement de « {t} »")) {
                    let _ = a.core.jobs.send(Job::Undo);
                }
            });
        }

        let mut y = 96.0;
        let lw = (w - 180.0).min(1100.0);
        for p in &cat.inbox {
            let film = &cat.films[p.film];
            let id = film.id.clone();
            let nav = r(90.0, y, lw, 96.0);
            let k = key(&format!("prop/{id}"));
            let act = { let id = id.clone(); move |a: &mut App| { a.push(Page::Place(id.clone())); a.choice = (0, 0); } };
            let (rect, sel) = pen.item(k, nav, act);
            {
                let it = pen.last();
                it.film = Some(id);
                it.letter = film.letter;
            }
            if pen.seen(rect) {
                pen.rect(rect, 14.0, mix(PANEL, PAPER, sel));
                pen.ring(rect, 14.0, sel);
                let current = Path::new(&p.from).file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_else(|| p.from.clone());
                let newname = p.names.first().cloned().unwrap_or_default();
                let dest = p.places.first().map(|x| x.0.clone()).unwrap_or_default();
                pen.line(rect.left_top() + vec2(24.0, 10.0), Align2::LEFT_TOP, &current, 20.0, 0, mix(MUTED, INK, sel), rect.width() * 0.55);
                pen.line(rect.left_top() + vec2(24.0, 38.0), Align2::LEFT_TOP, &newname, 25.0, 1, mix(PAPER, INK, sel), rect.width() * 0.55);
                pen.line(rect.right_center() - vec2(24.0, 0.0), Align2::RIGHT_CENTER, &dest, 18.0, 0, mix(MUTED, INK, sel), rect.width() * 0.4);
            }
            y += 96.0;
        }
        if !cat.inbox.is_empty() { y += 24.0; }

        let unknown: Vec<usize> = cat.films.iter().enumerate().filter(|(_, f)| !f.known).map(|(i, _)| i).collect();
        if !unknown.is_empty() {
            let tr = pen.at(r(90.0, y, w - 180.0, 42.0));
            if pen.seen(tr) { pen.line(tr.min, Align2::LEFT_TOP, "À identifier", 28.0, 1, PAPER, 800.0); }
            y += 46.0;
            for fi in &unknown {
                let film = &cat.films[*fi];
                let id = film.id.clone();
                let nav = r(90.0, y, lw, 84.0);
                let k = key(&format!("fix/{id}"));
                let act = { let id = id.clone(); move |a: &mut App| a.push(Page::Fix(id.clone())) };
                let (rect, sel) = pen.item(k, nav, act);
                {
                    let it = pen.last();
                    it.film = Some(id);
                    it.letter = film.letter;
                }
                if pen.seen(rect) {
                    pen.rect(rect, 12.0, mix(PANEL, PAPER, sel));
                    pen.ring(rect, 12.0, sel);
                    pen.line(rect.left_top() + vec2(24.0, 14.0), Align2::LEFT_TOP, &film.title, 25.0, 1, mix(PAPER, INK, sel), rect.width() - 48.0);
                    let sub = film.year.map(|y| y.to_string()).unwrap_or_default();
                    if !sub.is_empty() {
                        pen.line(rect.left_top() + vec2(24.0, 46.0), Align2::LEFT_TOP, &sub, 20.0, 0, mix(MUTED, INK, sel), rect.width() - 48.0);
                    }
                }
                y += 90.0;
            }
        }
        if cat.inbox.is_empty() && unknown.is_empty() {
            let sr = pen.at(r(90.0, 130.0, w - 180.0, 50.0));
            if pen.seen(sr) { pen.line(sr.min, Align2::LEFT_TOP, "Tout est à sa place", 30.0, 1, MUTED, w - 180.0); }
        }
        y.max(360.0) + 160.0
    }

    // ---------- fiche de rangement ----------
    fn place_page(&mut self, pen: &mut Pen, cat: &Catalog, id: &str) -> f32 {
        let Some(fi) = cat.find(id) else { self.pop(); return 0.0; };
        let Some(p) = cat.inbox.iter().find(|p| cat.films[p.film].id == id).cloned() else { self.pop(); return 0.0; };
        let f = &cat.films[fi];
        let w = pen.size.x;
        let (folders, mode) = {
            let c = self.core.cfg.lock().unwrap();
            (c.folders.clone(), c.tidy_mode.clone())
        };
        let place = if p.places.is_empty() { 0 } else { self.choice.0 % p.places.len() };
        let name = if p.names.is_empty() { 0 } else { self.choice.1 % p.names.len() };
        let pr = pen.at(r(90.0, 40.0, 220.0, 330.0));
        if pen.seen(pr) { pen.poster(pr, f, 0.0); }
        let x = 360.0;
        let cw = (w - 90.0 - x).max(200.0);
        let tr = pen.at(r(x, 40.0, cw, 60.0));
        if pen.seen(tr) { pen.line(tr.min, Align2::LEFT_TOP, &f.title, 42.0, 2, PAPER, cw); }
        let current = Path::new(&p.from).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.from.clone());
        let ar = pen.at(r(x, 104.0, cw, 32.0));
        if pen.seen(ar) { pen.line(ar.min, Align2::LEFT_TOP, &format!("Aujourd'hui : {current}"), 22.0, 0, MUTED, cw); }
        let dossier = p.places.get(place).map(|x| x.0.clone()).unwrap_or_default();
        let np = p.places.len();
        pen.setting("Dossier", r(x, 156.0, cw, 64.0), "Dossier", &dossier, move |a| {
            if np > 0 { a.choice.0 = (a.choice.0 + 1) % np; }
        });
        let nom = p.names.get(name).cloned().unwrap_or_default();
        let nn = p.names.len();
        pen.setting("Nom", r(x, 230.0, cw, 64.0), "Nom", &nom, move |a| {
            if nn > 0 { a.choice.1 = (a.choice.1 + 1) % nn; }
        });
        let chemin = format!("Chemin final : {}", final_path(&p, place, name, &folders));
        let g = pen.galley(&chemin, 22.0, 0, MUTED, cw, 3);
        let ph = g.size().y;
        let cr = pen.at(r(x, 316.0, cw, ph));
        if pen.seen(cr) { pen.p.galley(cr.min, g, MUTED); }
        let mut y = 316.0 + ph + 14.0;
        let phrase = if mode == "deplacer" { "Le fichier est déplacé vers son nouveau dossier." } else { "L'original ne bouge pas, un second nom est ajouté." };
        let sr = pen.at(r(x, y, cw, 32.0));
        if pen.seen(sr) { pen.line(sr.min, Align2::LEFT_TOP, phrase, 22.0, 1, PAPER, cw); }
        y += 46.0;
        let mut bx = x;
        {
            let fid = id.to_string();
            let bw = pen.button("Ranger ici", bx, y, "Ranger ici", true, move |a| {
                let _ = a.core.jobs.send(Job::Tidy(fid.clone(), place, name));
                a.pop();
            });
            bx += bw + 16.0;
        }
        {
            let fid = id.to_string();
            let bw = pen.button("Laisser comme ça", bx, y, "Laisser comme ça", false, move |a| {
                let _ = a.core.jobs.send(Job::Leave(fid.clone()));
                a.pop();
            });
            bx += bw + 16.0;
        }
        {
            let fid = id.to_string();
            pen.button("Corriger le film", bx, y, "Corriger le film", false, move |a| a.push(Page::Fix(fid.clone())));
        }
        (y + 62.0).max(400.0) + 160.0
    }

    // ---------- fiche film ----------
    fn film_page(&mut self, pen: &mut Pen, cat: &Catalog, id: &str) -> f32 {
        let Some(fi) = cat.find(id) else { self.pop(); return 0.0; };
        let f = &cat.films[fi];
        let w = pen.size.x;
        if let Some(bd) = f.backdrop.as_deref() {
            let screen = Rect::from_min_size(pos2(0.0, 0.0), pen.size);
            pen.picture(Some(bd), screen, 0.0, 0.55, 0.0);
            let clear = INK.gamma_multiply(0.0);
            pen.fade(r(0.0, 0.0, w * 0.62, pen.size.y), INK, clear, false);
            pen.fade(r(0.0, pen.size.y - 360.0, w, 360.0), clear, INK, true);
        }
        let pr = pen.at(r(90.0, 130.0, 340.0, 510.0));
        if pen.seen(pr) { pen.poster(pr, f, 0.0); }

        let x = 480.0;
        let cw = (w - 90.0 - x).max(200.0);
        let mut y = 130.0;
        let tr = pen.at(r(x, y, cw, 76.0));
        if pen.seen(tr) { pen.line(tr.min, Align2::LEFT_TOP, &f.title, 58.0, 2, PAPER, cw); }
        y += 74.0;
        if !f.original.is_empty() && crate::names::fold(&f.original) != crate::names::fold(&f.title) {
            let or = pen.at(r(x, y, cw, 40.0));
            if pen.seen(or) { pen.line(or.min, Align2::LEFT_TOP, &f.original, 30.0, 0, MUTED, cw); }
            y += 42.0;
        }
        let mr = pen.at(r(x, y, cw, 32.0));
        if pen.seen(mr) { pen.line(mr.min, Align2::LEFT_TOP, &meta_line(f), 24.0, 1, MUTED, cw); }
        y += 40.0;
        if !f.cast.is_empty() {
            let cr = pen.at(r(x, y, cw, 32.0));
            if pen.seen(cr) { pen.line(cr.min, Align2::LEFT_TOP, &format!("Avec {}", f.cast.join(", ")), 22.0, 0, MUTED, cw); }
            y += 36.0;
        }
        if !f.plot.is_empty() {
            let g = pen.galley(&f.plot, 24.0, 0, PAPER, cw, 6);
            let h = g.size().y;
            let pr2 = pen.at(r(x, y, cw, h));
            if pen.seen(pr2) { pen.p.galley(pr2.min, g, PAPER); }
            y += h + 16.0;
        }
        let mut quals: Vec<String> = vec![];
        for v in &f.versions {
            for q in &v.quality {
                if !quals.contains(q) { quals.push(q.clone()); }
            }
        }
        if !quals.is_empty() {
            let mut bx = x;
            let mut by = y;
            for q in &quals {
                let g = pen.galley(q, 20.0, 1, PAPER, 300.0, 1);
                let bw = g.size().x + 28.0;
                if bx + bw > x + cw && bx > x { bx = x; by += 42.0; }
                let br = r(bx, by, bw, 34.0);
                let sb = pen.at(br);
                if pen.seen(sb) {
                    pen.rect(sb, 9.0, PANEL2);
                    pen.p.galley(pos2(sb.center().x - g.size().x / 2.0, sb.center().y - g.size().y / 2.0), g.clone(), PAPER);
                }
                bx += bw + 10.0;
            }
            y = by + 52.0;
        } else {
            y += 14.0;
        }

        let mut bx = x;
        let mut by = y;
        {
            let id = f.id.clone();
            let label = play_label(f);
            button_flow(pen, &label, true, &mut bx, &mut by, x, x + cw, move |a| a.play(&id, false));
        }
        if f.state.pos > 0.0 {
            let id = f.id.clone();
            button_flow(pen, "Depuis le début", false, &mut bx, &mut by, x, x + cw, move |a| a.play(&id, true));
        }
        {
            let seen = f.state.seen.is_some();
            let id = f.id.clone();
            button_flow(pen, if seen { "Pas encore vu" } else { "Marquer vu" }, false, &mut bx, &mut by, x, x + cw, move |a| {
                a.core.set_seen(&id, !seen);
                a.say(if seen { "Retiré des films déjà vus" } else { "Marqué comme déjà vu" });
            });
        }
        {
            let id = f.id.clone();
            button_flow(pen, "Corriger le film", false, &mut bx, &mut by, x, x + cw, move |a| a.push(Page::Fix(id.clone())));
        }
        let btn_bottom = by + 62.0;

        let mut rows_y = btn_bottom.max(660.0) + 40.0;
        if let Some(saga) = &f.saga {
            if let Some(g) = cat.sagas.iter().find(|g| &g.name == saga) {
                let ids: Vec<usize> = g.films.iter().copied().filter(|i| cat.films[*i].id != f.id).collect();
                if !ids.is_empty() {
                    self.film_row(pen, cat, &format!("La saga {saga}"), rows_y, &ids);
                    rows_y += 430.0;
                }
            }
        }
        if let Some(d) = f.directors.first() {
            if let Some(g) = cat.directors.iter().find(|g| g.name == d.name) {
                let ids: Vec<usize> = g.films.iter().copied().filter(|i| cat.films[*i].id != f.id).collect();
                if !ids.is_empty() {
                    self.film_row(pen, cat, "Du même réalisateur", rows_y, &ids);
                    rows_y += 430.0;
                }
            }
        }
        rows_y + 200.0
    }

    // ---------- réalisateur ----------
    fn person_page(&mut self, pen: &mut Pen, cat: &Catalog, name: &str) -> f32 {
        let Some(g) = cat.directors.iter().find(|g| g.name == name).cloned() else { self.pop(); return 0.0; };
        let w = pen.size.x;
        let pr = pen.at(r(90.0, 40.0, 300.0, 390.0));
        if pen.seen(pr) {
            pen.director_tile(pr, &g, 0.0);
        }
        let nr = pen.at(r(440.0, 52.0, w - 530.0, 70.0));
        if pen.seen(nr) { pen.line(nr.min, Align2::LEFT_TOP, &g.name, 48.0, 2, PAPER, w - 530.0); }
        let cr = pen.at(r(440.0, 128.0, w - 530.0, 36.0));
        if pen.seen(cr) {
            let s = if g.films.len() == 1 { "1 film".into() } else { format!("{} films", g.films.len()) };
            pen.line(cr.min, Align2::LEFT_TOP, &s, 26.0, 0, MUTED, w - 530.0);
        }
        let cols = (((w - 180.0) / 236.0).floor() as usize).max(1);
        let row_h = 396.0;
        let top = 470.0;
        for (n, fi) in g.films.iter().enumerate() {
            let x = 90.0 + (n % cols) as f32 * 236.0;
            let y = top + (n / cols) as f32 * row_h;
            let f = &cat.films[*fi];
            let id = f.id.clone();
            let k = key(&format!("film/{id}"));
            let nav = r(x, y, 200.0, 300.0);
            let act = { let id = id.clone(); move |a: &mut App| a.open_film(&id) };
            let (rect, sel) = pen.item(k, nav, act);
            {
                let it = pen.last();
                it.film = Some(id);
                it.letter = f.letter;
            }
            if pen.seen(rect) { pen.film_tile(rect, f, sel); }
            let tr = pen.at(r(x, y + 310.0, 200.0, 26.0));
            if pen.seen(tr) { pen.line(tr.min, Align2::LEFT_TOP, &f.title, 20.0, 1, PAPER, 200.0); }
            if let Some(yr) = f.year {
                let yr_r = pen.at(r(x, y + 338.0, 200.0, 24.0));
                if pen.seen(yr_r) { pen.line(yr_r.min, Align2::LEFT_TOP, &yr.to_string(), 18.0, 0, MUTED, 200.0); }
            }
        }
        let rows = g.films.len().div_ceil(cols);
        top + rows as f32 * row_h + 200.0
    }

    // ---------- clavier à l'écran ----------
    fn keyboard(&mut self, pen: &mut Pen, y: f32, symboles: &str) -> f32 {
        let (kw, kh, gx, gy) = (84.0, 70.0, 10.0, 12.0);
        macro_rules! char_key {
            ($c:expr, $x:expr, $y:expr) => {{
                let c = $c;
                let lab = c.to_string();
                key_button(pen, &lab, r($x, $y, kw, kh), move |a| a.view_mut().text.push(c));
            }};
        }
        let mut y = y;
        let letters: Vec<char> = ('a'..='z').collect();
        let digits: Vec<char> = ('0'..='9').collect();
        for chunk in letters.chunks(6).chain(digits.chunks(6)) {
            let mut x = 90.0;
            for &c in chunk {
                char_key!(c, x, y);
                x += kw + gx;
            }
            y += kh + gy;
        }
        let syms: Vec<char> = symboles.chars().collect();
        for chunk in syms.chunks(6) {
            let mut x = 90.0;
            for &c in chunk {
                char_key!(c, x, y);
                x += kw + gx;
            }
            y += kh + gy;
        }
        let span_w = kw * 2.0 + gx;
        key_button(pen, "espace", r(90.0, y, span_w, kh), |a| a.view_mut().text.push(' '));
        key_button(pen, "effacer", r(90.0 + span_w + gx, y, span_w, kh), |a| { a.view_mut().text.pop(); });
        key_button(pen, "tout effacer", r(90.0 + 2.0 * (span_w + gx), y, span_w, kh), |a| a.view_mut().text.clear());
        y + kh + gy
    }

    fn type_page(&mut self, pen: &mut Pen, help: &str, symboles: &str) -> f32 {
        let w = pen.size.x;
        let g = pen.galley(help, 26.0, 0, PAPER, w - 180.0, 3);
        let h = g.size().y;
        let sr = pen.at(r(90.0, 20.0, w - 180.0, h));
        if pen.seen(sr) { pen.p.galley(sr.min, g, PAPER); }
        let fy = 20.0 + h + 26.0;
        let text = self.view().text.clone();
        field(pen, r(90.0, fy, 560.0, 76.0), &text);
        pen.button("Valider", 670.0, fy + 7.0, "Valider", true, |a| a.validate());
        pen.last().letter = '+';
        let bottom = self.keyboard(pen, fy + 76.0 + 28.0, symboles);
        bottom + 120.0
    }

    fn key_page(&mut self, pen: &mut Pen) -> f32 {
        self.type_page(pen, "Clé gratuite à créer sur themoviedb.org, puis à coller ici (Ctrl+V) ou à taper depuis le téléphone.", "")
    }

    fn path_page(&mut self, pen: &mut Pen) -> f32 {
        self.type_page(pen, "Chemin d'un dossier réseau ou d'un partage, par exemple \\\\NAS\\Films ou /mnt/nas.", "\\/:._-")
    }

    // ---------- recherche ----------
    fn search_page(&mut self, pen: &mut Pen, cat: &Catalog) -> f32 {
        let w = pen.size.x;
        field(pen, r(90.0, 20.0, 560.0, 76.0), &self.view().text);
        let kb_bottom = self.keyboard(pen, 118.0, "");
        let texte = self.view().text.clone();
        let results = crate::ui::search(cat, &texte);
        let x0 = 690.0;
        let cols = (((w - x0 - 90.0) / 236.0).floor() as usize).max(1);
        let mut y_end = kb_bottom;
        if results.is_empty() {
            let msg = if texte.trim().is_empty() { "Tape le nom d'un film, d'un réalisateur, d'un genre…" } else { "Aucun film ne correspond" };
            let sr = pen.at(r(x0, 30.0, w - x0 - 90.0, 60.0));
            if pen.seen(sr) { pen.line(sr.min, Align2::LEFT_TOP, msg, 26.0, 0, MUTED, sr.width()); }
        } else {
            let row_h = 396.0;
            for (n, fi) in results.iter().enumerate() {
                let x = x0 + (n % cols) as f32 * 236.0;
                let y = 20.0 + (n / cols) as f32 * row_h;
                let f = &cat.films[*fi];
                let id = f.id.clone();
                let k = key(&format!("film/{id}"));
                let nav = r(x, y, 200.0, 300.0);
                let act = { let id = id.clone(); move |a: &mut App| a.open_film(&id) };
                let (rect, sel) = pen.item(k, nav, act);
                {
                    let it = pen.last();
                    it.film = Some(id);
                    it.letter = f.letter;
                }
                if pen.seen(rect) { pen.film_tile(rect, f, sel); }
                let tr = pen.at(r(x, y + 310.0, 200.0, 26.0));
                if pen.seen(tr) { pen.line(tr.min, Align2::LEFT_TOP, &f.title, 20.0, 1, PAPER, 200.0); }
                if let Some(yr) = f.year {
                    let yr_r = pen.at(r(x, y + 338.0, 200.0, 24.0));
                    if pen.seen(yr_r) { pen.line(yr_r.min, Align2::LEFT_TOP, &yr.to_string(), 18.0, 0, MUTED, 200.0); }
                }
                y_end = y_end.max(y + row_h);
            }
        }
        y_end.max(kb_bottom) + 120.0
    }

    fn fix_page(&mut self, pen: &mut Pen, cat: &Catalog, id: &str) -> f32 {
        let Some(fi) = cat.find(id) else { self.pop(); return 0.0; };
        let title = cat.films[fi].title.clone();
        if self.view().focus == 0 && self.view().text.is_empty() { self.view_mut().text = title; }
        let texte = self.view().text.clone();
        field(pen, r(90.0, 20.0, 560.0, 76.0), &texte);
        let kb_bottom = self.keyboard(pen, 118.0, "");
        self.ask(&pen.ctx, &texte);
        let (q, res) = self.hits.lock().unwrap().clone();
        let w = pen.size.x;
        let x0 = 690.0;
        let rw = (w - x0 - 90.0).max(100.0);
        let mut y_end = kb_bottom;
        if q != texte || res.is_none() {
            let sr = pen.at(r(x0, 30.0, rw, 60.0));
            if pen.seen(sr) { pen.line(sr.min, Align2::LEFT_TOP, "Je cherche…", 26.0, 1, MUTED, rw); }
        } else {
            match res.unwrap() {
                Err(e) => {
                    let sr = pen.at(r(x0, 30.0, rw, 160.0));
                    if pen.seen(sr) { pen.para(sr.min, &e, 24.0, 0, ACCENT, rw, 4); }
                }
                Ok(hits) => {
                    if hits.is_empty() {
                        let sr = pen.at(r(x0, 30.0, rw, 60.0));
                        if pen.seen(sr) { pen.line(sr.min, Align2::LEFT_TOP, "Aucun résultat", 26.0, 0, MUTED, rw); }
                    } else {
                        let cols = ((rw / 236.0).floor() as usize).max(1);
                        let row_h = 396.0;
                        for (n, h) in hits.iter().enumerate() {
                            let x = x0 + (n % cols) as f32 * 236.0;
                            let y = 20.0 + (n / cols) as f32 * row_h;
                            let nav = r(x, y, 200.0, 300.0);
                            let k = key(&format!("hit/{}", h.imdb));
                            let fid = id.to_string();
                            let imdb = h.imdb.clone();
                            let act = move |a: &mut App| {
                                let _ = a.core.jobs.send(Job::Fix(fid.clone(), imdb.clone()));
                                a.say("Je corrige la fiche");
                                a.pop();
                            };
                            let (rect, sel) = pen.item(k, nav, act);
                            if pen.seen(rect) {
                                if !pen.picture(h.poster.as_deref(), rect, 10.0, 1.0, 0.0) { pen.rect(rect, 10.0, PANEL2); }
                                pen.ring(rect, 10.0, sel);
                            }
                            let tr = pen.at(r(x, y + 310.0, 200.0, 26.0));
                            if pen.seen(tr) { pen.line(tr.min, Align2::LEFT_TOP, &h.title, 20.0, 1, PAPER, 200.0); }
                            if let Some(yr) = h.year {
                                let yr_r = pen.at(r(x, y + 338.0, 200.0, 24.0));
                                if pen.seen(yr_r) { pen.line(yr_r.min, Align2::LEFT_TOP, &yr.to_string(), 18.0, 0, MUTED, 200.0); }
                            }
                            y_end = y_end.max(y + row_h);
                        }
                    }
                }
            }
        }
        y_end.max(kb_bottom) + 120.0
    }

    // ---------- dossiers ----------
    pub fn browse(&mut self, dir: PathBuf) {
        let entries: Vec<PathBuf> = if dir.as_os_str().is_empty() {
            if cfg!(windows) {
                (b'A'..=b'Z').map(|c| PathBuf::from(format!("{}:\\", c as char))).filter(|p| p.exists()).collect()
            } else {
                let mut v = vec![];
                if let Some(home) = std::env::var_os("HOME") {
                    let h = PathBuf::from(home);
                    if h.is_dir() { v.push(h); }
                }
                for p in ["/mnt", "/run/media", "/media"] {
                    let p = PathBuf::from(p);
                    if p.is_dir() { v.push(p); }
                }
                v
            }
        } else {
            let mut v: Vec<PathBuf> = std::fs::read_dir(&dir).ok().into_iter().flatten().flatten().map(|e| e.path())
                .filter(|p| p.is_dir())
                .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| !n.starts_with('.')))
                .collect();
            v.sort();
            v
        };
        let page = Page::Folder(dir, entries);
        if let Some(v) = self.stack.last_mut().filter(|v| matches!(&v.page, Page::Folder(..))) {
            v.page = page;
            v.focus = 0;
            v.scroll = 0.0;
            v.target = 0.0;
            v.text.clear();
            self.since = Instant::now();
        } else {
            self.push(page);
        }
    }

    fn folder_page(&mut self, pen: &mut Pen, chemin: &Path, entries: &[PathBuf]) -> f32 {
        let w = pen.size.x;
        let mut x = 90.0;
        if !chemin.as_os_str().is_empty() {
            let d = chemin.to_string_lossy().to_string();
            let bw = pen.button("Choisir ce dossier", x, 20.0, "Choisir ce dossier", true, move |a| a.add_folder(d.clone()));
            x += bw + 16.0;
        }
        let parent = chemin.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        pen.button("Dossier parent", x, 20.0, "Dossier parent", false, move |a| a.browse(parent.clone()));
        let list_y = 110.0;
        let lw = (w - 180.0).min(1000.0);
        if entries.is_empty() {
            let sr = pen.at(r(90.0, list_y + 10.0, lw, 50.0));
            if pen.seen(sr) { pen.line(sr.min, Align2::LEFT_TOP, "Aucun sous-dossier ici", 26.0, 0, MUTED, lw); }
        }
        for (i, p) in entries.iter().enumerate() {
            let nav = r(90.0, list_y + i as f32 * 84.0, lw, 74.0);
            let target = p.clone();
            let k = key(&format!("browse/{}", p.to_string_lossy()));
            let (rect, sel) = pen.item(k, nav, move |a| a.browse(target.clone()));
            if !pen.seen(rect) { continue; }
            pen.rect(rect, 12.0, mix(PANEL, PAPER, sel));
            pen.ring(rect, 12.0, sel);
            let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.display().to_string());
            pen.line(rect.left_center() + vec2(26.0, 0.0), Align2::LEFT_CENTER, &name, 25.0, 1, mix(PAPER, INK, sel), rect.width() - 52.0);
        }
        list_y + entries.len() as f32 * 84.0 + 180.0
    }

    // ---------- réglages ----------
    fn settings_page(&mut self, pen: &mut Pen, _cat: &Catalog) -> f32 {
        let w = pen.size.x;
        let cfg = self.core.cfg.lock().unwrap().clone();
        let row_w = 1000.0;
        let step = 74.0;
        let mut y = 20.0;
        use crate::update::{self, State, VERSION};
        let state = update::state();
        let (label, value) = match &state {
            State::Available(n) => (format!("Mise à jour {} disponible", n.version), "Installer"),
            State::Loading(v) => (format!("Mise à jour {v}"), "Téléchargement…"),
            State::Ready => ("Mise à jour installée".into(), "Redémarrage…"),
            State::Checking => (format!("Mise à jour (version {VERSION})"), "Je regarde…"),
            State::Current => (format!("Mise à jour (version {VERSION})"), "À jour"),
            _ => (format!("Mise à jour (version {VERSION})"), "Chercher"),
        };
        pen.setting("Mise à jour", r(90.0, y, row_w, 64.0), &label, value, |a| update::press(&a.core));
        y += step;
        if cfg!(target_os = "linux") {
            use crate::codecs::{self, State::*};
            let (label, value) = match codecs::state() {
                Unknown | Checking => ("Codecs vidéo", "Je regarde…"),
                Installing => ("Codecs vidéo : installation en cours", "Patiente…"),
                Known(h) if !h.player => ("Codecs vidéo : le lecteur mpv manque", "Installer"),
                Known(h) if !h.decoders => ("Codecs vidéo : il en manque", "Installer"),
                Known(h) if !h.gpu => ("Codecs vidéo : la carte graphique n'aide pas", "Installer"),
                Known(_) => ("Codecs vidéo : complets", "Mettre à jour"),
            };
            pen.setting("Codecs vidéo", r(90.0, y, row_w, 64.0), label, value, |a| codecs::press(&a.core));
            y += step;
        }
        pen.setting("Test de lecture", r(90.0, y, row_w, 64.0), "Tester la fluidité (environ 4 minutes)", "Lancer", |a| crate::bench::press(&a.core));
        y += step;
        for folder in &cfg.folders {
            let f = folder.clone();
            pen.setting(&format!("dossier/{f}"), r(90.0, y, row_w, 64.0), folder, "Retirer", move |a| {
                if a.confirm(&format!("retirer/{f}"), "Appuie encore pour retirer ce dossier") {
                    let f2 = f.clone();
                    a.config(|c| { c.folders.retain(|x| x != &f2); c.find_folders = false; });
                    let _ = a.core.jobs.send(Job::Scan(false));
                    a.say("Dossier retiré");
                }
            });
            y += step;
        }
        pen.setting("Détecter mes dossiers", r(90.0, y, row_w, 64.0), "Détecter mes dossiers de films", "Chercher", |a| {
            let _ = a.core.jobs.send(Job::Find);
            a.say("Je cherche sur les disques");
        });
        y += step;
        pen.setting("Ajouter un dossier", r(90.0, y, row_w, 64.0), "Ajouter un dossier", "Choisir", |a| a.browse(PathBuf::new()));
        y += step;
        pen.setting("Ajouter un dossier réseau", r(90.0, y, row_w, 64.0), "Ajouter un dossier réseau", "Saisir", |a| a.push(Page::Path));
        y += step;
        let key_val = if cfg.tmdb_key.is_empty() { "absente" } else { "enregistrée" };
        pen.setting("Clé TMDB", r(90.0, y, row_w, 64.0), "Clé TMDB", key_val, |a| a.push(Page::Key));
        y += step;
        let audio_val = if cfg.audio == "fr" { "Français" } else { "Version originale" };
        let next_audio = if cfg.audio == "fr" { "vo" } else { "fr" };
        pen.setting("Langue préférée", r(90.0, y, row_w, 64.0), "Langue préférée", audio_val, move |a| a.config(|c| c.audio = next_audio.into()));
        y += step;
        let mode_val = if cfg.tidy_mode == "deplacer" { "Déplacer" } else { "Lien" };
        let next_mode = if cfg.tidy_mode == "deplacer" { "lien" } else { "deplacer" };
        pen.setting("Rangement", r(90.0, y, row_w, 64.0), "Rangement", mode_val, move |a| a.config(|c| c.tidy_mode = next_mode.into()));
        y += step;
        let auto_val = if cfg.tidy_auto { "Oui" } else { "Non" };
        let next_auto = !cfg.tidy_auto;
        pen.setting("Ranger automatiquement", r(90.0, y, row_w, 64.0), "Ranger automatiquement", auto_val, move |a| a.config(|c| c.tidy_auto = next_auto));
        y += step;
        let subs_val = if cfg.subs_online { "Oui" } else { "Non" };
        let next_subs = !cfg.subs_online;
        pen.setting("Chercher les sous-titres manquants", r(90.0, y, row_w, 64.0), "Chercher les sous-titres manquants", subs_val, move |a| a.config(|c| c.subs_online = next_subs));
        y += step;
        let full_val = if cfg.fullscreen { "Oui" } else { "Non" };
        let ctx = pen.ctx.clone();
        pen.setting("Plein écran", r(90.0, y, row_w, 64.0), "Plein écran", full_val, move |a| a.press("fullscreen", 0.0, &ctx));
        y += step;
        let on = cfg.sound_ui;
        pen.setting("Sons de navigation", r(90.0, y, row_w, 64.0), "Sons quand je me déplace", if on { "Oui" } else { "Non" }, move |a| a.config(|c| c.sound_ui = !on));
        y += step;
        let mr = cfg.match_refresh;
        pen.setting("Adapter l'écran au film", r(90.0, y, row_w, 64.0), "Fréquence cinéma (ex. 23,98 Hz)", if mr { "Oui" } else { "Non" }, move |a| a.config(|c| c.match_refresh = !mr));
        y += step;
        let cur = if !cfg.sound_ambient { "off" } else { cfg.ambient_style.as_str() };
        let (amb_label, next_style) = match cur {
            "kalimba" => ("Boîte à musique", "pluie"),
            "pluie" => ("Pluie douce", "salon"),
            "salon" => ("Nappe feutrée", "off"),
            _ => ("Silence", "kalimba"),
        };
        pen.setting("Ambiance sonore", r(90.0, y, row_w, 64.0), "Ambiance dans les menus", amb_label, move |a| {
            a.config(|c| {
                c.ambient_style = next_style.into();
                c.sound_ambient = next_style != "off";
            });
        });
        y += step;
        let boot = crate::autostart::enabled();
        pen.setting("Démarrer avec l'ordinateur", r(90.0, y, row_w, 64.0), "Démarrer avec l'ordinateur", if boot { "Oui" } else { "Non" }, move |a| {
            a.say(match (crate::autostart::set(!boot), boot) {
                (false, _) => "Le système a refusé ce changement",
                (_, false) => "Ciné Salon s'ouvrira avec l'ordinateur",
                _ => "Ciné Salon ne s'ouvrira plus tout seul",
            });
        });
        y += step;
        pen.setting("Rechercher les nouveaux films", r(90.0, y, row_w, 64.0), "Rechercher les nouveaux films", "Lancer", |a| {
            let _ = a.core.jobs.send(Job::Scan(true));
            a.say("Je cherche les nouveaux films");
        });
        y += step;
        let ctx = pen.ctx.clone();
        pen.setting("Quitter", r(90.0, y, row_w, 64.0), "Quitter", "Fermer", move |_| ctx.send_viewport_cmd(ViewportCommand::Close));
        y += step;
        let left_bottom = y;

        let url = self.url.clone();
        if self.qr.as_ref().map_or(true, |q| q.0 != url) {
            self.qr = qrcode::QrCode::new(url.as_bytes()).ok().map(|code| {
                let side = code.width();
                let modules = code.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect();
                (url.clone(), modules, side)
            });
        }
        let right_x = 1140.0;
        let right_w = (w - 90.0 - right_x).max(320.0);
        let qr_x = right_x + (right_w - 320.0) / 2.0;
        let qr_screen = pen.at(r(qr_x, 20.0, 320.0, 320.0));
        if pen.seen(qr_screen) {
            pen.rect(qr_screen, 0.0, Color32::from_rgb(255, 255, 255));
            if let Some((_, modules, side)) = self.qr.as_ref() {
                let n = *side;
                let cell = 320.0 / (n as f32 + 8.0);
                for (i, dark) in modules.iter().enumerate() {
                    if !*dark { continue; }
                    let mx = i % n;
                    let my = i / n;
                    pen.rect(r(qr_screen.left() + (4 + mx) as f32 * cell, qr_screen.top() + (4 + my) as f32 * cell, cell + 0.5, cell + 0.5), 0.0, INK);
                }
            }
        }
        let cap_r = pen.at(r(right_x, 356.0, right_w, 34.0));
        if pen.seen(cap_r) {
            pen.line(pos2(cap_r.center().x, cap_r.top()), Align2::CENTER_TOP, "Scanne pour piloter depuis ton téléphone", 22.0, 1, PAPER, right_w);
        }
        let clean = url.split('?').next().unwrap_or("").to_string();
        let url_r = pen.at(r(right_x, 398.0, right_w, 28.0));
        if pen.seen(url_r) {
            pen.line(pos2(url_r.center().x, url_r.top()), Align2::CENTER_TOP, &clean, 20.0, 0, MUTED, right_w);
        }
        let entries = [
            ("A", "Lire / pause"),
            ("B", "Retour"),
            ("X", "Sous-titres"),
            ("Y", "Son"),
            ("Croix gauche / droite", "±10 s"),
            ("Croix haut / bas", "Volume"),
            ("Stick droit", "Volume et taille des sous-titres"),
            ("LT / RT", "Avance rapide"),
            ("LB / RB", "Chapitres"),
            ("Start", "Menu"),
        ];
        let col_w = right_w / 2.0;
        let ly = 452.0;
        let mut legend_bottom = ly;
        for (i, (btn, what)) in entries.iter().enumerate() {
            let x = right_x + (i / 5) as f32 * col_w;
            let yy = ly + (i % 5) as f32 * 60.0;
            let br = pen.at(r(x, yy, col_w - 12.0, 26.0));
            if pen.seen(br) { pen.line(br.min, Align2::LEFT_TOP, btn, 20.0, 1, PAPER, col_w - 12.0); }
            let dr = pen.at(r(x, yy + 24.0, col_w - 12.0, 24.0));
            if pen.seen(dr) { pen.line(dr.min, Align2::LEFT_TOP, what, 18.0, 0, MUTED, col_w - 12.0); }
            legend_bottom = legend_bottom.max(yy + 52.0);
        }
        left_bottom.max(legend_bottom + 60.0).max(760.0)
    }
}
