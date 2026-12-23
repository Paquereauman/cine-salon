//! Affiches, résumés, réalisateurs, sagas.
//! Cinemeta (catalogue public, sans clé) : identification, affiche, fond, note, durée.
//! TMDB (clé gratuite, facultative) : résumé et affiche en français, saga officielle, photo du réalisateur.
use crate::names::fold;
use crate::store::{hash, img_path};
use regex_lite::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::LazyLock;
use std::time::Duration;

const CINEMETA: &str = "https://v3-cinemeta.strem.io";
const TMDB: &str = "https://api.themoviedb.org/3";
const TMDB_IMG: &str = "https://image.tmdb.org/t/p/";
static BEHIND: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)coulisses|making[ -]of|behind the scenes|tournage").unwrap());
static SAGA_TAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\s*[-–(]*\s*(?:la )?(?:saga|collection)\)?$").unwrap());

#[derive(Clone, Debug)]
pub struct Found {
    pub imdb: String,
    pub title: String,
    pub year: Option<i32>,
    pub poster: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Person {
    pub name: String,
    pub photo: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Fiche {
    pub imdb: Option<String>,
    pub name: String,
    pub title_fr: Option<String>,
    pub year: Option<i32>,
    pub directors: Vec<Person>,
    pub cast: Vec<String>,
    pub genres: Vec<String>,
    pub saga: Option<String>,
    pub rating: Option<f32>,
    pub runtime: Option<u32>,
    pub plot: String,
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    pub tmdb: bool,
}

#[derive(Debug)]
pub enum MetaError {
    /// Accès refusé : inutile d'insister.
    Refused(String),
    Net(String),
}
impl std::fmt::Display for MetaError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            MetaError::Refused(h) => write!(f, "{h} refuse l'accès (clé TMDB à vérifier ?)"),
            MetaError::Net(h) => write!(f, "{h} ne répond pas"),
        }
    }
}
type Res<T> = Result<T, MetaError>;

fn genre_fr(g: &str) -> &str {
    match g {
        "Adventure" => "Aventure", "Biography" => "Biographie", "Comedy" => "Comédie", "Crime" => "Policier",
        "Documentary" => "Documentaire", "Drama" => "Drame", "Family" => "Famille", "Fantasy" => "Fantastique",
        "History" => "Histoire", "Horror" => "Horreur", "Music" => "Musique", "Musical" => "Comédie musicale",
        "Mystery" => "Mystère", "Sci-Fi" => "Science-fiction", "War" => "Guerre", _ => g,
    }
}

/// Ressemblance de deux titres, de 0 à 1 (plus longs morceaux communs).
fn similarity(a: &str, b: &str) -> f64 {
    let (a, b): (Vec<char>, Vec<char>) = (fold(a).chars().collect(), fold(b).chars().collect());
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    fn matching(a: &[char], b: &[char]) -> usize {
        let (mut best, mut ai, mut bi) = (0, 0, 0);
        let mut prev = vec![0usize; b.len() + 1];
        for i in 0..a.len() {
            let mut row = vec![0usize; b.len() + 1];
            for j in 0..b.len() {
                if a[i] == b[j] {
                    row[j + 1] = prev[j] + 1;
                    if row[j + 1] > best {
                        (best, ai, bi) = (row[j + 1], i + 1 - row[j + 1], j + 1 - row[j + 1]);
                    }
                }
            }
            prev = row;
        }
        if best == 0 { 0 } else { best + matching(&a[..ai], &b[..bi]) + matching(&a[ai + best..], &b[bi + best..]) }
    }
    2.0 * matching(&a, &b) as f64 / (a.len() + b.len()) as f64
}

fn short_plot(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= 520 {
        return text;
    }
    let cut: String = text.chars().take(520).collect();
    match [". ", "! ", "? "].iter().filter_map(|e| cut.rfind(e)).max() {
        Some(end) if end > 120 => cut[..end + 1].to_string(),
        _ => format!("{}…", cut.rsplit_once(' ').map_or(cut.as_str(), |x| x.0)),
    }
}

fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}
fn texts(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(text).collect()).unwrap_or_default()
}
fn lead_number(v: &Value) -> Option<i32> {
    let s = v.as_str().map(String::from).or_else(|| v.as_i64().map(|n| n.to_string()))?;
    s.chars().take_while(char::is_ascii_digit).collect::<String>().parse().ok()
}
fn year_of(m: &Value) -> Option<i32> {
    lead_number(&m["releaseInfo"]).or_else(|| lead_number(&m["year"]))
}

pub fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

