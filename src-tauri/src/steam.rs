//! Covers, artwork and game details from the public Steam store.

use crate::store::{log, Config};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(30))
            // Wikimedia asks for a contact URL in the user agent.
            .user_agent(concat!("GhostPlay/", env!("CARGO_PKG_VERSION"), " (https://github.com/stevenstacks/ghostplay)"))
            .build()
    })
}

fn get_text(url: &str, cookie: Option<&str>) -> Option<String> {
    let mut req = agent().get(url);
    if let Some(c) = cookie {
        req = req.set("Cookie", c);
    }
    req.call().ok()?.into_string().ok()
}

pub fn get_bytes(url: &str) -> Option<Vec<u8>> {
    let resp = agent().get(url).call().ok()?;
    let mut buf = vec![];
    resp.into_reader().take(20_000_000).read_to_end(&mut buf).ok()?;
    (buf.len() > 500).then_some(buf)
}

/// steam_appid.txt: a Steamworks file that many games keep next to the exe, with the Steam app ID inside.
fn app_id_from_files(folder: &Path) -> Option<String> {
    let first_num = Regex::new(r"^\s*(\d+)").unwrap();
    let mut dirs = vec![(folder.to_path_buf(), 0)];
    while let Some((dir, depth)) = dirs.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if depth < 2 {
                    dirs.push((p, depth + 1));
                }
                continue;
            }
            let name = e.file_name().to_string_lossy().to_string();
            if !name.eq_ignore_ascii_case("steam_appid.txt") {
                continue;
            }
            let Ok(text) = fs::read_to_string(&p) else { continue };
            if let Some(c) = first_num.captures(&text) {
                return Some(c[1].to_string());
            }
        }
    }
    None
}

pub fn get_json(url: &str) -> Option<Value> {
    serde_json::from_str(&get_text(url, None)?).ok()
}

/// Words of a game name: lower case, letters and digits only, without "the", "a" and "™".
fn name_words(s: &str) -> Vec<String> {
    let lower = s.to_lowercase();
    let mut words: Vec<String> = vec![];
    for w in lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty() && *w != "the" && *w != "a") {
        if !words.iter().any(|x| x == w) {
            words.push(w.to_string());
        }
    }
    words
}

/// How close two game names are, from 0 to 1 (shared words / all words).
pub fn name_score(a: &str, b: &str) -> f64 {
    let (wa, wb) = (name_words(a), name_words(b));
    if wa.is_empty() || wb.is_empty() {
        return 0.0;
    }
    let shared = wa.iter().filter(|w| wb.contains(w)).count() as f64;
    let all = (wa.len() + wb.len()) as f64 - shared;
    shared / all
}

/// The best Steam search result for a name. A result counts only if its name is close to the
/// folder name, so a game that is not on Steam does not get the cover of another game.
fn search_once(name: &str, term: &str) -> Option<String> {
    let url = format!("https://store.steampowered.com/api/storesearch/?term={}&cc=us&l=english", urlencoding::encode(term));
    let v = get_json(&url)?;
    let mut best: Option<(f64, String)> = None;
    for item in v["items"].as_array().into_iter().flatten() {
        let score = name_score(name, item["name"].as_str().unwrap_or(""));
        let id = item["id"].as_u64().map(|n| n.to_string()).or_else(|| item["id"].as_str().map(String::from));
        if let Some(id) = id {
            if score >= 0.6 && best.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
                best = Some((score, id));
            }
        }
    }
    best.map(|(_, id)| id)
}

/// Folder names often differ from store names ("MIO - Memories in Orbit" vs "MIO: Memories in Orbit").
/// Try the name as it is, then with ": " for " - ", then with the punctuation removed.
fn search(name: &str) -> Option<String> {
    let colon = name.replace(" - ", ": ");
    let plain = Regex::new(r"[^\p{L}\p{N}']+").unwrap().replace_all(name, " ").trim().to_string();
    let mut terms = vec![name.to_string()];
    for t in [colon, plain] {
        if !terms.contains(&t) && !t.is_empty() {
            terms.push(t);
        }
    }
    terms.iter().find_map(|t| search_once(name, t))
}

