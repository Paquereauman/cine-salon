use std::path::{Component, Path};
use std::sync::LazyLock;

use regex_lite::Regex;
use unicode_normalization::char::canonical_combining_class;
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Parsed {
    pub title: String,
    pub year: Option<i32>,
    pub director: Option<String>,
    pub saga: Option<String>,
    pub quality: Vec<String>,
}

const VIDEO: [&str; 13] = [
    ".mkv", ".mp4", ".avi", ".m4v", ".mov", ".wmv", ".webm", ".ts", ".m2ts", ".mpg", ".mpeg",
    ".flv", ".ogv",
];

/// « L.Anglaise » : l'apostrophe que les noms de fichiers à points font perdre.
static ELISION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b([LDJN]) ([aeiouyhàâéèêëîïôûùœ][\w]{2,})").expect("regex ELISION")
});
static EPISODE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bS\d{1,2}[ ._-]?E\d{1,3}\b|\b\d{1,2}x\d{2}\b").expect("regex EPISODE")
});
static SERIES_DIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(s[éeÉ]ries?|tv ?shows?|series tv|saison ?\d+|season ?\d+)$")
        .expect("regex SERIES_DIR")
});
static EXTRA_DIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(extras?|bonus|featurettes?|samples?|trailers?|behind the scenes|deleted scenes|interviews?|_corbeille.*)$")
        .expect("regex EXTRA_DIR")
});
static EXTRA_FILE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(^|[ ._-])(sample|trailer|bande[ ._-]annonce)$")
        .expect("regex EXTRA_FILE")
});
static YEAR_FIRST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^((?:19|20)\d{2})\s+-\s+(.+)$").expect("regex YEAR_FIRST")
});
static YEAR_PAREN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(.+?)\s*[\(\[](?:([^()\[\]]*?),\s*)?((?:19|20)\d{2})\b[^)\]]*[\)\]]")
        .expect("regex YEAR_PAREN")
});
static SAGA_DIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(.+?)\s*\((?:saga|collection|int[éeÉ]grale|trilogie)\)$")
        .expect("regex SAGA_DIR")
});
// Le lookahead de l'original est remplacé par la consommation du séparateur qui suit l'année.
static SCENE_YEAR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(.+?)[ \(\[-]+((?:19|20)\d{2})(?:[ )\]-]|$)").expect("regex SCENE_YEAR")
});
static SCENE_JUNK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[ \(\[](2160p|1080p|720p|480p|multi|french|truefrench|vostfr|vof|vff|vfi|bluray|web|webrip|web-dl|dvdrip|hdrip|remastered|x26[45]|h26[45])\b")
        .expect("regex SCENE_JUNK")
});
static SEASON_DIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bS\d{2}\b|\bsaisons?\b").expect("regex SEASON_DIR")
});
static RANK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\d{1,2}\s+-\s+").expect("regex RANK")
});
static ARTICLES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(l |d |le |la |les |un |une |des |the |a |an )").expect("regex ARTICLES")
});
static QUALITY_4K: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"2160p|\b4k|uhd").expect("regex 2160p")
});
static QUALITY_DV: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"dolby.?vision|\bdv\b").expect("regex dv")
});
static QUALITY_MULTI: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\bmulti\b").expect("regex multi")
});