pub struct Meta {
    http: ureq::Agent,
    pub key: String,
}

impl Meta {
    pub fn new(key: &str) -> Self {
        let http = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .http_status_as_error(false)
            .user_agent("CineSalon/1.0 (personal media library)")
            .build().new_agent();
        Meta { http, key: key.trim().to_string() }
    }

    fn json(&self, url: &str, bearer: Option<&str>) -> Res<Value> {
        let host = url.split('/').nth(2).unwrap_or("").to_string();
        for attempt in 0..3u32 {
            let mut wait = 1u64 << attempt;
            let mut req = self.http.get(url);
            if let Some(b) = bearer {
                req = req.header("Authorization", format!("Bearer {b}"));
            }
            if let Ok(mut r) = req.call() {
                match r.status().as_u16() {
                    200 => if let Ok(v) = r.body_mut().read_json::<Value>() { return Ok(v) },
                    404 => return Ok(Value::Null),
                    401 | 403 => return Err(MetaError::Refused(host)),
                    _ => if let Some(s) = r.headers().get("retry-after").and_then(|h| h.to_str().ok()?.parse::<u64>().ok()) { wait = s.min(30) },
                }
            }
            if attempt < 2 {
                std::thread::sleep(Duration::from_secs(wait));
            }
        }
        Err(MetaError::Net(host))
    }

    // ---------- identification ----------
    pub fn search(&self, query: &str) -> Res<Vec<Found>> {
        let d = self.json(&format!("{CINEMETA}/catalog/movie/top/search={}.json", encode(query)), None)?;
        Ok(d["metas"].as_array().map(|a| a.iter().filter_map(|m| {
            let (imdb, title) = (text(&m["id"])?, text(&m["name"])?);
            (imdb.starts_with("tt") && !BEHIND.is_match(&title)).then(|| Found { imdb, title, year: year_of(m), poster: text(&m["poster"]) })
        }).collect()).unwrap_or_default())
    }

    /// Le moteur connaît les titres français : son ordre compte, l'année tranche.
    fn pick(found: &[Found], titles: &[String], year: Option<i32>) -> Option<Found> {
        let (mut best, mut top) = (None, 0.0);
        for (rank, m) in found.iter().take(12).enumerate() {
            let sim = titles.iter().map(|t| similarity(t, &m.title)).fold(0.0, f64::max);
            let mut score = sim * 0.6 + (0.5 - rank as f64 * 0.08).max(0.0);
            match (year, m.year) {
                (Some(a), Some(b)) => match (a - b).abs() {
                    0 => score += 0.5, 1 => score += 0.35, 2 => score += 0.1, _ => continue,
                },
                _ => if sim < 0.85 && rank > 0 { continue },
            }
            if score > top {
                (best, top) = (Some(m.clone()), score);
            }
        }
        best
    }

    pub fn identify(&self, title: &str, year: Option<i32>, saga: Option<&str>) -> Res<Option<String>> {
        let mut tries = vec![title.to_string()];
        if let Some(s) = saga {
            if !fold(title).contains(&fold(s)) { tries.push(format!("{s} {title}")) }
        }
        if let Some(t) = title.strip_suffix(" 1") { tries.push(t.into()) }
        let words: Vec<&str> = title.split_whitespace().collect();
        for cut in 1..=2 {                       // mots parasites en fin de titre
            if words.len() >= cut + 2 { tries.push(words[..words.len() - cut].join(" ")) }
        }
        if let Some((_, t)) = title.split_once(" - ") { tries.push(t.into()) }
        let mut done: Vec<&String> = vec![];
        for t in &tries {
            if done.contains(&t) { continue }
            done.push(t);
            if let Some(m) = Self::pick(&self.search(t)?, &tries, year) {
                return Ok(Some(m.imdb));
            }
        }
        if self.key.is_empty() { Ok(None) } else { self.tmdb_identify(title, year) }
    }

    fn tmdb_identify(&self, title: &str, year: Option<i32>) -> Res<Option<String>> {
        let y = year.map(|y| format!("&year={y}")).unwrap_or_default();
        let d = self.tmdb("/search/movie", &format!("language=fr-FR&query={}{y}", encode(title)))?;
        let Some(m) = d["results"].as_array().and_then(|a| a.first()) else { return Ok(None) };
        let names = [text(&m["title"]), text(&m["original_title"])];
        if !names.iter().flatten().any(|n| similarity(n, title) > 0.7) { return Ok(None) }
        Ok(text(&self.tmdb(&format!("/movie/{}/external_ids", m["id"]), "")?["imdb_id"]))
    }

