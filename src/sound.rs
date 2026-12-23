//! Sons de l'interface et ambiance des menus. Tout est calculé ici : aucun fichier audio, aucun droit d'auteur.
use crate::core::Core;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fx { Move, Ok, Back }

static FX: OnceLock<Sender<Fx>> = OnceLock::new();

pub fn play(f: Fx) { if let Some(t) = FX.get() { let _ = t.send(f); } }

/// La carte son n'est ouverte que si elle sert, et toujours rendue avant un film.
pub fn start(core: Arc<Core>) {
    // essais automatiques : silence, sauf demande
    if cfg!(debug_assertions) && std::env::var_os("CINE_SCRIPT").is_some() && std::env::var_os("CINE_SON").is_none() { return }
    let (tx, rx) = channel();
    if FX.set(tx).is_err() { return }
    std::thread::spawn(move || {
        let mut out: Option<Out> = None;
        let (mut used, mut retry) = (Instant::now(), None::<Instant>);
        loop {
            let fx = match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(f) => Some(f),
                Err(RecvTimeoutError::Timeout) => None,
                Err(_) => return,
            };
            if core.player().active() { out = None; continue }
            let (ui, music) = { let c = core.cfg.lock().unwrap(); (c.sound_ui, c.sound_ambient) };
            let music = music && core.focused.load(Relaxed);
            let fx = fx.filter(|_| ui);
            if out.as_ref().is_some_and(|o| o.broken.load(Relaxed)) { (out, retry) = (None, Some(Instant::now())) }
            if fx.is_some() || music { used = Instant::now() }
            if out.is_none() && (fx.is_some() || music) && retry.is_none_or(|t| t.elapsed().as_secs() > 5) {
                out = Out::open();
                retry = out.is_none().then(Instant::now);
            }
            if let Some(o) = &out {
                let mut m = o.mix.lock().unwrap();
                m.music = music;
                if let Some(f) = fx { m.hit(f) }
            }
            if used.elapsed().as_secs() > 8 { out = None }
        }
    });
}

struct Out { mix: Arc<Mutex<Mixer>>, broken: Arc<AtomicBool>, _stream: cpal::Stream }

impl Out {
    fn open() -> Option<Out> {
        let dev = cpal::default_host().default_output_device()?;
        let cfg = dev.default_output_config().ok()?;
        match cfg.sample_format() {
            cpal::SampleFormat::F32 => Self::with::<f32>(&dev, cfg.config()),
            cpal::SampleFormat::I16 => Self::with::<i16>(&dev, cfg.config()),
            cpal::SampleFormat::I32 => Self::with::<i32>(&dev, cfg.config()),
            _ => None,
        }
    }
    fn with<T: cpal::SizedSample + cpal::FromSample<f32>>(dev: &cpal::Device, cfg: cpal::StreamConfig) -> Option<Out> {
        let ch = cfg.channels.max(1) as usize;
        let mix = Arc::new(Mutex::new(Mixer::new(cfg.sample_rate as f32)));
        let broken = Arc::new(AtomicBool::new(false));
        let (m, b) = (mix.clone(), broken.clone());
        let stream = dev.build_output_stream(cfg, move |data: &mut [T], _: &_| {
            let mut m = m.lock().unwrap();
            for frame in data.chunks_mut(ch) {
                let (l, r) = m.next();
                for (i, s) in frame.iter_mut().enumerate() {
                    *s = T::from_sample(match (ch, i) { (1, _) => (l + r) * 0.5, (_, 0) => l, (_, 1) => r, _ => 0.0 });
                }
            }
        }, move |_| b.store(true, Relaxed), None).ok()?;
        stream.play().ok()?;
        Some(Out { mix, broken, _stream: stream })
    }
}

/// Une note qui s'éteint : phase, pas, volume, extinction par échantillon, attente avant de sonner, montée.
struct Note { phase: f32, step: f32, gain: f32, fade: f32, wait: u32, rise: f32, rise_step: f32, pan: f32 }