fn split_stem_suffix(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

pub fn is_video(p: &Path) -> bool {
    let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let (_, suffix) = split_stem_suffix(name);
    let ext = suffix.to_lowercase();
    VIDEO.contains(&ext.as_str())
}

fn is_fold_char(c: char) -> bool {
    c.is_ascii_lowercase()
        || c.is_ascii_digit()
        || ('\u{400}'..='\u{4ff}').contains(&c)
        || ('\u{3040}'..='\u{30ff}').contains(&c)
        || ('\u{4e00}'..='\u{9fff}').contains(&c)
}

pub fn fold(s: &str) -> String {
    let replaced = s.replace('œ', "oe").replace('Œ', "oe").replace('æ', "ae");
    let decomposed = replaced
        .nfkd()
        .filter(|c| canonical_combining_class(*c) == 0)
        .collect::<String>()
        .to_lowercase();
    let mut out = String::new();
    let mut gap = false;
    for c in decomposed.chars() {
        if is_fold_char(c) {
            if gap && !out.is_empty() {
                out.push(' ');
            }
            gap = false;
            out.push(c);
        } else {
            gap = true;
        }
    }
    out
}

pub fn sort_key(title: &str) -> String {
    let f = fold(title);
    let out = match ARTICLES.find(&f) {
        Some(m) => f[m.end()..].to_string(),
        None => String::new(),
    };
    if out.is_empty() { f } else { out }
}

pub fn letter(title: &str) -> char {
    match sort_key(title).chars().next() {
        Some(c) if c.is_ascii_alphabetic() => c.to_ascii_uppercase(),
        _ => '#',
    }
}

fn structured(name: &str) -> Option<(String, i32, Option<String>)> {
    if let Some(cap) = YEAR_FIRST.captures(name) {
        let g1 = cap.get(1)?;
        let g2 = cap.get(2)?;
        let year: i32 = g1.as_str().parse().ok()?;
        return Some((g2.as_str().trim().to_string(), year, None));
    }
    if let Some(cap) = YEAR_PAREN.captures(name) {
        let g1 = cap.get(1)?;
        let g3 = cap.get(3)?;
        let year: i32 = g3.as_str().parse().ok()?;
        let director = cap
            .get(2)
            .map(|m| m.as_str().trim())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        return Some((
            g1.as_str().trim_matches(|c: char| c == ' ' || c == '.').to_string(),
            year,
            director,
        ));
    }
    None
}

fn guess(stem: &str) -> (String, Option<i32>, Option<String>) {
    let mut replaced = String::with_capacity(stem.len());
    let mut in_run = false;
    for c in stem.chars() {
        if c == '.' || c == '_' {
            if !in_run {
                replaced.push(' ');
                in_run = true;
            }
        } else {
            in_run = false;
            replaced.push(c);
        }
    }
    let mut text = replaced.trim().to_string();
    if let Some(cap) = SCENE_YEAR.captures(&text) {
        if let (Some(g1), Some(g2)) = (cap.get(1), cap.get(2)) {
            if let Ok(year) = g2.as_str().parse::<i32>() {
                let title = g1
                    .as_str()
                    .trim_matches(|c: char| c == ' ' || c == '-')
                    .to_string();
                return (title, Some(year), None);
            }
        }
    }
    if let Some(m) = SCENE_JUNK.find(&text) {
        let start = m.start();
        if text[..start].chars().count() > 1 {
            text.truncate(start);
        }
    }
    let title = text
        .trim_matches(|c: char| matches!(c, ' ' | '-' | '[' | '('))
        .to_string();
    (title, None, None)
}

pub fn quality(name: &str) -> Vec<String> {
    let n = name.to_lowercase();
    let mut out = Vec::new();
    if QUALITY_4K.is_match(&n) {
        out.push("4K".to_string());
    } else if n.contains("1080p") {
        out.push("1080p".to_string());
    } else if n.contains("720p") {
        out.push("720p".to_string());
    }
    if QUALITY_DV.is_match(&n) {
        out.push("Dolby Vision".to_string());
    } else if n.contains("hdr") {
        out.push("HDR".to_string());
    }
    if QUALITY_MULTI.is_match(&n) {
        out.push("Multi".to_string());
    } else if n.contains("vostfr") || n.contains("vofstfr") {
        out.push("VOSTFR".to_string());
    }
    out
}

fn dirs_of(rel: &Path) -> Vec<String> {
    match rel.parent() {
        Some(parent) => parent
            .components()
            .filter_map(|c| match c {
                Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
                Component::ParentDir => Some("..".to_string()),
                Component::RootDir => Some(std::path::MAIN_SEPARATOR.to_string()),
                Component::Prefix(p) => Some(p.as_os_str().to_string_lossy().into_owned()),
                Component::CurDir => None,
            })
            .collect(),
        None => Vec::new(),
    }
}

fn is_saga_parent(d: &str) -> bool {
    matches!(fold(d).as_str(), "sagas" | "saga")
}

fn is_director_parent(d: &str) -> bool {
    matches!(fold(d).as_str(), "realisateurs" | "realisateur")
}

pub fn parse(rel: &Path, size: Option<u64>) -> Option<Parsed> {
    let fname = rel.file_name()?.to_str()?;
    let (stem, suffix) = split_stem_suffix(fname);
    let ext = suffix.to_lowercase();
    if !VIDEO.contains(&ext.as_str()) || stem.starts_with('.') {
        return None;
    }
    if EPISODE.is_match(stem)
        || EXTRA_FILE.is_match(stem)
        || matches!(fold(stem).as_str(), "sample" | "trailer")
    {
        return None;
    }
    let dirs = dirs_of(rel);
    if dirs
        .iter()
        .any(|d| SERIES_DIR.is_match(d) || EXTRA_DIR.is_match(d) || SEASON_DIR.is_match(d))
    {
        return None;
    }
    if let Some(s) = size {
        if s < 20 * 1024 * 1024 {
            return None;
        }
    }

    let parent = dirs.last().map(String::as_str).unwrap_or("");
    let own = structured(stem);
    let up = if parent.is_empty() { None } else { structured(parent) };
    let (mut title, mut year, mut director) = match own.clone().or_else(|| up.clone()) {
        Some((t, y, d)) => (t, Some(y), d),
        None => guess(stem),
    };
    if own.is_none() && up.is_none() && year.is_none() && !parent.is_empty() {
        let (t2, y2, _) = guess(parent);
        if let Some(y) = y2 {
            title = t2;
            year = Some(y);
        }
    }
    if own.is_some() && up.is_some() && director.is_none() {
        director = up.as_ref().and_then(|u| u.2.clone());
    }

    let mut saga = None;
    for (i, d) in dirs.iter().enumerate() {
        if let Some(cap) = SAGA_DIR.captures(d) {
            if let Some(g1) = cap.get(1) {
                saga = Some(g1.as_str().trim().to_string());
            }
        } else if i > 0 && is_saga_parent(&dirs[i - 1]) {
            saga = Some(d.clone());
        } else if i > 0 && is_director_parent(&dirs[i - 1]) {
            if director.is_none() {
                director = Some(d.clone());
            }
        }
    }
    let stripped = title.trim();
    let ranked = match RANK.find(stripped) {
        Some(m) => stripped[m.end()..].to_string(),
        None => stripped.to_string(),
    };
    if !ranked.is_empty() {
        title = ranked;
    }
    let title = ELISION.replace_all(&title, "$1'$2").into_owned();
    Some(Parsed {
        title,
        year,
        director,
        saga,
        quality: quality(&format!("{stem} {parent}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn p(rel: &str) -> Parsed {
        parse(Path::new(rel), None).expect("film attendu")
    }

    #[test]
    fn apostrophes_retrouvees() {
        assert_eq!(p("L.Anglaise.et.le.Duc.2001.VOF.720p.mkv").title, "L'Anglaise et le Duc");
        assert_eq!(p("La.Femme.De.L.Aviateur.1981.mkv").title, "La Femme De L'Aviateur");
        assert_eq!(p("L.A.Confidential.1997.mkv").title, "L A Confidential");
    }

    #[test]
    fn dossier_realisateur() {
        let r = p("Réalisateurs/Claude Chabrol/1970 - Le Boucher/Le.Boucher.MULTI.VFF.1080p.mkv");
        assert_eq!(r.title, "Le Boucher");
        assert_eq!(r.year, Some(1970));
        assert_eq!(r.director.as_deref(), Some("Claude Chabrol"));
        assert_eq!(r.quality, vec!["1080p", "Multi"]);
    }

    #[test]
    fn annee_dans_le_nom() {
        let r = p("Belle.de.Jour.1967.StudioCanal.Restauration.2017.VOF.1080p.mkv");
        assert_eq!(r.title, "Belle de Jour");
        assert_eq!(r.year, Some(1967));
    }

    #[test]
    fn annee_avant_titre() {
        let r = p("Hero- 2002-Multi-BluRay HDLight 1080p-x264.mkv");
        assert_eq!(r.title, "Hero");
        assert_eq!(r.year, Some(2002));
    }

    #[test]
    fn titre_et_annee_entre_parentheses() {
        let r = p("Blade Runner 2049 (2017)/Blade Runner 2049 (2017).mkv");
        assert_eq!(r.title, "Blade Runner 2049");
        assert_eq!(r.year, Some(2017));
    }

    #[test]
    fn saga_dossier() {
        let r = p("Sagas/Dune/2021 - Dune.mkv");
        assert_eq!(r.title, "Dune");
        assert_eq!(r.year, Some(2021));
        assert_eq!(r.saga.as_deref(), Some("Dune"));
    }

    #[test]
    fn restauration_dans_parentheses() {
        let r = p("La Ceremonie (1995, Restauré) VOFSTFR.mkv");
        assert_eq!(r.title, "La Ceremonie");
        assert_eq!(r.year, Some(1995));
    }

    #[test]
    fn saga_accentuee() {
        let r = p("Astérix (Saga)/Astérix - Le Domaine des dieux (2014)/x.mkv");
        assert_eq!(r.title, "Astérix - Le Domaine des dieux");
        assert_eq!(r.year, Some(2014));
        assert_eq!(r.saga.as_deref(), Some("Astérix"));
    }

    #[test]
    fn episodes_et_extras_ignores() {
        assert!(parse(Path::new("Séries/Malcolm/Malcolm.S01E02.mkv"), None).is_none());
        assert!(parse(Path::new("Film (2000)/Sample/a.mkv"), None).is_none());
    }

    #[test]
    fn tri_et_lettre() {
        assert_eq!(sort_key("Le Boucher"), "boucher");
        assert_eq!(letter("L'Âge d'or"), 'A');
        assert_eq!(letter("300"), '#');
    }
}