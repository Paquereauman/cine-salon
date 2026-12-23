//! Le pinceau : textes, affiches, boutons, et la liste des éléments que l'on peut viser.
use crate::images::Images;
use crate::library::{Film, Group};
use crate::ui::App;
use eframe::egui::epaint::{RectShape, StrokeKind};
use eframe::egui::text::{LayoutJob, TextFormat, TextWrapping};
use eframe::egui::{pos2, vec2, Align2, Color32, Context, CornerRadius, FontFamily, FontId, Galley, Id, Mesh, Painter, Pos2, Rect, Shape, Stroke, Vec2};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

pub const INK: Color32 = Color32::from_rgb(0x0D, 0x14, 0x17);
pub const PANEL: Color32 = Color32::from_rgb(0x15, 0x20, 0x26);
pub const PANEL2: Color32 = Color32::from_rgb(0x20, 0x2E, 0x35);
pub const PAPER: Color32 = Color32::from_rgb(0xEE, 0xF3, 0xEF);
pub const MUTED: Color32 = Color32::from_rgb(0x9F, 0xB0, 0xAE);
pub const ACCENT: Color32 = Color32::from_rgb(0xFF, 0x7A, 0x59);

/// Graisses : 0 normal, 1 demi-gras, 2 gras.
pub fn font(size: f32, w: u8) -> FontId { FontId::new(size, FontFamily::Name(["n", "s", "b"][w as usize].into())) }
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 { a.lerp_to_gamma(b, t) }

pub type Act = Rc<dyn Fn(&mut App)>;

/// Un élément que la manette, la souris ou le téléphone peut atteindre.
#[derive(Clone)]
pub struct Item {
    pub key: u64,
    /// Place sur la page entière, sans défilement : sert à se déplacer.
    pub nav: Rect,
    /// Place réelle à l'écran : sert à la souris.
    pub rect: Rect,
    pub act: Act,
    pub film: Option<String>,
    pub row: Option<u64>,
    pub parent: Option<u64>,
    /// En-tête : ne défile pas avec la page.
    pub fixed: bool,
    pub letter: char,
}

pub fn key(s: &str) -> u64 { Id::unique(s).value() }

pub struct Pen {
    pub p: Painter,
    pub ctx: Context,
    pub img: Images,
    pub items: Vec<Item>,
    pub focus: u64,
    pub scroll: f32,
    /// Haut de la zone qui défile, et sa hauteur
    pub top: f32,
    pub view: Rect,
    pub size: Vec2,
    pub frame: u64,
    pub ppp: f32,
}

impl Pen {
    /// Page → écran.
    pub fn at(&self, r: Rect) -> Rect { r.translate(vec2(0.0, self.top - self.scroll)) }
    pub fn seen(&self, r: Rect) -> bool { r.intersects(self.view) }

    /// Déclare un élément ; renvoie sa place à l'écran et la force de la sélection (0 à 1).
    pub fn item(&mut self, key: u64, nav: Rect, act: impl Fn(&mut App) + 'static) -> (Rect, f32) {
        let rect = self.at(nav);
        self.push(key, nav, rect, false, act)
    }
    pub fn push(&mut self, key: u64, nav: Rect, rect: Rect, fixed: bool, act: impl Fn(&mut App) + 'static) -> (Rect, f32) {
        self.items.push(Item { key, nav, rect, act: Rc::new(act), film: None, row: None, parent: None, fixed, letter: ' ' });
        let on = self.focus == key;
        if !on && !self.seen(rect) { return (rect, 0.0) }
        (rect, self.ctx.animate_bool_with_time(Id::unique(("f", key)), on, 0.14))
    }
    pub fn last(&mut self) -> &mut Item { self.items.last_mut().unwrap() }

    // ---------- textes ----------
    pub fn galley(&self, s: &str, size: f32, w: u8, color: Color32, width: f32, rows: usize) -> Arc<Galley> {
        let mut job = LayoutJob::single_section(s.to_string(), TextFormat { font_id: font(size, w), color, line_height: Some(size * if rows > 1 { 1.42 } else { 1.25 }), ..Default::default() });
        job.wrap = TextWrapping { max_width: width.max(10.0), max_rows: rows, break_anywhere: rows == 1, ..Default::default() };
        self.p.layout_job(job)
    }
    /// Une ligne, coupée par « … » si elle dépasse.
    #[allow(clippy::too_many_arguments)]
    pub fn line(&self, at: Pos2, anchor: Align2, s: &str, size: f32, w: u8, color: Color32, width: f32) -> Rect {
        let g = self.galley(s, size, w, color, width, 1);
        let r = anchor.anchor_size(at, g.size());
        self.p.galley(r.min, g, color);
        r
    }
    pub fn text(&self, at: Pos2, s: &str, size: f32, w: u8, color: Color32) -> Rect { self.line(at, Align2::LEFT_TOP, s, size, w, color, 1800.0) }
    #[allow(clippy::too_many_arguments)]
    pub fn para(&self, at: Pos2, s: &str, size: f32, w: u8, color: Color32, width: f32, rows: usize) -> f32 {
        let g = self.galley(s, size, w, color, width, rows);
        let h = g.size().y;
        self.p.galley(at, g, color);
        h
    }

