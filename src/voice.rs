//! Calage d'un sous-titre à l'oreille : on repère dans quelques extraits du film les moments où ça parle,
//! et on cherche la vitesse et le décalage qui font tomber les répliques dessus. Aucune transcription, donc toutes les langues.
use crate::mpv;
use crate::subs::SPEEDS;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

pub const RATE: usize = 8000;
const LENGTH: f64 = 60.0;
/// Pas de la courbe de parole, et décalage maximal cherché de chaque côté (en pas).
const STEP: f64 = 0.05;
const REACH: usize = 1200;
/// La voix précède un peu l'instant où la courbe réagit.
const LATE: f64 = 0.1;

/// Un extrait : son début dans le film (secondes) et sa courbe de parole, vingt valeurs par seconde.
#[derive(Clone, Debug, PartialEq)]
pub struct Extract { pub at: f64, pub curve: Vec<f32> }

#[derive(Clone, Copy, Debug)]
pub struct Heard {
    pub speed: f64,
    pub shift: f64,
    /// Hauteur du pic au-dessus du bruit, sur tout le film puis dans le tiers le moins bon.
    pub peak: f64,
    pub part: f64,
}
impl Heard {
    /// Mesuré sur 14 films : 5,2 au plus avec les sous-titres d'un autre film, 7 à 30 avec les bons.
    pub fn sure(&self) -> bool { self.peak >= 6.0 && self.part >= 3.0 }
    pub fn maybe(&self) -> bool { self.peak >= 4.5 }
}

fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 { j ^= bit; bit >>= 1 }
        j |= bit;
        if i < j { re.swap(i, j); im.swap(i, j) }
    }
    let mut len = 2;
    while len <= n {
        let (s, c) = (-std::f32::consts::TAU / len as f32).sin_cos();
        for start in (0..n).step_by(len) {
            let (mut wr, mut wi) = (1.0f32, 0.0f32);
            for a in start..start + len / 2 {
                let b = a + len / 2;
                let (tr, ti) = (re[b] * wr - im[b] * wi, re[b] * wi + im[b] * wr);
                (re[b], im[b]) = (re[a] - tr, im[a] - ti);
                re[a] += tr;
                im[a] += ti;
                (wr, wi) = (wr * c - wi * s, wr * s + wi * c);
            }
        }
        len *= 2;
    }
}

/// Moyenne glissante sur `k` valeurs de chaque côté, raccourcie aux bords.
fn smooth(v: &[f64], k: usize) -> Vec<f64> {
    let mut sum = vec![0.0];
    for x in v { sum.push(sum[sum.len() - 1] + x) }
    (0..v.len()).map(|i| { let (a, b) = (i.saturating_sub(k), (i + k + 1).min(v.len())); (sum[b] - sum[a]) / (b - a) as f64 }).collect()
}

/// Courbe de parole : force du son entre 250 et 3500 Hz, plus son agitation (les syllabes), comparées aux secondes voisines.
pub fn curve(pcm: &[i16]) -> Vec<f32> {
    let window: Vec<f32> = (0..240).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / 239.0).cos()).collect();
    let loud: Vec<f64> = pcm.windows(240).step_by(80).map(|w| {
        let (mut re, mut im) = ([0f32; 512], [0f32; 512]);
        for i in 0..240 { re[i] = w[i] as f32 * window[i] }
        fft(&mut re, &mut im);
        ((17..224).map(|k| (re[k] * re[k] + im[k] * im[k]) as f64).sum::<f64>() + 1e3).ln()
    }).collect();
    let (mean, square) = (smooth(&loud, 25), smooth(&loud.iter().map(|x| x * x).collect::<Vec<_>>(), 25));
    let raw: Vec<f64> = (0..loud.len()).map(|i| loud[i] + 1.5 * (square[i] - mean[i] * mean[i]).max(0.0).sqrt()).collect();
    let slow: Vec<f64> = raw.chunks_exact(5).map(|c| c.iter().sum::<f64>() / 5.0).collect();
    if slow.is_empty() { return vec![] }
    let around = smooth(&slow, 200);
    let mut v: Vec<f64> = slow.iter().zip(&around).map(|(a, b)| a - b).collect();
    let avg = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let m = avg(&v);
    let dev = (v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / v.len() as f64).sqrt() + 0.15;
    for x in &mut v { *x = (*x / dev).clamp(-2.5, 2.5) }
    let m = avg(&v);
    v.iter().map(|x| (x - m) as f32).collect()
}

/// Accord entre un extrait et les répliques, pour chaque décalage de -60 à +60 s.
fn agree(e: &Extract, spans: &[(f64, f64)], speed: f64) -> Vec<f32> {
    let n = e.curve.len();
    let start = e.at - REACH as f64 * STEP;
    let mut on = vec![0f32; n + 2 * REACH];
    for (a, b) in spans {
        let at = |t: f64| (((t * speed - start) / STEP).max(0.0) as usize).min(on.len());
        let (a, b) = (at(*a), at(*b));
        if a < b { on[a..b].fill(1.0) }
    }
    let mut said: f32 = on[..n].iter().sum();
    (0..=2 * REACH).map(|i| {
        if i > 0 { said += on.get(i + n - 1).copied().unwrap_or(0.0) - on[i - 1] }
        let part = said / n as f32;
        let end = (i + n).min(on.len());
        on[i..end].iter().zip(&e.curve).map(|(a, b)| a * b).sum::<f32>() / n as f32 / (part * (1.0 - part)).max(0.02).sqrt()
    }).collect()
}

