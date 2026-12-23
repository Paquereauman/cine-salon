//! Manette (Xbox 360 et compatibles) : lue en arrière-plan, même quand mpv est devant.
use crate::core::Core;
use gilrs::{Axis, Button, Gamepad, Gilrs};
use std::sync::Arc;
use std::time::{Duration, Instant};

const DELAY: Duration = Duration::from_millis(400);

/// Boutons enfoncés, traduits en actions. Les premiers se répètent quand on les maintient.
const COUNT: usize = 20;
const ACTIONS: [&str; COUNT] = ["up", "down", "left", "right", "volup", "voldown", "subup", "subdown", "rw", "ff",
    "ok", "back", "subs", "audio", "prev", "next", "menu", "info", "mute", "subtoggle"];
const REPEATS: usize = 10;

#[derive(Default)]
pub struct Repeater { held: [Option<(Instant, u32)>; COUNT] }

impl Repeater {
    /// Renvoie les actions à envoyer maintenant : (action, nombre de répétitions).
    pub fn step(&mut self, down: [bool; COUNT], now: Instant, playing: bool) -> Vec<(&'static str, u32)> {
        let mut out = vec![];
        for i in 0..COUNT {
            match (&mut self.held[i], down[i]) {
                (slot @ None, true) => { *slot = Some((now + DELAY, 0)); out.push((ACTIONS[i], 0)) }
                (Some((next, n)), true) if i < REPEATS && now >= *next => {
                    let slow = playing && matches!(ACTIONS[i], "left" | "right" | "rw" | "ff");
                    (*next, *n) = (now + Duration::from_millis(if slow { 190 } else { 105 }), *n + 1);
                    out.push((ACTIONS[i], *n));
                }
                (slot, false) => *slot = None,
                _ => {}
            }
        }
        out
    }
}

fn read(g: &Gamepad, down: &mut [bool; COUNT], squeeze: &mut f32) {
    let on = |b: Button| g.is_pressed(b);
    let axis = |a: Axis| g.axis_data(a).map_or(0.0, |d| d.value());
    let trigger = |b: Button, a: Axis| g.button_data(b).map_or(0.0, |d| d.value()).max(axis(a));
    let (lx, ly, rx, ry) = (axis(Axis::LeftStickX), axis(Axis::LeftStickY), axis(Axis::RightStickX), axis(Axis::RightStickY));
    // Un manche ne compte que sur son axe dominant : pas de diagonale accidentelle.
    let (lh, rh) = (lx.abs() > ly.abs(), rx.abs() > ry.abs());
    let (lt, rt) = (trigger(Button::LeftTrigger2, Axis::LeftZ), trigger(Button::RightTrigger2, Axis::RightZ));
    *squeeze = squeeze.max(lt).max(rt);
    let now = [
        on(Button::DPadUp) || !lh && ly > 0.5, on(Button::DPadDown) || !lh && ly < -0.5,
        on(Button::DPadLeft) || lh && lx < -0.5, on(Button::DPadRight) || lh && lx > 0.5,
        !rh && ry > 0.5, !rh && ry < -0.5, rh && rx > 0.6, rh && rx < -0.6, lt > 0.2, rt > 0.2,
        on(Button::South), on(Button::East), on(Button::West), on(Button::North), on(Button::LeftTrigger), on(Button::RightTrigger),
        on(Button::Start), on(Button::Select), on(Button::LeftThumb), on(Button::RightThumb),
    ];
    for i in 0..COUNT { down[i] |= now[i] }
}

pub fn start(core: Arc<Core>) {
    std::thread::spawn(move || {
        let mut gil = match Gilrs::new() { Ok(g) => g, Err(gilrs::Error::NotImplemented(g)) => g, Err(_) => return };
        let mut rep = Repeater::default();
        let mut name = None;
        loop {
            // Rien d'enfoncé : on dort jusqu'au prochain geste.
            let idle = rep.held.iter().all(Option::is_none);
            gil.next_event_blocking(Some(Duration::from_millis(if idle { 500 } else { 12 })));
            while gil.next_event().is_some() {}
            let (mut down, mut squeeze, mut found) = ([false; COUNT], 0.0, None);
            for (_, g) in gil.gamepads() {
                read(&g, &mut down, &mut squeeze);
                found.get_or_insert_with(|| g.name().to_string());
            }
            if found != name {
                if let Some(n) = &found { core.toast(format!("Manette connectée : {n}")) }
                *core.pad.lock().unwrap() = found.clone();
                name = found;
                core.changed();
            }
            for (a, n) in rep.step(down, Instant::now(), core.player().active()) {
                // La gâchette dose la vitesse d'avance.
                let n = if matches!(a, "rw" | "ff") && core.player().active() { 5.0 + 15.0 * squeeze as f64 } else { n as f64 };
                core.press(a, n, "manette");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repetition() {
        let (mut r, t) = (Repeater::default(), Instant::now());
        let ms = Duration::from_millis;
        let mut d = [false; COUNT];
        (d[1], d[10]) = (true, true);
        assert_eq!(r.step(d, t, false), vec![("down", 0), ("ok", 0)]);
        assert!(r.step(d, t + ms(300), false).is_empty());
        assert_eq!(r.step(d, t + ms(410), false), vec![("down", 1)]);   // « ok » ne se répète pas
        assert_eq!(r.step(d, t + ms(520), false), vec![("down", 2)]);
        assert!(r.step([false; COUNT], t + ms(530), false).is_empty());
        assert_eq!(r.step(d, t + ms(540), false).len(), 2);
    }
}
