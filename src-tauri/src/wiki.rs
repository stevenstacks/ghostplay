//! Second source for games that are not on Steam (for example console games in an emulator):
//! box art and description from Wikipedia, developer, publisher, release date, genres and
//! Metacritic score from Wikidata. No API key needed.
//! Wikipedia text is CC BY-SA, so the meta keeps "source" and "sourceUrl" for the credit line.

use crate::steam::{get_bytes, get_json, name_score};
use crate::store::log;
use chrono::NaiveDate;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

const METACRITIC: &str = "Q150248";
const OPENCRITIC: &str = "Q21039459";

pub struct WikiResult {
    pub qid: String,
    pub cover: Option<String>,
    pub meta: Value,
}

/// The Wikipedia page of the game: a search result that Wikipedia calls a video game,
/// with a title close to the folder name.
fn find_page(name: &str) -> Option<String> {
    let mut terms = vec![name.to_string()];
    let colon = name.replace(" - ", ": ");
    if colon != name {
        terms.push(colon);
    }
    let mut best: Option<(f64, String)> = None;
    for term in &terms {
        let url = format!("https://en.wikipedia.org/w/rest.php/v1/search/page?q={}&limit=5", urlencoding::encode(term));
        let Some(v) = get_json(&url) else { continue };
        for p in v["pages"].as_array().into_iter().flatten() {
            let desc = p["description"].as_str().unwrap_or("").to_lowercase();
            if !desc.contains("video game") || desc.contains("series") {
                continue;
            }
            let (Some(key), Some(title)) = (p["key"].as_str(), p["title"].as_str()) else { continue };
            let score = name_score(name, title);
            if score >= 0.6 && best.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
                best = Some((score, key.to_string()));
            }
        }
        if best.is_some() {
            break;
        }
    }
    best.map(|(_, k)| k)
}

/// Wikidata labels in English for a list of item IDs.
fn labels(ids: &[String]) -> HashMap<String, String> {
    if ids.is_empty() {
        return HashMap::new();
    }
    let url = format!("https://www.wikidata.org/w/api.php?action=wbgetentities&props=labels&languages=en&format=json&ids={}", ids.join("|"));
    let Some(v) = get_json(&url) else { return HashMap::new() };
    v["entities"]
        .as_object()
        .map(|m| m.iter().filter_map(|(k, e)| Some((k.clone(), e["labels"]["en"]["value"].as_str()?.to_string()))).collect())
        .unwrap_or_default()
}

fn item_ids(claims: &Value, prop: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for s in claims[prop].as_array().into_iter().flatten() {
        if let Some(id) = s["mainsnak"]["datavalue"]["value"]["id"].as_str() {
            if !out.iter().any(|x| x == id) {
                out.push(id.to_string());
            }
        }
    }
    out
}

/// The earliest release date, shown like the Steam dates ("3 Mar, 2017"), or only the year.
fn release_date(claims: &Value) -> Option<String> {
    let mut dates: Vec<(String, u64)> = vec![];
    for s in claims["P577"].as_array().into_iter().flatten() {
        let v = &s["mainsnak"]["datavalue"]["value"];
        if let Some(t) = v["time"].as_str() {
            dates.push((t.trim_start_matches('+').to_string(), v["precision"].as_u64().unwrap_or(11)));
        }
    }
    dates.sort();
    let (t, precision) = dates.into_iter().next()?;
    let day = t.get(..10)?;
    if precision >= 11 {
        if let Ok(d) = NaiveDate::parse_from_str(day, "%Y-%m-%d") {
            return Some(d.format("%-d %b, %Y").to_string());
        }
    }
    t.get(..4).map(String::from)
}