/// Somme lissée sur un tiers de seconde : les répliques ne s'affichent pas pile sur la voix.
fn total(rows: &[&Vec<f32>]) -> Vec<f64> {
    let sum: Vec<f64> = (0..=2 * REACH).map(|i| rows.iter().map(|r| r[i] as f64).sum::<f64>() / (rows.len() as f64).sqrt()).collect();
    smooth(&sum, 3)
}
/// Milieu et dispersion habituels.
fn noise(mut v: Vec<f64>) -> (f64, f64) {
    v.sort_by(f64::total_cmp);
    let mid = v[v.len() / 2];
    for x in &mut v { *x = (*x - mid).abs() }
    v.sort_by(f64::total_cmp);
    (mid, (v[v.len() / 2] * 1.4826).max(1e-6))
}

/// Meilleur calage du sous-titre sur les extraits, avec sa netteté.
pub fn compare(extracts: &[Extract], spans: &[(f64, f64)]) -> Option<Heard> {
    let extracts: Vec<&Extract> = extracts.iter().filter(|e| e.curve.len() > 400).collect();
    if extracts.len() < 6 || spans.len() < 60 { return None }
    let tries: Vec<(f64, Vec<Vec<f32>>, Vec<f64>)> = SPEEDS.iter().map(|k| {
        let rows: Vec<Vec<f32>> = extracts.iter().map(|e| agree(e, spans, *k)).collect();
        let sum = total(&rows.iter().collect::<Vec<_>>());
        (*k, rows, sum)
    }).collect();
    let top = |v: &[f64]| (0..v.len()).max_by(|a, b| v[*a].total_cmp(&v[*b])).unwrap_or(0);
    let (speed, rows, sum) = tries.iter().max_by(|a, b| a.2[top(&a.2)].total_cmp(&b.2[top(&b.2)]))?;
    let best = top(sum);
    let away = |k: f64, i: usize| (k - speed).abs() > 0.0025 || i.abs_diff(best) > 140;
    let (mid, dev) = noise(tries.iter().flat_map(|(k, _, s)| s.iter().enumerate().filter(move |(i, _)| away(*k, *i)).map(|(_, v)| *v)).collect());
    let part = rows.chunks(rows.len().div_ceil(3)).map(|third| {
        let s = total(&third.iter().collect::<Vec<_>>());
        let high = s[best.saturating_sub(10)..(best + 11).min(s.len())].iter().copied().fold(f64::MIN, f64::max);
        let (mid, dev) = noise(s);
        (high - mid) / dev
    }).fold(f64::MAX, f64::min);
    Some(Heard { speed: *speed, shift: (REACH as f64 - best as f64) * STEP + LATE, peak: (sum[best] - mid) / dev, part })
}

/// Places des extraits : douze réparties sur tout le film, puis huit autres entre elles.
pub const FIRST: usize = 12;
pub const ALL: usize = 20;
fn place(i: usize, duration: f64) -> f64 {
    let f = if i < FIRST { i as f64 / 11.0 } else { ((i - FIRST) as f64 * 1.375 + 0.5) / 11.0 };
    duration * (0.05 + 0.86 * f)
}

/// Écoute les extraits qui manquent dans `have`, deux à la fois pour ne pas gêner la lecture du film.
pub fn listen(file: &Path, duration: f64, center: bool, have: &mut Vec<Extract>, count: usize) {
    if duration < 600.0 { return }
    let (next, got) = (AtomicUsize::new(have.len()), Mutex::new(vec![]));
    std::thread::scope(|s| for _ in 0..2 {
        s.spawn(|| loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= count { return }
            let at = place(i, duration);
            let curve = mpv::hear(file, at, LENGTH, center, RATE).filter(|p| !p.is_empty())
                .or_else(|| center.then(|| mpv::hear(file, at, LENGTH, false, RATE)).flatten()).map(|p| curve(&p)).unwrap_or_default();
            got.lock().unwrap().push((i, Extract { at, curve }));
        });
    });
    let mut got = got.into_inner().unwrap();
    got.sort_by_key(|g| g.0);
    have.extend(got.into_iter().map(|g| g.1));
}