    // ---------- fiche complète ----------
    pub fn fetch(&self, imdb: &str) -> Res<Option<Fiche>> {
        let c = self.json(&format!("{CINEMETA}/meta/movie/{imdb}.json"), None)?["meta"].take();
        let t = if self.key.is_empty() { Value::Null } else { self.tmdb_movie(imdb)? };
        if c.is_null() && t.is_null() { return Ok(None) }
        let img = |p: &Value, size: &str| text(p).map(|p| format!("{TMDB_IMG}{size}{p}"));
        let mut directors: Vec<Person> = t["credits"]["crew"].as_array().map(|a| a.iter().filter(|c| c["job"] == "Director")
            .filter_map(|c| Some(Person { name: text(&c["name"])?, photo: img(&c["profile_path"], "h632").and_then(|u| self.image(&u)) })).collect()).unwrap_or_default();
        if directors.is_empty() {
            directors = texts(&c["director"]).into_iter().map(|name| Person { name, photo: None }).collect();
        }
        let mut cast: Vec<String> = t["credits"]["cast"].as_array().map(|a| a.iter().filter_map(|c| text(&c["name"])).collect()).unwrap_or_default();
        if cast.is_empty() { cast = texts(&c["cast"]) }
        cast.truncate(5);
        let mut genres: Vec<String> = t["genres"].as_array().map(|a| a.iter().filter_map(|g| text(&g["name"])).collect()).unwrap_or_default();
        if genres.is_empty() {
            genres = texts(if c["genre"].is_array() { &c["genre"] } else { &c["genres"] }).iter().map(|g| genre_fr(g).to_string()).collect();
        }
        let poster = img(&t["poster_path"], "w500").or_else(|| text(&c["poster"]).map(|p| p.replace("/poster/small/", "/poster/medium/")));
        let backdrop = img(&t["backdrop_path"], "w1280").or_else(|| text(&c["background"]));
        Ok(Some(Fiche {
            imdb: Some(imdb.into()),
            name: text(&c["name"]).or_else(|| text(&t["title"])).unwrap_or_default(),
            title_fr: text(&t["title"]),
            year: year_of(&c).or_else(|| lead_number(&t["release_date"])),
            directors, cast, genres,
            saga: text(&t["belongs_to_collection"]["name"]).map(|s| SAGA_TAIL.replace(&s, "").to_string()),
            rating: c["imdbRating"].as_str().and_then(|r| r.parse().ok()).or_else(|| t["vote_average"].as_f64().filter(|v| *v > 0.0).map(|v| v as f32)),
            runtime: t["runtime"].as_u64().filter(|r| *r > 0).map(|r| r as u32).or_else(|| lead_number(&c["runtime"]).map(|r| r as u32)),
            plot: short_plot(&text(&t["overview"]).or_else(|| text(&c["description"])).unwrap_or_default()),
            poster: poster.and_then(|u| self.image(&u)),
            backdrop: backdrop.and_then(|u| self.image(&u)),
            tmdb: !t.is_null(),
        }))
    }

    fn tmdb(&self, path: &str, query: &str) -> Res<Value> {
        if self.key.len() > 40 {                 // jeton v4 ; sinon clé v3
            self.json(&format!("{TMDB}{path}?{query}"), Some(&self.key))
        } else {
            self.json(&format!("{TMDB}{path}?{query}&api_key={}", encode(&self.key)), None)
        }
    }

    fn tmdb_movie(&self, imdb: &str) -> Res<Value> {
        let found = self.tmdb(&format!("/find/{imdb}"), "external_source=imdb_id&language=fr-FR")?;
        match found["movie_results"][0]["id"].as_i64() {
            Some(id) => self.tmdb(&format!("/movie/{id}"), "language=fr-FR&append_to_response=credits"),
            None => Ok(Value::Null),
        }
    }

    pub fn check_key(&self) -> Res<()> {
        self.tmdb("/configuration", "").map(|_| ())
    }

    /// Photo d'un cinéaste sans clé (API publique « Instant Answer » de DuckDuckGo).
    /// Chaîne vide : cherchée mais introuvable, ou homonyme sans rapport avec le cinéma.
    pub fn portrait(&self, name: &str) -> Res<String> {
        let v = self.json(&format!("https://api.duckduckgo.com/?q={}&format=json&no_html=1&skip_disambig=1", encode(name)), None)?;
        let about = format!("{} {}", v["AbstractText"].as_str().unwrap_or(""), v["Entity"].as_str().unwrap_or("")).to_lowercase();
        let cinema = ["film", "director", "screenwriter", "animator", "cinema"].iter().any(|w| about.contains(w));
        let path = v["Image"].as_str().unwrap_or("");
        if !cinema || !path.starts_with("/i/") { return Ok(String::new()) }
        Ok(self.image(&format!("https://duckduckgo.com{path}")).unwrap_or_default())
    }