    // ---------- formes ----------
    pub fn rect(&self, r: Rect, radius: f32, c: Color32) { self.p.rect_filled(r, radius, c); }
    pub fn shadow(&self, r: Rect, a: f32) {
        self.p.add(RectShape::filled(r.translate(vec2(0.0, 14.0)), 16.0, Color32::from_black_alpha((150.0 * a) as u8)).with_blur_width(34.0));
    }
    /// Dégradé entre deux couleurs, de gauche à droite ou de haut en bas.
    pub fn fade(&self, r: Rect, a: Color32, b: Color32, down: bool) {
        let mut m = Mesh::default();
        for (p, c) in [(r.left_top(), a), (r.right_top(), if down { a } else { b }), (r.left_bottom(), if down { b } else { a }), (r.right_bottom(), b)] { m.colored_vertex(p, c) }
        m.add_triangle(0, 1, 2);
        m.add_triangle(1, 2, 3);
        self.p.add(Shape::mesh(m));
    }
    /// Image recadrée pour remplir le rectangle. Faux si elle n'est pas prête.
    pub fn picture(&self, path: Option<&Path>, r: Rect, radius: f32, alpha: f32, angle: f32) -> bool {
        let Some(t) = path.and_then(|p| self.img.get(p, r.height() * self.ppp, self.frame)) else { return false };
        let s = t.resolution_vec2();
        let (want, have) = (r.width() / r.height(), s.x / s.y);
        let uv = if have > want { vec2(want / have, 1.0) } else { vec2(1.0, have / want) };
        // Un visage ou un titre est plutôt en haut : on coupe surtout en bas.
        let uv = Rect::from_min_size(pos2((1.0 - uv.x) / 2.0, (1.0 - uv.y) * 0.3), uv);
        self.p.add(RectShape::filled(r, CornerRadius::same(radius as u8), Color32::WHITE.gamma_multiply(alpha)).with_texture(t.id(), uv).with_angle(angle));
        true
    }
    pub fn ring(&self, r: Rect, radius: f32, f: f32) {
        if f > 0.01 { self.p.rect_stroke(r.expand(5.0), radius + 5.0, Stroke::new(4.0, PAPER.gamma_multiply(f)), StrokeKind::Middle); }
    }

