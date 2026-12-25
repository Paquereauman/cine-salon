//! Instants des sous-titres intégrés d'un MKV, lus dans son index (« Cues ») : quelques Mo au plus, jamais le film entier.
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

const SEGMENT: u32 = 0x1853_8067;
const CUES: u32 = 0x1C53_BB6B;
const MAX: u64 = 48 << 20;

/// Entier à longueur variable ; `id` garde le bit de longueur. `u64::MAX` = taille inconnue.
fn vint(r: &mut impl Read, id: bool) -> Option<u64> {
    let mut b = [0u8; 1];
    r.read_exact(&mut b).ok()?;
    let n = b[0].leading_zeros() as usize;
    if n > 7 { return None }
    let mut v = if id { b[0] as u64 } else { (b[0] & (0x7Fu8 >> n)) as u64 };
    for _ in 0..n { r.read_exact(&mut b).ok()?; v = v << 8 | b[0] as u64 }
    Some(if !id && v == (1u64 << (7 * (n + 1))) - 1 { u64::MAX } else { v })
}
fn head(r: &mut impl Read) -> Option<(u32, u64)> { Some((vint(r, true)? as u32, vint(r, false)?)) }
fn children(mut b: &[u8]) -> Vec<(u32, &[u8])> {
    let mut out = vec![];
    while let Some((id, size)) = head(&mut b) {
        let (a, rest) = b.split_at((size.min(b.len() as u64)) as usize);
        out.push((id, a));
        b = rest;
    }
    out
}
fn number(b: &[u8]) -> u64 { b.iter().take(8).fold(0, |v, c| v << 8 | *c as u64) }
fn child(b: &[u8], id: u32) -> Option<u64> { children(b).iter().find(|c| c.0 == id).map(|c| number(c.1)) }

/// Une liste d'instants (en secondes, triés) par piste de sous-titres, pistes de texte d'abord.
pub fn subtitle_times(path: &Path) -> Option<Vec<Vec<f64>>> {
    let mut f = BufReader::new(File::open(path).ok()?);
    let (id, size) = head(&mut f)?;
    if id != 0x1A45_DFA3 || size > 4096 { return None }
    f.seek(SeekFrom::Current(size as i64)).ok()?;
    if head(&mut f)?.0 != SEGMENT { return None }
    let base = f.stream_position().ok()?;
    let read = |f: &mut BufReader<File>, n: u64| -> Option<Vec<u8>> {
        if n > MAX { return None }
        let mut b = vec![];
        f.take(n).read_to_end(&mut b).ok()?;
        (b.len() as u64 == n).then_some(b)
    };
    let (mut at_cues, mut scale, mut tracks, mut cues) = (None, 1_000_000u64, vec![], None);
    while let Some((id, size)) = head(&mut f) {
        if id == 0x1F43_B675 || size == u64::MAX { break }        // premier bloc d'images
        let at = f.stream_position().ok()?;
        match id {
            0x114D_9B74 => for (_, s) in children(&read(&mut f, size)?).iter().filter(|c| c.0 == 0x4DBB) {
                if child(s, 0x53AB) == Some(CUES as u64) { at_cues = child(s, 0x53AC) }
            },
            0x1549_A966 => scale = child(&read(&mut f, size)?, 0x2AD7B1).unwrap_or(scale),
            0x1654_AE6B => for (_, t) in children(&read(&mut f, size)?).iter().filter(|c| c.0 == 0xAE) {
                if child(t, 0x83) != Some(17) { continue }
                let text = children(t).iter().any(|c| c.0 == 0x86 && c.1.starts_with(b"S_TEXT"));
                tracks.push((!text, child(t, 0xD7)?));
            },
            CUES => cues = Some(read(&mut f, size)?),
            _ => {}
        }
        f.seek(SeekFrom::Start(at.checked_add(size)?)).ok()?;
    }
    if tracks.is_empty() { return None }
    if cues.is_none() {
        f.seek(SeekFrom::Start(base.checked_add(at_cues?)?)).ok()?;
        let (id, size) = head(&mut f)?;
        if id == CUES { cues = Some(read(&mut f, size)?) }
    }
    let mut times: HashMap<u64, Vec<f64>> = HashMap::new();
    for (_, point) in children(&cues?).iter().filter(|c| c.0 == 0xBB) {
        let Some(t) = child(point, 0xB3) else { continue };
        for (_, p) in children(point).iter().filter(|c| c.0 == 0xB7) {
            if let Some(k) = child(p, 0xF7) { times.entry(k).or_default().push(t as f64 * scale as f64 / 1e9) }
        }
    }
    tracks.sort();
    Some(tracks.iter().filter_map(|(_, k)| times.remove(k)).map(|mut v| { v.sort_by(f64::total_cmp); v }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn el(id: &[u8], body: &[u8]) -> Vec<u8> {
        let mut v = id.to_vec();
        v.extend([0x40 | (body.len() >> 8) as u8, body.len() as u8]);
        v.extend(body);
        v
    }

    /// `CINE_FILM=film.mkv cargo test -- --ignored --nocapture instants_du_film`
    #[test]
    #[ignore]
    fn instants_du_film() {
        let t = std::time::Instant::now();
        let v = subtitle_times(Path::new(&std::env::var("CINE_FILM").unwrap()));
        eprintln!("en {:.1} s", t.elapsed().as_secs_f64());
        println!("INSTANTS {}", serde_json::json!(v));
    }

    #[test]
    fn index_du_mkv() {
        let track = |n: u8, kind: u8, codec: &[u8]| el(&[0xAE], &[el(&[0xD7], &[n]), el(&[0x83], &[kind]), el(&[0x86], codec)].concat());
        let cue = |t: u8, n: u8| el(&[0xBB], &[el(&[0xB3], &[t, 0]), el(&[0xB7], &el(&[0xF7], &[n]))].concat());
        let body = [el(&[0x16, 0x54, 0xAE, 0x6B], &[track(1, 1, b"V_X"), track(2, 17, b"S_HDMV/PGS"), track(3, 17, b"S_TEXT/UTF8")].concat()),
            el(&[0x1C, 0x53, 0xBB, 0x6B], &[cue(1, 1), cue(4, 3), cue(2, 3), cue(3, 2)].concat())].concat();
        let file = [el(&[0x1A, 0x45, 0xDF, 0xA3], b""), el(&[0x18, 0x53, 0x80, 0x67], &body)].concat();
        let p = std::env::temp_dir().join(format!("cine-mkv-{}.mkv", std::process::id()));
        std::fs::write(&p, &file).unwrap();
        assert_eq!(subtitle_times(&p), Some(vec![vec![0.512, 1.024], vec![0.768]]));
        std::fs::write(&p, &file[..file.len() - 9]).unwrap();       // fichier coupé : pas de plantage
        subtitle_times(&p);
        std::fs::write(&p, b"pas un mkv du tout").unwrap();
        assert_eq!(subtitle_times(&p), None);
        let _ = std::fs::remove_file(p);
    }
}