    /// Deuxième recherche : IMDb, puis Wikimedia pour la même personne. Nom identique et métier de cinéaste exigés.
    pub fn portrait_imdb(&self, name: &str) -> Res<String> {
        let v = self.json(&format!("https://v3.sg.media-imdb.com/suggestion/x/{}.json", encode(&name.to_lowercase())), None)?;
        let Some(p) = filmmaker(&v, name) else { return Ok(String::new()) };
        if let Some(img) = p["i"]["imageUrl"].as_str().and_then(|u| self.image(&u.replace("._V1_.", "._V1_SX600."))) { return Ok(img) }
        const WIKIDATA: &str = "https://www.wikidata.org/w/api.php?format=json&action=";
        let found = self.json(&format!("{WIKIDATA}query&list=search&srsearch=haswbstatement:P345={}", p["id"].as_str().unwrap_or("")), None)?;
        let Some(q) = found["query"]["search"][0]["title"].as_str() else { return Ok(String::new()) };
        let claims = self.json(&format!("{WIKIDATA}wbgetclaims&property=P18&entity={q}"), None)?;
        let Some(file) = claims["claims"]["P18"][0]["mainsnak"]["datavalue"]["value"].as_str() else { return Ok(String::new()) };
        Ok(self.image(&format!("https://commons.wikimedia.org/wiki/Special:FilePath/{}?width=500", encode(file))).ok_or(MetaError::Net("commons.wikimedia.org".into()))?)
    }

    /// Garde une copie locale de l'image et renvoie son nom de fichier.
    pub fn image(&self, url: &str) -> Option<String> {
        let name = hash(url);
        if let Some(n) = ["jpg", "png", "webp"].iter().map(|e| format!("{name}.{e}")).find(|n| img_path(n).exists()) {
            return Some(n);
        }
        let mut r = self.http.get(url).call().ok()?;
        let ext = match r.headers().get("content-type")?.to_str().ok()?.split(';').next()? {
            "image/jpeg" => "jpg", "image/png" => "png", "image/webp" => "webp", _ => return None,
        };
        if r.status().as_u16() != 200 { return None }
        let data = r.body_mut().with_config().limit(15_000_000).read_to_vec().ok()?;
        let part = img_path(&format!("{name}.{:?}.part", std::thread::current().id()));
        std::fs::write(&part, data).ok()?;
        let file = format!("{name}.{ext}");
        std::fs::rename(&part, img_path(&file)).ok()?;
        Some(file)
    }
}

/// Première personne portant exactement ce nom et créditée derrière la caméra.
fn filmmaker<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    let key = crate::library::person_key(name);
    v["d"].as_array()?.iter().find(|p| {
        p["id"].as_str().is_some_and(|i| i.starts_with("nm")) && p["l"].as_str().is_some_and(|l| crate::library::person_key(l) == key)
            && p["s"].as_str().is_some_and(|s| ["Director", "Writer", "Producer", "Anim", "Art Dep"].iter().any(|w| s.starts_with(w)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cineaste_sans_homonyme() {
        let v = serde_json::json!({"d": [
            {"id": "nm1", "l": "Tom Vincent", "s": "Director, X (2020)"}, {"id": "nm2", "l": "Thomas Vincent", "s": "Actor, Y (2001)"},
            {"id": "nm3", "l": "Thomas Vincent", "s": "Director, Role Play (2024)"}]});
        assert_eq!(filmmaker(&v, "Vincent Thomas").unwrap()["id"], "nm3");
        assert!(filmmaker(&v, "Louis Clichy").is_none());
    }
    /// `cargo test -- --ignored reseau_portraits`
    #[test]
    #[ignore]
    fn reseau_portraits() {
        let m = Meta::new("");
        for n in ["Alexandre Astier", "Alexandre de La Patellière"] { assert!(!m.portrait_imdb(n).unwrap().is_empty(), "{n}") }
    }
    #[test]
    fn titres() {
        assert_eq!(similarity("L'Âge d'or", "l age d or"), 1.0);
        assert!(similarity("Dune", "Dune Part Two") < 0.6);
        assert_eq!(encode("é a"), "%C3%A9%20a");
        assert!(short_plot(&"Une phrase. ".repeat(80)).ends_with('.'));
    }
}