/// A score out of 100 from the review scores (P444) whose "review by" (P447) is the given site.
fn score_by(claims: &Value, site: &str) -> Option<u64> {
    claims["P444"].as_array()?.iter().find_map(|s| {
        let by_site = s["qualifiers"]["P447"].as_array()?.iter().any(|q| q["datavalue"]["value"]["id"].as_str() == Some(site));
        if !by_site {
            return None;
        }
        let text = s["mainsnak"]["datavalue"]["value"].as_str()?;
        let (score, max) = text.split_once('/')?;
        (max.trim() == "100").then(|| score.trim().parse().ok()).flatten()
    })
}

/// "action-adventure game" -> "Action-adventure", "role-playing video game" -> "Role-playing".
fn genre_name(label: &str) -> String {
    let short = label.trim_end_matches(" video game").trim_end_matches(" game").trim();
    let mut c = short.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// Box art, description and details for one game. None when Wikipedia has no matching game page.
pub fn lookup(dir: &Path, name: &str) -> Option<WikiResult> {
    let key = find_page(name)?;
    let summary = get_json(&format!("https://en.wikipedia.org/api/rest_v1/page/summary/{}", urlencoding::encode(&key)))?;
    let qid = summary["wikibase_item"].as_str()?.to_string();
    let page_url = summary["content_urls"]["desktop"]["page"].as_str().map(String::from).unwrap_or_else(|| format!("https://en.wikipedia.org/wiki/{key}"));

    let mut meta = Map::new();
    meta.insert("description".into(), json!(summary["extract"].as_str().unwrap_or("").trim()));
    meta.insert("source".into(), json!("Wikipedia"));
    meta.insert("sourceUrl".into(), json!(page_url));
    meta.insert("tags".into(), json!([]));

    let entity = get_json(&format!("https://www.wikidata.org/w/api.php?action=wbgetentities&ids={qid}&props=claims&format=json"));
    if let Some(claims) = entity.as_ref().map(|e| &e["entities"][&qid]["claims"]) {
        let (devs, pubs, genres) = (item_ids(claims, "P178"), item_ids(claims, "P123"), item_ids(claims, "P136"));
        let all: Vec<String> = devs.iter().chain(&pubs).chain(&genres).cloned().collect();
        let lab = labels(&all[..all.len().min(50)]);
        let names = |ids: &[String]| -> Vec<String> { ids.iter().filter_map(|i| lab.get(i).cloned()).collect() };
        meta.insert("developers".into(), json!(names(&devs)));
        meta.insert("publishers".into(), json!(names(&pubs)));
        let mut g: Vec<String> = vec![];
        for x in names(&genres).iter().map(|l| genre_name(l)) {
            if !x.is_empty() && !g.contains(&x) {
                g.push(x);
            }
        }
        meta.insert("genres".into(), json!(g.into_iter().take(5).collect::<Vec<_>>()));
        if let Some(d) = release_date(claims) {
            meta.insert("releaseDate".into(), json!(d));
        }
        if let Some(mc) = score_by(claims, METACRITIC) {
            meta.insert("metacritic".into(), json!(mc));
        } else if let Some(oc) = score_by(claims, OPENCRITIC) {
            meta.insert("opencritic".into(), json!(oc));
        }
    }

    // Box art: the main image of the page, saved as covers/wiki-<qid>.jpg or .png.
    let mut cover = None;
    if let Some(src) = summary["originalimage"]["source"].as_str() {
        let path = src.split('?').next().unwrap_or(src).to_lowercase();
        let ext = if path.ends_with(".png") { Some("png") } else if path.ends_with(".jpg") || path.ends_with(".jpeg") { Some("jpg") } else { None };
        if let (Some(ext), Some(bytes)) = (ext, get_bytes(src)) {
            let file = format!("wiki-{qid}.{ext}");
            if fs::write(dir.join("covers").join(&file), bytes).is_ok() {
                cover = Some(format!("covers/{file}"));
            }
        }
    }
    log(dir, &format!("Details saved from Wikipedia: {name} ({qid})"));
    Some(WikiResult { qid, cover, meta: Value::Object(meta) })
}
