//! Data files in the app data folder. Same formats as the first (PowerShell) version,
//! so old files can be copied in as they are.
//!
//! config.json   settings (game folders, overrides)
//! sessions.csv  every play session: "Game","Start","End","Minutes"
//! games.json    every game ever found (folder, exe, Steam app ID, cover, details); never shrinks
//! userdata.json status, favorite, hidden per game
//! journal.json  game journal: entries (rating, review, tags) and the tag list
//! state.json    games playing right now, so a crash or shutdown can close the session later

use chrono::NaiveDateTime;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;

pub const TIME_FMT: &str = "%Y-%m-%dT%H:%M:%S";
pub const STATUSES: [&str; 7] = ["Backlog", "Plan to play", "Playing", "On hold", "Played", "Completed", "Dropped"];
/// Sessions shorter than this are check-ins (a quick look at the game).
pub const CHECKIN_MINUTES: f64 = 15.0;
pub const DEFAULT_IGNORE: &str = "unins|setup|redist|crash|report|launcher_helper|dxweb|vc_redist|QuickSFV";

pub fn fmt_time(t: NaiveDateTime) -> String {
    t.format(TIME_FMT).to_string()
}
pub fn parse_time(s: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(s.trim(), TIME_FMT).ok()
}

/// Read a JSON file. Files written by Windows PowerShell can start with a UTF-8 BOM.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// Write a JSON file safely: write a temp file, then replace the old one.
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(value).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)
}

/// A string, or a number written as a string (old files have both).
fn de_opt_string<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match Option::<Value>::deserialize(d)? {
        Some(Value::String(s)) if !s.is_empty() => Some(s),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    })
}

// ---------------------------------------------------------------- config.json

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct ExtraGame {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub folder: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub watch_folders: Vec<String>,
    pub extra_games: Vec<ExtraGame>,
    pub ignore_exe: String,
    pub manual_hours: BTreeMap<String, f64>,
    pub cover_app_ids: BTreeMap<String, Value>,
    pub launch_exe: BTreeMap<String, String>,
    /// Extra arguments for the Play button: { "Game name": "-fullscreen" }.
    pub launch_args: BTreeMap<String, String>,
    pub steam_language: String,
    pub poll_seconds: u64,
    pub start_at_login: bool,
    /// Look for a new GhostPlay version at start and once a day.
    pub check_updates: bool,
    /// Steam app IDs the user imported. Only these Steam games show.
    pub steam_games: Vec<String>,
    /// Steam app IDs the user chose not to import.
    pub steam_skipped: Vec<String>,
    /// Steam folder, when GhostPlay cannot find it.
    pub steam_path: String,
    /// Keys this version does not know (kept when the file is saved).
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            watch_folders: vec![],
            extra_games: vec![],
            ignore_exe: DEFAULT_IGNORE.into(),
            manual_hours: BTreeMap::new(),
            cover_app_ids: BTreeMap::new(),
            launch_exe: BTreeMap::new(),
            launch_args: BTreeMap::new(),
            steam_language: "english".into(),
            poll_seconds: 60,
            start_at_login: true,
            check_updates: true,
            steam_games: vec![],
            steam_skipped: vec![],
            steam_path: String::new(),
            other: Map::new(),
        }
    }
}

impl Config {
    pub fn cover_app_id(&self, name: &str) -> Option<String> {
        match self.cover_app_ids.get(name)? {
            Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        }
    }
    pub fn poll(&self) -> u64 {
        self.poll_seconds.max(5)
    }
}

// ---------------------------------------------------------------- games.json

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_seen: Option<String>,
    #[serde(default, deserialize_with = "de_opt_string", skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    #[serde(default, deserialize_with = "de_opt_string", skip_serializing_if = "Option::is_none")]
    pub meta_app_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe: Option<String>,
    /// Wikidata ID when the details came from Wikipedia (games not on Steam).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wiki_id: Option<String>,
    /// Steam's play time at the last check, in minutes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam_minutes: Option<f64>,
    /// Steam play time from before the import, in minutes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam_before: Option<f64>,
    /// Last time Steam saw the game played.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam_last: Option<String>,
    /// Time of the last Steam check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam_synced: Option<String>,
    /// GhostPlay minutes that Steam's total already holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam_counted: Option<f64>,
    /// GhostPlay sessions that Steam's total already holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam_counted_n: Option<usize>,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

impl Entry {
    /// The Steam app ID, only for a game from the Steam library.
    /// A folder game can share the ID (cover search), but Steam does not run it.
    pub fn steam_id(&self, cfg: &Config) -> Option<String> {
        self.app_id.clone().filter(|id| self.is_from_steam() && cfg.steam_games.contains(id))
    }
    /// No folder: a played Steam game added from the journal.
    pub fn is_from_steam(&self) -> bool {
        self.folder.as_deref().is_none_or(in_steam_library)
    }
}