    // ---------- éléments ----------
    pub fn poster(&self, r: Rect, f: &Film, angle: f32) {
        if !self.picture(f.poster.as_deref(), r, 10.0, 1.0, angle) {
            self.p.add(RectShape::filled(r, 10.0, PANEL2).with_angle(angle));
            if angle == 0.0 {
                let size = (r.width() * 0.115).max(15.0);
                let g = self.galley(&f.title, size, 1, MUTED, r.width() * 0.8, 5);
                self.p.galley(r.center() - g.size() / 2.0, g, MUTED);
            }
        }
    }
    /// Affiche avec sélection, avancement et repère « vu ».
    pub fn film_tile(&self, r: Rect, f: &Film, sel: f32) {
        let r = r.expand(sel * 7.0);
        if sel > 0.01 { self.shadow(r, sel) }
        self.poster(r, f, 0.0);
        if f.state.pos > 0.0 && f.state.duration > 0.0 {
            let b = Rect::from_min_max(pos2(r.left() + 12.0, r.bottom() - 18.0), pos2(r.right() - 12.0, r.bottom() - 11.0));
            self.rect(b.expand(3.0), 6.0, Color32::from_black_alpha(170));
            self.rect(b, 3.0, PAPER.gamma_multiply(0.35));
            self.rect(b.with_max_x(b.left() + b.width() * (f.state.pos / f.state.duration).clamp(0.03, 1.0) as f32), 3.0, ACCENT);
        } else if f.state.seen.is_some() {
            let c = r.right_top() + vec2(-24.0, 24.0);
            self.p.circle_filled(c, 15.0, INK.gamma_multiply(0.88));
            self.p.line(vec![c + vec2(-6.0, 0.5), c + vec2(-1.5, 5.0), c + vec2(6.5, -4.5)], Stroke::new(3.0, PAPER));
        }
        self.ring(r, 10.0, sel);
    }
    /// Une saga : trois affiches en éventail, qui s'ouvre quand on la vise.
    pub fn saga_tile(&self, r: Rect, films: &[&Film], sel: f32) {
        let r = r.expand(sel * 5.0);
        let card = Rect::from_center_size(r.center() + vec2(0.0, 6.0), r.size() * vec2(0.82, 0.86));
        for (n, f) in films.iter().take(3).enumerate().rev() {
            let k = n as f32;
            let a = k * (0.05 + sel * 0.045);
            let q = card.translate(vec2((k - 0.6) * (13.0 + sel * 9.0), -k * 5.0));
            if n == 0 { self.shadow(q, 0.6 + 0.4 * sel) }
            self.poster(q, f, a);
            if n > 0 { self.p.add(RectShape::filled(q, 10.0, INK.gamma_multiply(0.22 * k)).with_angle(a)); }
            if n == 0 { self.ring(q, 10.0, sel) }
        }
        let label = format!("{} films", films.len());
        let g = self.galley(&label, 19.0, 1, INK, 200.0, 1);
        let b = Rect::from_min_size(card.left_bottom() + vec2(6.0, -46.0), g.size() + vec2(22.0, 8.0));
        self.rect(b, 8.0, PAPER);
        self.p.galley(b.min + vec2(11.0, 4.0), g, INK);
    }
    pub fn director_tile(&self, r: Rect, g: &Group, sel: f32) {
        let r = r.expand(sel * 7.0);
        if sel > 0.01 { self.shadow(r, sel) }
        let path = g.photo.as_deref().map(crate::store::img_path);
        if !self.picture(path.as_deref(), r, 10.0, 1.0, 0.0) {
            const HUES: [Color32; 5] = [Color32::from_rgb(0x2B, 0x44, 0x4A), Color32::from_rgb(0x4A, 0x37, 0x33), Color32::from_rgb(0x33, 0x3F, 0x55),
                Color32::from_rgb(0x46, 0x43, 0x2D), Color32::from_rgb(0x43, 0x34, 0x48)];
            if self.picture(g.art.as_deref(), r, 10.0, 1.0, 0.0) { return self.ring(r, 10.0, sel) }
            self.rect(r, 10.0, HUES[(key(&g.name) % 5) as usize]);
            let initials: String = g.name.split([' ', '-']).filter_map(|w| w.chars().next()).filter(|c| c.is_uppercase()).take(3).collect();
            self.line(r.center(), Align2::CENTER_CENTER, &initials, r.width() * 0.32, 2, PAPER.gamma_multiply(0.85), r.width());
        }
        self.ring(r, 10.0, sel);
    }
    /// Bouton posé sur la page ; renvoie sa largeur.
    pub fn button(&mut self, k: &str, x: f32, y: f32, label: &str, strong: bool, act: impl Fn(&mut App) + 'static) -> f32 {
        let g = self.galley(label, 25.0, 1, Color32::PLACEHOLDER, 900.0, 1);
        let nav = Rect::from_min_size(pos2(x, y), vec2(g.size().x + 52.0, 62.0));
        let (r, f) = self.item(key(k), nav, act);
        let base = if strong { ACCENT } else { PANEL2 };
        self.rect(r, 14.0, mix(base, PAPER, f));
        self.ring(r, 14.0, f);
        self.p.galley(r.center() - g.size() / 2.0, g, mix(if strong { INK } else { PAPER }, INK, f));
        nav.width()
    }
    /// Ligne de réglage : libellé à gauche, valeur à droite.
    pub fn setting(&mut self, k: &str, nav: Rect, label: &str, value: &str, act: impl Fn(&mut App) + 'static) {
        let (r, f) = self.item(key(k), nav, act);
        self.rect(r, 12.0, mix(PANEL, PAPER, f));
        let v = self.line(r.right_center() - vec2(26.0, 0.0), Align2::RIGHT_CENTER, value, 23.0, 0, mix(MUTED, INK, f), r.width() * 0.56);
        self.line(r.left_center() + vec2(26.0, 0.0), Align2::LEFT_CENTER, label, 25.0, 1, mix(PAPER, INK, f), v.left() - r.left() - 50.0);
    }
}