/// Steam app ID: from config.json, then from files in the game folder, then by a store search for the name.
pub fn find_app_id(name: &str, folder: Option<&str>, cfg: &Config) -> Option<String> {
    if let Some(id) = cfg.cover_app_id(name) {
        return Some(id);
    }
    if let Some(f) = folder {
        let p = Path::new(f);
        if p.is_dir() {
            if let Some(id) = app_id_from_files(p) {
                return Some(id);
            }
        }
    }
    search(name)
}

/// Portrait cover (600x900). Saved as covers/<appId>.jpg.
pub fn get_cover(app_id: &str, covers: &Path) -> bool {
    let urls = [
        format!("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{app_id}/library_600x900.jpg"),
        format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{app_id}/library_600x900.jpg"),
    ];
    urls.iter().any(|u| get_bytes(u).map(|b| fs::write(covers.join(format!("{app_id}.jpg")), b).is_ok()).unwrap_or(false))
}

/// Steam user tags from the store page. The API gives only broad genres (often just "Action").
pub fn get_tags(app_id: &str) -> Vec<String> {
    // These cookies skip the age check page of mature games.
    let cookie = "birthtime=0; lastagecheckage=1-January-1980; wants_mature_content=1";
    let Some(html) = get_text(&format!("https://store.steampowered.com/app/{app_id}/?l=english"), Some(cookie)) else { return vec![] };
    let re = Regex::new(r#"<a[^>]*class="app_tag"[^>]*>\s*([^<]+?)\s*</a>"#).unwrap();
    re.captures_iter(&html).take(20).map(|c| html_escape::decode_html_entities(&c[1]).into_owned()).collect()
}

/// Description, developer, publisher, release date, genres, Metacritic, tags, hero image and logo.
pub fn get_meta(dir: &Path, name: &str, app_id: &str, lang: &str) -> Option<Value> {
    let lang = if lang.trim().is_empty() { "english" } else { lang.trim() };
    let url = format!("https://store.steampowered.com/api/appdetails?appids={app_id}&l={lang}");
    let v: Value = serde_json::from_str(&get_text(&url, None)?).ok()?;
    let d = &v[app_id]["data"];
    let mut meta = Map::new();
    if d.is_object() {
        let tags = Regex::new(r"<[^>]+>").unwrap();
        let desc = html_escape::decode_html_entities(&tags.replace_all(d["short_description"].as_str().unwrap_or(""), "")).trim().to_string();
        let list = |key: &str| -> Value { d[key].as_array().cloned().map(Value::Array).unwrap_or(json!([])) };
        meta.insert("description".into(), json!(desc));
        meta.insert("developers".into(), list("developers"));
        meta.insert("publishers".into(), list("publishers"));
        meta.insert("releaseDate".into(), d["release_date"]["date"].clone());
        let genres: Vec<Value> = d["genres"].as_array().map(|a| a.iter().map(|g| g["description"].clone()).collect()).unwrap_or_default();
        meta.insert("genres".into(), Value::Array(genres));
        meta.insert("metacritic".into(), d["metacritic"]["score"].clone());
        meta.insert("tags".into(), json!(get_tags(app_id)));
    }
    let covers = dir.join("covers");
    let base = format!("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{app_id}");
    for (key, url, file) in [("hero", format!("{base}/library_hero.jpg"), format!("{app_id}_hero.jpg")), ("logo", format!("{base}/logo.png"), format!("{app_id}_logo.png"))] {
        if let Some(b) = get_bytes(&url) {
            if fs::write(covers.join(&file), b).is_ok() {
                meta.insert(key.into(), json!(format!("covers/{file}")));
            }
        }
    }
    log(dir, &format!("Details saved: {name} (app {app_id})"));
    Some(Value::Object(meta))
}