/// Quatre accords chaleureux (Fmaj9, Am9, Dm9, Cmaj9) très lents, en hertz.
const CHORDS: [[f32; 4]; 4] = [
    [87.31, 164.81, 196.00, 220.00],  // Fmaj9
    [110.00, 164.81, 246.94, 261.63], // Am9
    [73.42, 164.81, 220.00, 261.63],  // Dm9
    [65.41, 146.83, 246.94, 329.63],  // Cmaj9
];
const CHORD_SECS: f32 = 20.0;
/// Notes douces façon piano feutré / gouttes de verre, plus graves et apaisantes.
const BELLS: [f32; 6] = [261.63, 293.66, 329.63, 392.00, 440.00, 523.25];

/// Générateur de bruit rose stéréo doux (filtre de Paul Kellet), pour un souffle ASMR velouté.
struct PinkNoise { b0: f32, b1: f32, b2: f32, lp: f32 }
impl PinkNoise {
    fn new() -> Self { Self { b0: 0.0, b1: 0.0, b2: 0.0, lp: 0.0 } }
    fn next(&mut self, white: f32, alpha: f32) -> f32 {
        self.b0 = 0.99765 * self.b0 + white * 0.0990460;
        self.b1 = 0.96300 * self.b1 + white * 0.2965164;
        self.b2 = 0.57000 * self.b2 + white * 1.0526913;
        let pink = (self.b0 + self.b1 + self.b2 + white * 0.1848) * 0.045;
        self.lp += (pink - self.lp) * alpha;
        self.lp
    }
}

struct Mixer {
    rate: f32,
    music: bool,
    level: f32,
    /// Position dans la suite d'accords, en secondes
    at: f32,
    voices: [[f32; 8]; 2],
    bell: u32,
    seed: u32,
    notes: Vec<Note>,
    last: Option<Instant>,
    /// Double ligne de réverbération chaude et enveloppante
    echo_a: Vec<(f32, f32)>,
    head_a: usize,
    echo_b: Vec<(f32, f32)>,
    head_b: usize,
    reverb_lp: (f32, f32),
    pad_lp: (f32, f32),
    rain_l: PinkNoise,
    rain_r: PinkNoise,
}