/// Steam puts every game in "<library>/steamapps/common/<game>".
pub fn in_steam_library(folder: &str) -> bool {
    let parts: Vec<String> = folder.split(['/', '\\']).map(str::to_lowercase).collect();
    parts.windows(2).any(|w| w[0] == "steamapps" && w[1] == "common")
}

pub type Registry = BTreeMap<String, Entry>;

// ---------------------------------------------------------------- userdata.json

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct UserEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favorite: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    /// Poster (cover) the user picked: covers/custom-....jpg|png. Used before the fetched cover.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    /// Banner the user picked. Used before the fetched banner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hero: Option<String>,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

pub type UserData = BTreeMap<String, UserEntry>;

// ---------------------------------------------------------------- state.json

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct LiveFile {
    #[serde(rename = "Start")]
    pub start: String,
    #[serde(rename = "LastSeen")]
    pub last_seen: String,
}

// ---------------------------------------------------------------- sessions.csv

#[derive(Clone, Debug)]
pub struct Session {
    pub game: String,
    pub start: String,
    pub end: String,
    pub minutes: f64,
    /// "steam": time from Steam that GhostPlay did not see. Empty: tracked by GhostPlay.
    pub source: String,
}

/// Split one CSV line. Handles quoted fields with "" inside.
fn csv_fields(line: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}

pub fn read_sessions(path: &Path) -> Vec<Session> {
    let Ok(text) = fs::read_to_string(path) else { return vec![] };
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    let Some(header) = lines.next() else { return vec![] };
    let cols: Vec<String> = csv_fields(header).iter().map(|s| s.trim().to_lowercase()).collect();
    let idx = |name: &str| cols.iter().position(|c| c == name);
    let (Some(g), Some(s), Some(e), Some(m)) = (idx("game"), idx("start"), idx("end"), idx("minutes")) else { return vec![] };
    let src = idx("source");
    lines
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| {
            let f = csv_fields(l);
            Some(Session {
                game: f.get(g)?.clone(),
                start: f.get(s)?.clone(),
                end: f.get(e)?.clone(),
                minutes: f.get(m)?.trim().parse().ok()?,
                source: src.and_then(|i| f.get(i)).cloned().unwrap_or_default(),
            })
        })
        .collect()
}

/// Write all sessions again (temp file, then replace).
pub fn write_sessions(path: &Path, list: &[Session]) -> std::io::Result<()> {
    let tmp = path.with_extension("csv.tmp");
    fs::write(&tmp, HEADER)?;
    for s in list {
        append_session(&tmp, s)?;
    }
    fs::rename(&tmp, path)
}

const HEADER: &[u8] = b"\"Game\",\"Start\",\"End\",\"Minutes\",\"Source\"\r\n";

pub fn append_session(path: &Path, s: &Session) -> std::io::Result<()> {
    // Old files have no Source column: write them again with it first.
    if let Ok(text) = fs::read_to_string(path) {
        if !text.lines().next().unwrap_or("").to_lowercase().contains("source") {
            let mut all = read_sessions(path);
            all.push(s.clone());
            return write_sessions(path, &all);
        }
    }
    let q = |v: &str| format!("\"{}\"", v.replace('"', "\"\""));
    let minutes = if s.minutes.fract() == 0.0 { format!("{}", s.minutes as i64) } else { format!("{:.1}", s.minutes) };
    let new_file = !path.exists();
    let mut f = fs::OpenOptions::new().create(true).append(true).open(path)?;
    if new_file {
        f.write_all(HEADER)?;
    }
    f.write_all(format!("{},{},{},{},{}\r\n", q(&s.game), q(&s.start), q(&s.end), q(&minutes), q(&s.source)).as_bytes())
}

// ---------------------------------------------------------------- log

/// Append a line to tracker.log. The log is cut back when it gets bigger than 1 MB.
pub fn log(dir: &Path, msg: &str) {
    let path = dir.join("tracker.log");
    if fs::metadata(&path).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        let _ = fs::rename(&path, dir.join("tracker.old.log"));
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{}  {}", fmt_time(chrono::Local::now().naive_local()), msg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_steam_library_folders() {
        assert!(in_steam_library(r"D:\SteamLibrary\steamapps\common\Game"));
        assert!(in_steam_library("/Users/a/Library/Application Support/Steam/SteamApps/common/Game"));
        assert!(!in_steam_library(r"D:\Games\Game"));
        assert!(!in_steam_library(r"D:\Games\steamapps"));
    }
}