/// Les courbes sont gardées (une vingtaine de Ko par film) : le film n'est écouté qu'une fois.
pub fn load(path: &Path) -> Vec<Extract> {
    let Ok(b) = std::fs::read(path) else { return vec![] };
    let mut out = vec![];
    let mut b = &b[..];
    while b.len() >= 12 {
        let (at, n) = (f64::from_le_bytes(b[..8].try_into().unwrap()), u32::from_le_bytes(b[8..12].try_into().unwrap()) as usize);
        let Some(v) = b.get(12..12usize.saturating_add(n)) else { return vec![] };
        out.push(Extract { at, curve: v.iter().map(|x| *x as i8 as f32 / 25.0).collect() });
        b = &b[12 + n..];
    }
    out
}
pub fn store(path: &Path, extracts: &[Extract]) {
    let mut b = vec![];
    for e in extracts {
        b.extend(e.at.to_le_bytes());
        b.extend((e.curve.len() as u32).to_le_bytes());
        b.extend(e.curve.iter().map(|x| (x * 25.0).round().clamp(-127.0, 127.0) as i8 as u8));
    }
    if let Some(d) = path.parent() { let _ = std::fs::create_dir_all(d); }
    let _ = std::fs::write(path, b);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Du bruit continu, avec des syllabes pendant les répliques.
    fn sound(at: f64, spans: &[(f64, f64)]) -> Vec<i16> {
        let mut x = 7u64;
        (0..RATE * 60).map(|i| {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let t = at + i as f64 / RATE as f64;
            let talk = spans.iter().any(|(a, b)| t >= *a && t < *b) && (t * 4.0).fract() < 0.6;
            (((x >> 48) as f64 / 65536.0 - 0.5) * if talk { 9000.0 } else { 900.0 }) as i16
        }).collect()
    }
    fn lines(seed: u64) -> Vec<(f64, f64)> {
        let (mut x, mut t) = (seed, 30.0);
        (0..900).map(|_| {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            t += 2.0 + (x >> 40) as f64 / 16_777_216.0 * 8.0;
            (t, t + 1.2 + (x >> 20 & 0xFFFF) as f64 / 65536.0)
        }).collect()
    }

    #[test]
    fn calage_a_l_oreille() {
        let film = lines(3);
        let ex: Vec<Extract> = (0..FIRST).map(|i| { let at = place(i, 5400.0); Extract { at, curve: curve(&sound(at, &film)) } }).collect();
        let k = 25.0 / 24.0;
        let subs: Vec<(f64, f64)> = film.iter().map(|(a, b)| ((a - 9.0) / k, (b - 9.0) / k)).collect();
        let h = compare(&ex, &subs).unwrap();
        assert!(h.sure() && h.speed == k && (h.shift - 9.0).abs() < 0.4, "{h:?}");
        let h = compare(&ex, &lines(8)).unwrap();
        assert!(!h.sure(), "{h:?}");
        assert!(compare(&ex[..3], &subs).is_none());

        let p = std::env::temp_dir().join(format!("cine-voix-{}", std::process::id()));
        store(&p, &ex);
        let back = load(&p);
        assert!(back.len() == ex.len() && back[5].at == ex[5].at && back[5].curve.iter().zip(&ex[5].curve).all(|(a, b)| (a - b).abs() < 0.03));
        std::fs::write(&p, [1u8; 30]).unwrap();
        assert!(load(&p).is_empty());
        let _ = std::fs::remove_file(p);
    }

    /// Réglage : `CINE_BANC` contient `<imdb>-<n>.raw` (instant en f64 puis s16 à 8 kHz) et les `<imdb>.<id>.<langue>.srt`.
    #[test]
    #[ignore]
    fn banc() {
        let dir = std::path::PathBuf::from(std::env::var("CINE_BANC").unwrap());
        let count: usize = std::env::var("CINE_EXTRAITS").unwrap().parse().unwrap();
        let mut films = std::collections::BTreeMap::<String, Vec<Extract>>::new();
        let mut subs = vec![];
        let mut names: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).collect();
        names.sort();
        for p in names {
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            if let Some((film, n)) = name.strip_suffix(".raw").and_then(|n| n.split_once('-')) {
                let n: usize = n.parse().unwrap();
                if !(0..count).any(|i| (i as f64 * 15.0 / (count - 1) as f64).round() as usize == n) { continue }
                let b = std::fs::read(&p).unwrap();
                let pcm: Vec<i16> = b[8..].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
                films.entry(film.into()).or_default().push(Extract { at: f64::from_le_bytes(b[..8].try_into().unwrap()), curve: curve(&pcm) });
            } else if name.ends_with(".srt") { subs.push((name, crate::subs::spans(&std::fs::read_to_string(&p).unwrap()))) }
        }
        for v in films.values_mut() { v.sort_by(|a, b| a.at.total_cmp(&b.at)) }
        let jobs: Vec<(&String, &Vec<Extract>, &(String, Vec<(f64, f64)>))> = films.iter().flat_map(|(f, e)| subs.iter().map(move |s| (f, e, s))).collect();
        let next = AtomicUsize::new(0);
        std::thread::scope(|s| for _ in 0..8 { s.spawn(|| loop {
            let Some((film, ex, (name, spans))) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) else { return };
            if let Some(h) = compare(ex, spans) { println!("BANC {film} {name} {:.5} {:.2} {:.2} {:.2}", h.speed, h.shift, h.peak, h.part) }
        }); });
    }
}