impl Mixer {
    fn new(rate: f32) -> Mixer {
        Mixer {
            rate,
            music: false,
            level: 0.0,
            at: 0.0,
            voices: [[0.0; 8]; 2],
            bell: (rate * 5.0) as u32,
            seed: 7,
            notes: Vec::with_capacity(32),
            last: None,
            echo_a: vec![(0.0, 0.0); (rate * 0.47) as usize + 1],
            head_a: 0,
            echo_b: vec![(0.0, 0.0); (rate * 0.79) as usize + 1],
            head_b: 0,
            reverb_lp: (0.0, 0.0),
            pad_lp: (0.0, 0.0),
            rain_l: PinkNoise::new(),
            rain_r: PinkNoise::new(),
        }
    }
    fn rnd(&mut self) -> f32 {
        self.seed = self.seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.seed >> 16) as f32 / 65535.0
    }
    fn white(&mut self) -> f32 {
        self.rnd() * 2.0 - 1.0
    }
    fn note(&mut self, hz: f32, gain: f32, secs: f32, wait: f32, pan: f32, attack: f32) {
        if self.notes.len() >= 24 { self.notes.remove(0); }
        let rise_step = 1.0 / (attack.max(0.002) * self.rate);
        self.notes.push(Note {
            phase: 0.0,
            step: hz / self.rate,
            gain,
            fade: (-5.0 / (secs * self.rate)).exp(),
            wait: (wait * self.rate) as u32,
            rise: 0.0,
            rise_step,
            pan,
        });
    }
    fn hit(&mut self, f: Fx) {
        // touche maintenue : les pas se font plus discrets et feutrés
        let fast = self.last.replace(Instant::now()).is_some_and(|t| t.elapsed().as_millis() < 140);
        match f {
            Fx::Move => {
                let hz = 320.0 + self.rnd() * 28.0;
                let g = if fast { 0.042 } else { 0.085 };
                self.note(hz, g, 0.095, 0.0, 0.5, 0.006);
                self.note(hz * 1.5, g * 0.22, 0.055, 0.0, 0.5, 0.008);
            }
            Fx::Ok => {
                self.note(392.00, 0.095, 0.24, 0.0, 0.44, 0.010);
                self.note(523.25, 0.090, 0.38, 0.065, 0.56, 0.016);
            }
            Fx::Back => {
                self.note(440.00, 0.085, 0.20, 0.0, 0.56, 0.010);
                self.note(329.63, 0.082, 0.30, 0.060, 0.44, 0.016);
            }
        }
    }
    fn next(&mut self) -> (f32, f32) {
        // montée veloutée en 4 s, descente douce en 0.8 s
        let secs = if self.music { 4.0 } else { -0.8 };
        self.level = (self.level + 1.0 / (secs * self.rate)).clamp(0.0, 1.0);
        let (mut l, mut r) = (0.0, 0.0);
        if self.level > 0.0 {
            self.at = (self.at + 1.0 / self.rate) % (CHORD_SECS * CHORDS.len() as f32);
            let (n, t) = ((self.at / CHORD_SECS) as usize % CHORDS.len(), self.at % CHORD_SECS / CHORD_SECS);
            let breath = 0.84 + 0.16 * (self.at * TAU / 11.0).sin();
            let drift = 1.0 + 0.0007 * (self.at * TAU / 9.3).sin();
            // chaque accord monte et descend en se fondant dans le suivant
            for (k, vol) in [(n, (t * TAU / 4.0).cos()), ((n + 1) % CHORDS.len(), (t * TAU / 4.0).sin())] {
                let vol = vol * breath;
                for (i, hz) in CHORDS[k].iter().enumerate() {
                    for side in 0..2 {
                        let p = &mut self.voices[k % 2][i * 2 + side];
                        *p = (*p + hz * drift * (1.0 + 0.0012 * (side as f32 - 0.5)) / self.rate).fract();
                        let s = (*p * TAU).sin();
                        let s = (s + 0.12 * s * s * s) * vol * [0.056, 0.034, 0.025, 0.016][i];
                        if side == 0 { l += s; r += s * 0.52 } else { r += s; l += s * 0.52 }
                    }
                }
            }
            // filtrage passe-bas doux sur la nappe pour un grain analogique soyeux
            let pad_alpha = (TAU * 900.0 / self.rate).min(0.45);
            self.pad_lp.0 += (l - self.pad_lp.0) * pad_alpha;
            self.pad_lp.1 += (r - self.pad_lp.1) * pad_alpha;
            (l, r) = (self.pad_lp.0, self.pad_lp.1);

            // souffle ASMR stéréo (pluie/brise lointaine très douce qui respire lentement)
            let rain_cutoff = 360.0 + 340.0 * (0.5 + 0.5 * (self.at * TAU / 26.0).sin());
            let rain_alpha = (TAU * rain_cutoff / self.rate).min(0.35);
            let wl = self.white();
            let wr = self.white();
            let rl = self.rain_l.next(wl, rain_alpha);
            let rr = self.rain_r.next(wr, rain_alpha);
            let rain_gain = 0.028 * (0.85 + 0.15 * (self.at * TAU / 17.0).sin());
            l += rl * rain_gain;
            r += rr * rain_gain;

            (l, r) = (l * self.level, r * self.level);

            // gouttes / piano feutré clairsemées
            self.bell = self.bell.saturating_sub(1);
            if self.bell == 0 {
                let (hz, pan, wait) = (BELLS[(self.rnd() * 5.99) as usize], 0.22 + self.rnd() * 0.56, 6.0 + self.rnd() * 8.0);
                let g = 0.032 * self.level;
                self.note(hz, g, 4.8, 0.0, pan, 0.065);
                self.note(hz * 2.0015, g * 0.14, 2.2, 0.0, 1.0 - pan, 0.080);
                self.bell = (wait * self.rate) as u32;
            }
        }
        for n in &mut self.notes {
            if n.wait > 0 { n.wait -= 1; continue }
            n.phase = (n.phase + n.step).fract();
            n.rise = (n.rise + n.rise_step).min(1.0);
            let s = (n.phase * TAU).sin() * n.gain * n.rise;
            n.gain *= n.fade;
            l += s * (1.0 - n.pan) * 1.4;
            r += s * n.pan * 1.4;
        }
        self.notes.retain(|n| n.gain > 0.00005);

        // réverbération croisée à deux lignes, amortie par un passe-bas chaud
        let (al, ar) = self.echo_a[self.head_a];
        let (bl, br) = self.echo_b[self.head_b];
        let wet_l = al * 0.55 + bl * 0.45;
        let wet_r = ar * 0.55 + br * 0.45;
        let rev_alpha = (TAU * 1800.0 / self.rate).min(0.6);
        self.reverb_lp.0 += (wet_l - self.reverb_lp.0) * rev_alpha;
        self.reverb_lp.1 += (wet_r - self.reverb_lp.1) * rev_alpha;
        let (rl, rr) = self.reverb_lp;
        self.echo_a[self.head_a] = (l * 0.24 + rr * 0.34, r * 0.24 + rl * 0.34);
        self.echo_b[self.head_b] = (l * 0.16 + ar * 0.26, r * 0.16 + al * 0.26);
        self.head_a = (self.head_a + 1) % self.echo_a.len();
        self.head_b = (self.head_b + 1) % self.echo_b.len();
        ((l + rl).clamp(-1.0, 1.0), (r + rr).clamp(-1.0, 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peak(m: &mut Mixer, secs: f32) -> (f32, f32) {
        let (mut top, mut jump, mut old) = (0f32, 0f32, m.next());
        for _ in 0..(secs * m.rate) as usize {
            let s = m.next();
            (top, jump) = (top.max(s.0.abs()).max(s.1.abs()), jump.max((s.0 - old.0).abs()).max((s.1 - old.1).abs()));
            old = s;
        }
        (top, jump)
    }

    #[test]
    fn sons_doux_et_sans_claquement() {
        let mut m = Mixer::new(48000.0);
        assert_eq!(peak(&mut m, 0.5).0, 0.0);
        for f in [Fx::Move, Fx::Ok, Fx::Back] {
            m.hit(f);
            let (top, jump) = peak(&mut m, 1.0);
            assert!(top > 0.03 && top < 0.3 && jump < 0.04, "{f:?} {top} {jump}");
        }
        peak(&mut m, 6.0);
        m.music = true;
        let (top, jump) = peak(&mut m, 70.0);
        assert!(top > 0.05 && top < 0.35 && jump < 0.02, "ambiance {top} {jump}");
        m.music = false;
        peak(&mut m, 12.0);
        assert!(peak(&mut m, 1.0).0 < 0.001);
    }

    /// Vraie carte son : `cargo test -- --ignored vraie_carte_son` ; `CINE_WAV=fichier` enregistre aussi l'ambiance.
    #[test]
    #[ignore]
    fn vraie_carte_son() {
        let o = Out::open().expect("pas de sortie audio");
        o.mix.lock().unwrap().music = true;
        for f in [Fx::Move, Fx::Move, Fx::Ok, Fx::Back] { o.mix.lock().unwrap().hit(f); std::thread::sleep(Duration::from_millis(400)); }
        std::thread::sleep(Duration::from_secs(2));
        assert!(o.mix.lock().unwrap().level > 0.5 && !o.broken.load(Relaxed));
        if let Ok(f) = std::env::var("CINE_WAV") {
            let mut m = Mixer::new(48000.0);
            m.music = true;
            let pcm: Vec<u8> = (0..48000 * 64).flat_map(|_| { let (l, r) = m.next(); [l, r] }).flat_map(|s| ((s * 32767.0) as i16).to_le_bytes()).collect();
            std::fs::write(f, pcm).unwrap();
        }
    }
}
