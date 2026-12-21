//! Game journal: entries with rating, review, tags and status, kept in journal.json.
//! Linked entries keep their status in userdata.json, so it lives in one file only.

use crate::store::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::hash::{BuildHasher, Hasher};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

/// Hold this from load to save, so two quick saves cannot lose one.
pub static JOURNAL_LOCK: Mutex<()> = Mutex::new(());

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Tag {
    pub key: String,
    pub label: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct JEntry {
    pub id: String,
    pub name: String,
    pub game: Option<String>,
    /// Only for unlinked entries. Linked entries use userdata.json.
    pub status: Option<String>,
    pub rating: Option<f64>,
    pub review: String,
    pub tags: Vec<String>,
    pub platforms: Vec<String>,
    pub revisit: bool,
    pub start: Option<String>,
    pub end: Option<String>,
    pub hours_before: Option<f64>,
    pub note_minutes: Option<f64>,
    pub needs_review: bool,
    /// File name under covers/. Only the app sets it, never the window.
    pub cover: Option<String>,
    /// A search found nothing, so do not search again until the name changes.
    pub cover_tried: bool,
    pub created: String,
    pub updated: String,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Journal {
    pub entries: Vec<JEntry>,
    pub tags: Vec<Tag>,
}

pub fn load(path: &Path) -> Journal {
    let mut j: Journal = read_json(path).unwrap_or_default();
    // Beaten merged into Completed.
    for e in &mut j.entries {
        if e.status.as_deref() == Some("Beaten") {
            e.status = Some("Completed".into());
        }
    }
    j
}

pub fn save(path: &Path, j: &Journal) -> Result<(), String> {
    write_json(path, j).map_err(|e| format!("Could not save the journal: {e}"))
}

/// Library games that have a journal entry.
pub fn linked_games(path: &Path) -> HashSet<String> {
    load(path).entries.into_iter().filter_map(|e| e.game).collect()
}

/// Label lowercased, only letters and digits: "Co-op" and "co op" give "coop".
pub fn tag_key(label: &str) -> String {
    label.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}

fn new_id() -> String {
    let t = chrono::Local::now().timestamp_nanos_opt().unwrap_or(0) as u64;
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(t);
    format!("j_{:012x}", h.finish() & 0xffff_ffff_ffff)
}

/// The one place that reads status: own field when unlinked, userdata.json when linked.
pub fn entry_status(e: &JEntry, user: &UserData) -> Option<String> {
    match &e.game {
        Some(g) => user.get(g).and_then(|u| u.status.clone()),
        None => e.status.clone(),
    }
}

/// The one place that writes status. A linked entry never keeps its own copy.
pub fn set_entry_status(e: &mut JEntry, user: &mut UserData, status: Option<String>) {
    match e.game.clone() {
        Some(g) => {
            e.status = None;
            user.entry(g).or_default().status = status;
        }
        None => e.status = status,
    }
}

/// Add a tag by label. An existing key is reused. Returns the key.
fn add_tag(tags: &mut Vec<Tag>, label: &str) -> Option<String> {
    let label = label.trim();
    let key = tag_key(label);
    if key.is_empty() {
        return None;
    }
    if !tags.iter().any(|t| t.key == key) {
        tags.push(Tag { key: key.clone(), label: label.to_string() });
    }
    Some(key)
}

fn valid_status(s: &str) -> bool {
    STATUSES.contains(&s)
}

/// Save an entry from the window. Returns the id. Changes userdata for a linked status.
pub fn save_entry(j: &mut Journal, user: &mut UserData, body: &Value, now: &str) -> Result<String, String> {
    let obj = body.as_object().ok_or("Bad entry")?;
    let body_id = obj.get("id").and_then(|v| v.as_str()).unwrap_or("");
    // No "game" key means: keep the link the entry has now.
    let game = match obj.get("game") {
        Some(Value::String(g)) if !g.is_empty() => Some(g.clone()),
        Some(_) => None,
        None => j.entries.iter().find(|e| e.id == body_id).and_then(|e| e.game.clone()),
    };
    // One entry per game: an entry for this game wins over the id in the body.
    let by_game = game.as_ref().and_then(|g| j.entries.iter().position(|e| e.game.as_ref() == Some(g)));
    let own = (!body_id.is_empty()).then(|| j.entries.iter().position(|e| e.id == body_id)).flatten();
    if let (Some(a), Some(b)) = (by_game, own) {
        if a != b {
            return Err("This game already has a journal entry".into());
        }
    }
    let pos = by_game.or_else(|| j.entries.iter().position(|e| e.id == body_id && !body_id.is_empty()));
    let mut cur = pos.map(|i| j.entries[i].clone());
    // Only keys in the body change. Derived keys and ids are never taken from the window.
    let mut merged = match &cur {
        Some(c) => serde_json::to_value(c).map_err(|e| e.to_string())?,
        None => json!({}),
    };
    let m = merged.as_object_mut().unwrap();
    for (k, v) in obj {
        if !["id", "created", "updated", "minutes", "firstPlayed", "lastPlayed", "newTags", "status", "cover", "coverTried"].contains(&k.as_str()) {
            m.insert(k.clone(), v.clone());
        }
    }
    let mut e: JEntry = serde_json::from_value(merged).map_err(|_| "Bad entry".to_string())?;
    e.game = game;
    e.name = e.name.trim().to_string();
    if e.name.is_empty() {
        e.name = e.game.clone().unwrap_or_default();
    }
    if e.name.is_empty() {
        return Err("The entry needs a name".into());
    }
    if let Some(r) = e.rating {
        if !(0.5..=10.0).contains(&r) || (r * 2.0).fract() != 0.0 {
            return Err("Rating must be 0.5 to 10, in steps of 0.5".into());
        }
    }
    if e.hours_before.map(|h| h < 0.0).unwrap_or(false) {
        return Err("Hours cannot be negative".into());
    }
    // Status: validate first, so a bad value changes nothing.
    let status_change = match obj.get("status") {
        Some(Value::String(s)) if !s.is_empty() => {
            if !valid_status(s) {
                return Err("Bad status".into());
            }
            Some(Some(s.clone()))
        }
        Some(_) => Some(None),
        None => None,
    };
    // Tags: keep known keys, add new labels.
    let mut keys: Vec<String> = vec![];
    for k in std::mem::take(&mut e.tags) {
        if j.tags.iter().any(|t| t.key == k) && !keys.contains(&k) {
            keys.push(k);
        }
    }
    for l in obj.get("newTags").and_then(|v| v.as_array()).into_iter().flatten().filter_map(|v| v.as_str()) {
        if let Some(k) = add_tag(&mut j.tags, l) {
            if !keys.contains(&k) {
                keys.push(k);
            }
        }
    }
    e.tags = keys;
    match &mut cur {
        Some(c) => {
            e.id = c.id.clone();
            e.created = c.created.clone();
            // A linked entry keeps no status of its own; an unlinked one keeps it.
            if e.game.is_none() {
                // On unlink, the status moves from userdata.json into the entry.
                e.status = entry_status(c, user);
            } else {
                e.status = None;
            }
        }
        None => {
            e.id = new_id();
            e.created = now.to_string();
            e.status = None;
        }
    }
    // A new name can mean another game. A picked poster stays.
    if let Some(c) = &cur {
        if c.name != e.name && !e.cover.as_deref().is_some_and(is_own_file) {
            e.cover = None;
            e.cover_tried = false;
        }
    }
    e.updated = now.to_string();
    if let Some(s) = status_change {
        set_entry_status(&mut e, user, s);
    }
    let id = e.id.clone();
    match pos {
        Some(i) => j.entries[i] = e,
        None => j.entries.push(e),
    }
    Ok(id)
}

/// Files made by this feature start with "journal-". Library covers never do.
pub fn is_own_file(file: &str) -> bool {
    file.starts_with("journal-")
}

/// Only an unlinked entry without a cover, and no failed search, gets a search.
pub fn wants_cover(e: &JEntry) -> bool {
    e.game.is_none() && e.cover.is_none() && !e.cover_tried && !e.name.trim().is_empty()
}

/// Poster for a game that is not in the library: Steam first, then Wikipedia.
/// Returns a file name under covers/. Both sources only match close names.
pub fn fetch_cover(dir: &Path, cfg: &Config, name: &str) -> Option<String> {
    let covers = dir.join("covers");
    let _ = std::fs::create_dir_all(&covers);
    if let Some(id) = crate::steam::find_app_id(name, None, cfg) {
        if crate::steam::get_cover(&id, &covers) {
            return Some(format!("{id}.jpg"));
        }
    }
    let r = crate::wiki::lookup(dir, name)?;
    r.cover.map(|c| c.trim_start_matches("covers/").to_string())
}

/// Delete the poster files of one entry. Other files in covers/ stay.
pub fn remove_own_files(covers: &Path, id: &str) {
    let Ok(rd) = std::fs::read_dir(covers) else { return };
    let (a, b) = (format!("journal-{id}-"), format!("journal-{id}."));
    for f in rd.flatten() {
        let name = f.file_name().to_string_lossy().to_string();
        if id.starts_with("j_") && (name.starts_with(&a) || name.starts_with(&b)) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

pub fn delete_entry(j: &mut Journal, id: &str) -> Result<(), String> {
    let n = j.entries.len();
    j.entries.retain(|e| e.id != id);
    if j.entries.len() == n {
        return Err("Entry not found".into());
    }
    Ok(())
}

/// Rename, merge or delete a tag. Merge and delete also change all entries.
pub fn tag_op(j: &mut Journal, body: &Value) -> Result<(), String> {
    let s = |k: &str| body.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    match s("op").as_str() {
        "rename" => {
            let (key, label) = (s("key"), s("label").trim().to_string());
            if tag_key(&label).is_empty() {
                return Err("The tag needs a name".into());
            }
            let new = tag_key(&label);
            if new != key && j.tags.iter().any(|t| t.key == new) {
                return Err("A tag with this name exists. Use merge.".into());
            }
            let t = j.tags.iter_mut().find(|t| t.key == key).ok_or("Tag not found")?;
            t.label = label;
            t.key = new.clone();
            for e in &mut j.entries {
                for k in e.tags.iter_mut().filter(|k| **k == key) {
                    *k = new.clone();
                }
            }
        }
        "merge" => {
            let (from, into) = (s("from"), s("into"));
            if from == into || !j.tags.iter().any(|t| t.key == from) || !j.tags.iter().any(|t| t.key == into) {
                return Err("Tag not found".into());
            }
            for e in &mut j.entries {
                if e.tags.contains(&from) {
                    e.tags.retain(|k| k != &from);
                    if !e.tags.contains(&into) {
                        e.tags.push(into.clone());
                    }
                }
            }
            j.tags.retain(|t| t.key != from);
        }
        "delete" => {
            let key = s("key");
            if !j.tags.iter().any(|t| t.key == key) {
                return Err("Tag not found".into());
            }
            j.tags.retain(|t| t.key != key);
            for e in &mut j.entries {
                e.tags.retain(|k| k != &key);
            }
        }
        _ => return Err("Bad tag operation".into()),
    }
    Ok(())
}

/// The entry for the window, with status and the derived fields.
pub fn entry_json(e: &JEntry, user: &UserData, sessions: &[Session], lib: &HashMap<String, f64>) -> Value {
    let mut v = serde_json::to_value(e).unwrap_or(Value::Null);
    let before = e.hours_before.unwrap_or(0.0) * 60.0;
    let (minutes, first, last) = match &e.game {
        Some(g) => {
            let mine: Vec<&Session> = sessions.iter().filter(|s| &s.game == g).collect();
            // Same minutes as the library (Steam time, manual hours). Sessions are the fallback.
            let total = lib.get(g).copied().unwrap_or_else(|| mine.iter().map(|s| s.minutes).sum()) + before;
            let real: Vec<&&Session> = mine.iter().filter(|s| s.minutes >= CHECKIN_MINUTES).collect();
            let (first, last) = if !real.is_empty() {
                (real.iter().map(|s| s.start.clone()).min(), real.iter().map(|s| s.end.clone()).max())
            } else {
                // Only check-ins: use the latest one.
                let l = mine.iter().max_by_key(|s| s.end.clone());
                (l.map(|s| s.start.clone()), l.map(|s| s.end.clone()))
            };
            (total, first, last)
        }
        None => (before, e.start.clone(), e.end.clone()),
    };
    let o = v.as_object_mut().unwrap();
    o.insert("status".into(), json!(entry_status(e, user)));
    o.insert("minutes".into(), json!((minutes * 10.0).round() / 10.0));
    o.insert("firstPlayed".into(), json!(first));
    o.insert("lastPlayed".into(), json!(last));
    v
}

pub fn journal_json(j: &Journal, user: &UserData, sessions: &[Session], lib: &HashMap<String, f64>) -> Value {
    json!({ "entries": j.entries.iter().map(|e| entry_json(e, user, sessions, lib)).collect::<Vec<_>>(), "tags": j.tags })
}

/// Add a played Steam game to the library, or find it there.
/// Returns the library name. Hours then come from Steam.
pub fn add_steam_game(reg: &mut crate::store::Registry, cfg: &mut Config, id: &str, name: &str, now: &str) -> Result<String, String> {
    let name = name.trim();
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) || name.is_empty() {
        return Err("Bad Steam game".into());
    }
    let have = reg.iter().find(|(_, e)| e.app_id.as_deref() == Some(id) && e.is_from_steam()).map(|(n, _)| n.clone());
    let game = match have {
        Some(n) => n,
        None if reg.contains_key(name) => return Err("A library game has this name".into()),
        None => {
            let e = crate::store::Entry { app_id: Some(id.into()), first_seen: Some(now.into()), ..Default::default() };
            reg.insert(name.to_string(), e);
            name.to_string()
        }
    };
    if !cfg.steam_games.iter().any(|x| x == id) {
        cfg.steam_games.push(id.into());
    }
    cfg.steam_skipped.retain(|x| x != id);
    Ok(game)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: &str = "2026-12-20T10:00:00";

    fn sess(game: &str, start: &str, end: &str, minutes: f64) -> Session {
        Session { game: game.into(), start: start.into(), end: end.into(), minutes, source: String::new() }
    }

    fn put(j: &mut Journal, u: &mut UserData, body: Value) -> String {
        save_entry(j, u, &body, NOW).unwrap()
    }

    #[test]
    fn tag_labels_give_one_key() {
        assert_eq!(tag_key("Co-op"), "coop");
        let mut j = Journal::default();
        let mut u = UserData::new();
        let a = put(&mut j, &mut u, json!({ "name": "A", "newTags": ["Co-op", "coop", "co op"] }));
        assert_eq!(j.tags, vec![Tag { key: "coop".into(), label: "Co-op".into() }]);
        let e = j.entries.iter().find(|e| e.id == a).unwrap();
        assert_eq!(e.tags, ["coop"]);
        // A later save reuses the key and keeps the first label.
        put(&mut j, &mut u, json!({ "name": "B", "newTags": ["CO OP"] }));
        assert_eq!(j.tags.len(), 1);
        assert_eq!(j.entries[1].tags, ["coop"]);
    }

    #[test]
    fn merge_and_delete_update_entries() {
        let mut j = Journal::default();
        let mut u = UserData::new();
        put(&mut j, &mut u, json!({ "name": "A", "newTags": ["Coop2", "Story"] }));
        put(&mut j, &mut u, json!({ "name": "B", "newTags": ["Coop", "Coop2"] }));
        tag_op(&mut j, &json!({ "op": "merge", "from": "coop2", "into": "coop" })).unwrap();
        assert_eq!(j.entries[0].tags, ["story", "coop"]);
        assert_eq!(j.entries[1].tags, ["coop"]);
        assert!(!j.tags.iter().any(|t| t.key == "coop2"));
        tag_op(&mut j, &json!({ "op": "rename", "key": "coop", "label": "Co-op" })).unwrap();
        assert_eq!(j.tags.iter().find(|t| t.key == "coop").unwrap().label, "Co-op");
        tag_op(&mut j, &json!({ "op": "delete", "key": "coop" })).unwrap();
        assert_eq!(j.entries[0].tags, ["story"]);
        assert!(j.entries[1].tags.is_empty());
    }

    #[test]
    fn one_entry_per_game() {
        let mut j = Journal::default();
        let mut u = UserData::new();
        let a = put(&mut j, &mut u, json!({ "name": "Elden Ring", "game": "Elden Ring", "rating": 9 }));
        let b = put(&mut j, &mut u, json!({ "name": "Elden Ring", "game": "Elden Ring", "review": "Great" }));
        assert_eq!(a, b);
        assert_eq!(j.entries.len(), 1);
        assert_eq!(j.entries[0].rating, Some(9.0));
        assert_eq!(j.entries[0].review, "Great");
    }

    #[test]
    fn status_lives_in_one_file() {
        let mut j = Journal::default();
        let mut u = UserData::new();
        let a = put(&mut j, &mut u, json!({ "name": "Elden Ring", "game": "Elden Ring", "status": "Completed" }));
        assert_eq!(u["Elden Ring"].status.as_deref(), Some("Completed"));
        assert!(j.entries[0].status.is_none());
        let b = put(&mut j, &mut u, json!({ "name": "Old game", "status": "Dropped" }));
        assert_eq!(j.entries[1].status.as_deref(), Some("Dropped"));
        assert_eq!(u.len(), 1);
        assert_eq!(entry_status(&j.entries[0], &u).as_deref(), Some("Completed"));
        assert!(save_entry(&mut j, &mut u, &json!({ "id": b, "status": "Abandoned" }), NOW).is_err());
        assert_eq!(j.entries[1].status.as_deref(), Some("Dropped"));
        assert!(save_entry(&mut j, &mut u, &json!({ "id": a, "rating": 9.3 }), NOW).is_err());
    }

    #[test]
    fn minutes_and_dates_with_checkins() {
        let mut j = Journal::default();
        let mut u = UserData::new();
        put(&mut j, &mut u, json!({ "name": "G", "game": "G", "hoursBefore": 2 }));
        let s = vec![
            sess("G", "2026-12-01T10:00:00", "2026-12-01T10:05:00", 5.0),
            sess("G", "2026-12-02T10:00:00", "2026-12-02T12:00:00", 120.0),
            sess("G", "2026-12-05T10:00:00", "2026-12-05T10:03:00", 3.0),
            sess("Other", "2026-12-06T10:00:00", "2026-12-06T11:00:00", 60.0),
        ];
        let v = entry_json(&j.entries[0], &u, &s, &HashMap::new());
        assert_eq!(v["minutes"], 248.0);
        assert_eq!(v["firstPlayed"], "2026-12-02T10:00:00");
        assert_eq!(v["lastPlayed"], "2026-12-02T12:00:00");
        // Only check-ins: the last one counts.
        let only = vec![s[0].clone(), s[2].clone()];
        let v = entry_json(&j.entries[0], &u, &only, &HashMap::new());
        assert_eq!(v["firstPlayed"], "2026-12-05T10:00:00");
        // Unlinked: manual hours and dates.
        put(&mut j, &mut u, json!({ "name": "U", "hoursBefore": 30, "start": "2025-01-02", "end": "2025-01-21" }));
        let v = entry_json(&j.entries[1], &u, &s, &HashMap::new());
        assert_eq!(v["minutes"], 1800.0);
        assert_eq!(v["firstPlayed"], "2025-01-02");
    }

    #[test]
    fn linked_minutes_follow_the_library() {
        let mut j = Journal::default();
        let mut u = UserData::new();
        put(&mut j, &mut u, json!({ "name": "G", "game": "G", "hoursBefore": 1 }));
        let s = vec![sess("G", "2026-12-02T10:00:00", "2026-12-02T12:00:00", 120.0)];
        let lib = HashMap::from([("G".to_string(), 500.0)]);
        assert_eq!(entry_json(&j.entries[0], &u, &s, &lib)["minutes"], 560.0);
    }

    #[test]
    fn rename_changes_key_or_asks_for_merge() {
        let mut j = Journal::default();
        let mut u = UserData::new();
        put(&mut j, &mut u, json!({ "name": "A", "newTags": ["Coop", "Story"] }));
        tag_op(&mut j, &json!({ "op": "rename", "key": "coop", "label": "Cooperative" })).unwrap();
        assert_eq!(j.tags[0].key, "cooperative");
        assert_eq!(j.entries[0].tags, ["cooperative", "story"]);
        let r = tag_op(&mut j, &json!({ "op": "rename", "key": "story", "label": "Cooperative" }));
        assert_eq!(r.unwrap_err(), "A tag with this name exists. Use merge.");
        // Same key, new label (case only) is fine.
        tag_op(&mut j, &json!({ "op": "rename", "key": "story", "label": "STORY" })).unwrap();
        assert_eq!(j.tags[1].label, "STORY");
    }

    #[test]
    fn unlink_keeps_status_and_link_clash_fails() {
        let mut j = Journal::default();
        let mut u = UserData::new();
        let a = put(&mut j, &mut u, json!({ "name": "A", "game": "A", "status": "Played" }));
        put(&mut j, &mut u, json!({ "id": a, "game": null }));
        assert_eq!(j.entries[0].game, None);
        assert_eq!(j.entries[0].status.as_deref(), Some("Played"));
        let x = put(&mut j, &mut u, json!({ "name": "X" }));
        put(&mut j, &mut u, json!({ "name": "Y", "game": "Y" }));
        let r = save_entry(&mut j, &mut u, &json!({ "id": x, "game": "Y" }), NOW);
        assert_eq!(r.unwrap_err(), "This game already has a journal entry");
        assert_eq!(j.entries.len(), 3);
    }

    #[test]
    fn save_and_load_file() {
        let path = std::env::temp_dir().join("ghostplay-test-journal.json");
        let mut j = Journal::default();
        let mut u = UserData::new();
        put(&mut j, &mut u, json!({ "name": "A", "game": "A" }));
        save(&path, &j).unwrap();
        assert_eq!(linked_games(&path), HashSet::from(["A".to_string()]));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn cover_round_trip_and_server_owned() {
        let mut j = Journal::default();
        let mut u = UserData::new();
        let a = put(&mut j, &mut u, json!({ "name": "Bully", "cover": "evil.jpg", "coverTried": true }));
        // The window cannot set the cover.
        assert_eq!(j.entries[0].cover, None);
        assert!(!j.entries[0].cover_tried);
        j.entries[0].cover = Some("123.jpg".into());
        let text = serde_json::to_string(&j).unwrap();
        let back: Journal = serde_json::from_str(&text).unwrap();
        assert_eq!(back.entries[0].cover.as_deref(), Some("123.jpg"));
        let v = entry_json(&back.entries[0], &u, &[], &HashMap::new());
        assert_eq!(v["cover"], "123.jpg");
        // A save without a name change keeps it.
        put(&mut j, &mut u, json!({ "id": a, "name": "Bully", "review": "x" }));
        assert_eq!(j.entries[0].cover.as_deref(), Some("123.jpg"));
        // A new name drops a fetched cover and allows a new search.
        j.entries[0].cover_tried = true;
        put(&mut j, &mut u, json!({ "id": a, "name": "Bully 2" }));
        assert_eq!(j.entries[0].cover, None);
        assert!(!j.entries[0].cover_tried);
        // A picked poster stays.
        j.entries[0].cover = Some(format!("journal-{a}-custom-1.png"));
        put(&mut j, &mut u, json!({ "id": a, "name": "Bully 3" }));
        assert!(j.entries[0].cover.is_some());
    }

    #[test]
    fn search_only_when_needed() {
        let mut e = JEntry { name: "Bully".into(), ..Default::default() };
        assert!(wants_cover(&e));
        e.cover_tried = true;
        assert!(!wants_cover(&e));
        e.cover_tried = false;
        e.cover = Some("1.jpg".into());
        assert!(!wants_cover(&e));
        e.cover = None;
        e.game = Some("Bully".into());
        assert!(!wants_cover(&e));
    }

    #[test]
    fn delete_removes_only_own_files() {
        let dir = std::env::temp_dir().join(format!("gp-cov-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["journal-j_aaa-custom-1.jpg", "journal-j_aaa.png", "journal-j_aaab-custom-1.jpg", "12345.jpg", "wiki-Q1.jpg", "custom-x_cover-1.jpg"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        remove_own_files(&dir, "j_aaa");
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|f| f.file_name().to_string_lossy().to_string()).collect();
        left.sort();
        assert_eq!(left, ["12345.jpg", "custom-x_cover-1.jpg", "journal-j_aaab-custom-1.jpg", "wiki-Q1.jpg"]);
        remove_own_files(&dir, "");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 4);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn steam_link_adds_or_reuses() {
        let mut reg = crate::store::Registry::new();
        let mut cfg = Config::default();
        cfg.steam_skipped = vec!["12200".into()];
        let n = add_steam_game(&mut reg, &mut cfg, "12200", " Bully ", "t").unwrap();
        assert_eq!(n, "Bully");
        assert_eq!(reg["Bully"].app_id.as_deref(), Some("12200"));
        assert_eq!((cfg.steam_games.len(), cfg.steam_skipped.len()), (1, 0));
        // Second time: same game, no copy.
        assert_eq!(add_steam_game(&mut reg, &mut cfg, "12200", "Other name", "t").unwrap(), "Bully");
        assert_eq!((reg.len(), cfg.steam_games.len()), (1, 1));
        // A name clash with another game, and bad ids, fail.
        assert!(add_steam_game(&mut reg, &mut cfg, "99", "Bully", "t").is_err());
        // A folder copy with the same app ID is not the Steam game.
        reg.insert("Bully copy".into(), crate::store::Entry { app_id: Some("13".into()), folder: Some("D:/Games/Bully copy".into()), ..Default::default() });
        assert_eq!(add_steam_game(&mut reg, &mut cfg, "13", "Bully Steam", "t").unwrap(), "Bully Steam");
        assert!(add_steam_game(&mut reg, &mut cfg, "../x", "X", "t").is_err());
    }
}
