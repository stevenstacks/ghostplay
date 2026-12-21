//! The tracker: finds games in the game folders, checks which ones run, and records sessions.
//! It runs on its own thread. A check happens every `pollSeconds`, or at once when woken
//! (after a Play click, a folder change or "Scan now").

use crate::steam;
use crate::steamlib;
use crate::wiki;
use crate::store::*;
use chrono::{Local, NaiveDateTime};
use regex::{Regex, RegexBuilder};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use tauri::{AppHandle, Emitter};

#[derive(Clone, Debug)]
pub struct Game {
    pub name: String,
    pub folder: String,
    /// Set for games imported from Steam.
    pub steam_id: Option<String>,
}

#[derive(Clone, Copy, Debug)]
pub struct Live {
    pub start: NaiveDateTime,
    pub last_seen: NaiveDateTime,
}

/// Everything the tracker and the window share. Lock `core` only for short work (no network).
pub struct Shared {
    pub dir: PathBuf,
    pub core: Mutex<Core>,
    pub wake: Mutex<Sender<()>>,
}

pub struct Core {
    pub cfg: Config,
    pub games: Vec<Game>,
    pub reg: Registry,
    pub live: BTreeMap<String, Live>,
    pub data: Value,
    pub known: HashSet<String>,
    /// Games whose cover is being fetched now (the window shows a loader).
    pub fetching: HashSet<String>,
}

impl Shared {
    pub fn file(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
    /// Ask the tracker thread for a check now.
    pub fn wake(&self) {
        if let Ok(tx) = self.wake.lock() {
            let _ = tx.send(());
        }
    }
    pub fn user_data(&self) -> UserData {
        let mut u: UserData = read_json(&self.file("userdata.json")).unwrap_or_default();
        migrate_statuses(&mut u);
        u
    }
    pub fn save_user_data(&self, u: &UserData) {
        let _ = write_json(&self.file("userdata.json"), u);
    }
    pub fn save_live(&self, live: &BTreeMap<String, Live>) {
        let map: BTreeMap<&String, LiveFile> = live.iter().map(|(k, v)| (k, LiveFile { start: fmt_time(v.start), last_seen: fmt_time(v.last_seen) })).collect();
        let _ = write_json(&self.file("state.json"), &map);
    }
    /// Save a session. Very short starts (under one minute) are not saved.
    pub fn add_session(&self, name: &str, start: NaiveDateTime, end: NaiveDateTime) {
        self.add_session_from(name, start, end, "");
    }
    pub fn add_session_from(&self, name: &str, start: NaiveDateTime, end: NaiveDateTime, source: &str) {
        let minutes = ((end - start).num_seconds() as f64 / 60.0 * 10.0).round() / 10.0;
        if minutes < 1.0 {
            return;
        }
        let s = Session { game: name.into(), start: fmt_time(start), end: fmt_time(end), minutes, source: source.into() };
        if let Err(e) = append_session(&self.file("sessions.csv"), &s) {
            log(&self.dir, &format!("Cannot save session for {name}: {e}"));
        } else {
            log(&self.dir, &format!("Session: {name}  {minutes} min"));
        }
    }
    /// Rebuild the data for the window (call with the core locked).
    pub fn rebuild(&self, core: &mut Core) {
        let user = self.user_data();
        let sessions = read_sessions(&self.file("sessions.csv"));
        let (data, known) = build_data(&self.dir, core, &user, &sessions);
        core.data = data;
        core.known = known;
    }
}

/// Old status names: "Not played" is now "Backlog", "Abandoned" is now "Dropped".
fn migrate_statuses(u: &mut UserData) {
    for e in u.values_mut() {
        match e.status.as_deref() {
            Some("Not played") => e.status = Some("Backlog".into()),
            Some("Abandoned") => e.status = Some("Dropped".into()),
            Some("Beaten") => e.status = Some("Completed".into()),
            _ => {}
        }
    }
}

fn now() -> NaiveDateTime {
    Local::now().naive_local()
}

fn ignore_regex(cfg: &Config) -> Option<Regex> {
    let src = if cfg.ignore_exe.trim().is_empty() { DEFAULT_IGNORE } else { cfg.ignore_exe.as_str() };
    RegexBuilder::new(src).case_insensitive(true).build().ok()
}

#[cfg(windows)]
fn is_hidden(e: &fs::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    e.file_name().to_string_lossy().starts_with('.') || e.metadata().map(|m| m.file_attributes() & 0x2 != 0).unwrap_or(false)
}
#[cfg(not(windows))]
fn is_hidden(e: &fs::DirEntry) -> bool {
    e.file_name().to_string_lossy().starts_with('.')
}

/// Every folder inside a game folder is one game. On macOS an "X.app" bundle is the game "X".
pub fn game_list(cfg: &Config) -> Vec<Game> {
    let mut list = vec![];
    for wf in &cfg.watch_folders {
        let Ok(rd) = fs::read_dir(wf) else { continue };
        for e in rd.flatten() {
            if !e.path().is_dir() || is_hidden(&e) {
                continue;
            }
            let raw = e.file_name().to_string_lossy().to_string();
            let name = raw.strip_suffix(".app").unwrap_or(&raw).to_string();
            list.push(Game { name, folder: trim_sep(&e.path().to_string_lossy()), steam_id: None });
        }
    }
    for g in &cfg.extra_games {
        if !g.name.trim().is_empty() && !g.folder.trim().is_empty() && Path::new(&g.folder).is_dir() {
            list.push(Game { name: g.name.clone(), folder: trim_sep(&g.folder), steam_id: None });
        }
    }
    // Only Steam games the user imported. A folder game with the same name wins.
    if !cfg.steam_games.is_empty() {
        for sg in steam_installed(cfg) {
            if cfg.steam_games.contains(&sg.app_id) && !list.iter().any(|g| g.name == sg.name) {
                list.push(Game { name: sg.name, folder: sg.folder, steam_id: Some(sg.app_id) });
            }
        }
    }
    list
}

/// The Steam folder, looked up once (the lookup starts a program on Windows).
pub fn steam_root(cfg: &Config) -> Option<PathBuf> {
    static ROOT: Mutex<Option<(String, Option<PathBuf>)>> = Mutex::new(None);
    let mut r = ROOT.lock().unwrap();
    if r.as_ref().map(|(k, _)| k != &cfg.steam_path).unwrap_or(true) {
        *r = Some((cfg.steam_path.clone(), steamlib::steam_root(&cfg.steam_path)));
    }
    r.as_ref().and_then(|(_, p)| p.clone())
}

pub fn steam_installed(cfg: &Config) -> Vec<steamlib::SteamGame> {
    steam_root(cfg).map(|r| steamlib::installed(&r)).unwrap_or_default()
}

/// Steam time that GhostPlay did not see (GhostPlay was not running).
/// Steam keeps only a total per game, so: Steam's increase - GhostPlay time Steam has not counted yet.
/// Steam can write a session's time late, so we keep running totals, not time windows.
/// The first check keeps Steam's total as "before GhostPlay".
fn steam_sync(sh: &Shared, core: &mut Core, sessions: &[Session]) -> bool {
    if core.cfg.steam_games.is_empty() {
        return false;
    }
    let Some(root) = steam_root(&core.cfg) else { return false };
    let times = steamlib::playtimes(&root);
    let now = now();
    let mut changed = false;
    let ids: Vec<(String, String)> = core
        .reg
        .iter()
        .filter_map(|(n, e)| e.steam_id(&core.cfg).map(|id| (n.clone(), id)))
        .collect();
    for (name, id) in ids {
        // A running game: Steam writes its time only at the end.
        if core.live.contains_key(&name) {
            continue;
        }
        // No value can be a half-written file. A zero would add the full total again later.
        let Some(&(total, last)) = times.get(&id) else { continue };
        let mine: Vec<&Session> = sessions.iter().filter(|s| s.game == name && s.source.is_empty()).collect();
        let (sum, n): (f64, usize) = (mine.iter().map(|s| s.minutes).sum(), mine.len());
        let e = core.reg.get_mut(&name).unwrap();
        // Older data: sessions before the last check were counted.
        let (counted, counted_n) = match e.steam_counted {
            Some(c) => (c, e.steam_counted_n.unwrap_or(n)),
            None => {
                let since = e.steam_synced.as_deref().and_then(parse_time);
                let old: Vec<&&Session> = mine.iter().filter(|s| since.is_some_and(|t| parse_time(&s.end).is_some_and(|x| x <= t))).collect();
                (old.iter().map(|s| s.minutes).sum(), old.len())
            }
        };
        let last_time = chrono::DateTime::from_timestamp(last, 0).filter(|_| last > 0).map(|t| fmt_time(t.with_timezone(&Local).naive_local()));
        if last_time.is_some() && e.steam_last != last_time {
            e.steam_last = last_time;
            changed = true;
        }
        let mut now_counted = (sum, n);
        match e.steam_minutes {
            None => {
                e.steam_before = (total > 0.0).then_some(total);
            }
            Some(known) if total > known => {
                let open = (sum - counted).max(0.0);
                let open_n = n.saturating_sub(counted_n) as f64;
                let delta = total - known;
                let missed = delta - open;
                // Steam also counts launch scripts and rounds to minutes: allow for that per session.
                if missed >= 2.0 + 1.5 * open_n {
                    let end = chrono::DateTime::from_timestamp(last, 0).map(|t| t.with_timezone(&Local).naive_local()).filter(|t| *t <= now).unwrap_or(now);
                    sh.add_session_from(&name, end - chrono::Duration::seconds((missed * 60.0) as i64), end, "steam");
                    log(&sh.dir, &format!("Steam time added: {name}  {missed:.0} min"));
                } else if open - delta > open_n {
                    // Steam has not counted all sessions yet. The rest comes in a later check.
                    now_counted = (counted + delta, counted_n);
                }
            }
            Some(known) if total == known && e.steam_counted.is_some() => continue,
            Some(known) if total == known => now_counted = (counted, counted_n),
            // Lower total: Steam was reset. Start again from here.
            Some(_) => {}
        }
        e.steam_counted = Some(now_counted.0);
        e.steam_counted_n = Some(now_counted.1);
        e.steam_minutes = Some(total);
        e.steam_synced = Some(fmt_time(now));
        changed = true;
    }
    changed
}

/// The game's own uninstaller (Inno Setup names it unins000.exe), if the folder has one.
pub fn find_uninstaller(folder: &str) -> Option<PathBuf> {
    fs::read_dir(folder).ok()?.flatten().map(|e| e.path()).find(|p| {
        let n = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        n.len() == 12 && n.starts_with("unins") && n.ends_with(".exe") && n[5..8].bytes().all(|c| c.is_ascii_digit()) && p.is_file()
    })
}

/// Bytes of all files below a folder. Links are not followed, so nothing counts twice.
pub fn dir_size(p: &Path) -> u64 {
    let Ok(rd) = fs::read_dir(p) else { return 0 };
    rd.flatten()
        .map(|e| match e.path().symlink_metadata() {
            Ok(m) if m.is_dir() => dir_size(&e.path()),
            Ok(m) if m.is_file() => m.len(),
            _ => 0,
        })
        .sum()
}

pub fn trim_sep(p: &str) -> String {
    let t = p.trim_end_matches(['\\', '/']);
    if t.is_empty() || t.ends_with(':') { p.to_string() } else { t.to_string() }
}

/// The exe that the Play button starts. Windows: the biggest .exe in the folder (not an
/// uninstaller), first at the top level, then two levels down. macOS: the .app bundle.
pub fn find_exe(folder: &str, ignore: Option<&Regex>) -> Option<String> {
    let root = Path::new(folder);
    if !root.is_dir() {
        return None;
    }
    if folder.ends_with(".app") {
        return Some(folder.to_string());
    }
    let mac = cfg!(target_os = "macos");
    for max_depth in [0usize, 2] {
        let mut best: Option<(u64, PathBuf)> = None;
        let mut dirs = vec![(root.to_path_buf(), 0usize)];
        while let Some((dir, depth)) = dirs.pop() {
            let Ok(rd) = fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                let name = e.file_name().to_string_lossy().to_string();
                let stem = Path::new(&name).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                let skip = ignore.map(|r| r.is_match(&stem)).unwrap_or(false);
                if p.is_dir() {
                    if mac && name.ends_with(".app") {
                        if !skip && best.is_none() {
                            best = Some((u64::MAX, p.clone()));
                        }
                    } else if depth < max_depth && !name.starts_with('_') {
                        dirs.push((p, depth + 1));
                    }
                    continue;
                }
                if mac || skip || !name.to_lowercase().ends_with(".exe") {
                    continue;
                }
                let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                if best.as_ref().map(|(s, _)| size > *s).unwrap_or(true) {
                    best = Some((size, p));
                }
            }
        }
        if let Some((_, p)) = best {
            return Some(p.to_string_lossy().to_string());
        }
    }
    None
}

/// Arguments for an emulator that is in the game folder. Cemu (Wii U): start the game directly
/// with -g and the base game file (code/*.rpx). Updates (0005000e) and DLC (0005000c) in mlc01
/// are not the game: Cemu loads them by itself.
pub fn emulator_args(exe: &str, folder: &str) -> Option<String> {
    let name = Path::new(exe).file_name()?.to_string_lossy().to_lowercase();
    if name != "cemu.exe" && name != "cemu" {
        return None;
    }
    let mut found: Vec<PathBuf> = vec![];
    let mut dirs = vec![(PathBuf::from(folder), 0usize)];
    while let Some((dir, depth)) = dirs.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                let low = p.to_string_lossy().to_lowercase();
                let skip = ["shadercache", "graphicpacks", "0005000e", "0005000c"].iter().any(|s| low.ends_with(s));
                if depth < 7 && !skip {
                    dirs.push((p, depth + 1));
                }
            } else if p.extension().map(|x| x.eq_ignore_ascii_case("rpx")).unwrap_or(false)
                && p.parent().and_then(|d| d.file_name()).map(|d| d.eq_ignore_ascii_case("code")).unwrap_or(false)
            {
                found.push(p);
            }
        }
    }
    // A game folder outside mlc01 first (that is where a dumped game usually is).
    found.sort_by_key(|p| p.to_string_lossy().to_lowercase().contains("mlc01"));
    found.first().map(|p| format!("-g \"{}\"", p.to_string_lossy()))
}

/// Games with at least one process whose exe is inside the game folder.
fn running_games(sys: &mut System, games: &[Game], ignore: Option<&Regex>) -> HashSet<String> {
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet));
    let paths: Vec<String> = sys
        .processes()
        .values()
        .filter_map(|p| {
            let exe = p.exe()?;
            let stem = exe.file_stem()?.to_string_lossy();
            if ignore.map(|r| r.is_match(&stem)).unwrap_or(false) {
                return None;
            }
            Some(exe.to_string_lossy().to_lowercase())
        })
        .collect();
    games
        .iter()
        .filter(|g| {
            let prefix = format!("{}{}", g.folder.to_lowercase(), MAIN_SEPARATOR);
            paths.iter().any(|p| p.starts_with(&prefix))
        })
        .map(|g| g.name.clone())
        .collect()
}

/// Data for the window: one entry per game ever found or played, plus all sessions.
fn build_data(dir: &Path, core: &Core, user: &UserData, sessions: &[Session]) -> (Value, HashSet<String>) {
    let now = now();
    let mut names: Vec<String> = core.reg.keys().cloned().chain(sessions.iter().map(|s| s.game.clone())).collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    let mut games = vec![];
    for n in &names {
        let mine: Vec<&Session> = sessions.iter().filter(|s| &s.game == n).collect();
        let mut minutes: f64 = mine.iter().map(|s| s.minutes).sum();
        let mut last = mine.iter().filter_map(|s| parse_time(&s.end)).max();
        let mut first = mine.iter().filter_map(|s| parse_time(&s.start)).min();
        let live = core.live.get(n);
        if let Some(l) = live {
            minutes += (l.last_seen - l.start).num_seconds() as f64 / 60.0;
            last = Some(now);
            first = first.or(Some(l.start));
        }
        minutes += core.cfg.manual_hours.get(n).copied().unwrap_or(0.0) * 60.0;
        let g = core.games.iter().find(|g| &g.name == n);
        let r = core.reg.get(n);
        let steam_id = r.and_then(|r| r.steam_id(&core.cfg));
        let steam_before = r.and_then(|r| r.steam_before).filter(|_| steam_id.is_some());
        minutes += steam_before.unwrap_or(0.0);
        // Steam's last-played date counts too, for play outside GhostPlay.
        if let Some(t) = r.and_then(|r| r.steam_last.as_deref()).filter(|_| steam_id.is_some()).and_then(parse_time) {
            last = last.max(Some(t));
        }
        let u = user.get(n);
        let custom_cover = u.and_then(|u| u.cover.clone()).filter(|c| dir.join(c).exists());
        let custom_hero = u.and_then(|u| u.hero.clone()).filter(|c| dir.join(c).exists());
        let mut meta = r.and_then(|r| r.meta.clone());
        if let Some(h) = &custom_hero {
            let m = meta.get_or_insert_with(|| json!({}));
            if let Some(o) = m.as_object_mut() {
                o.insert("hero".into(), json!(h));
            }
        }
        let can_launch = g.is_some() && (steam_id.is_some() || r.and_then(|r| r.exe.as_ref()).is_some() || core.cfg.launch_exe.contains_key(n));
        games.push(json!({
            "name": n,
            "folder": g.map(|g| g.folder.clone()).or_else(|| r.and_then(|r| r.folder.clone())),
            "installed": g.is_some(),
            "cover": custom_cover.clone().or_else(|| r.and_then(|r| r.cover.clone())),
            "meta": meta,
            "customCover": custom_cover.is_some(),
            "customHero": custom_hero.is_some(),
            "canLaunch": can_launch,
            "uninstaller": steam_id.is_none() && g.is_some_and(|g| find_uninstaller(&g.folder).is_some()),
            "steam": steam_id,
            "appId": r.and_then(|r| r.app_id.clone()),
            "steamBefore": steam_before,
            "minutes": (minutes * 10.0).round() / 10.0,
            // The Steam total shows as one row in the history, so it counts as one.
            "sessions": mine.len() + live.is_some() as usize + steam_before.is_some() as usize,
            "lastPlayed": last.map(fmt_time),
            "firstPlayed": first.map(fmt_time),
            "playing": live.is_some(),
            "loading": core.fetching.contains(n),
            "playingSince": live.map(|l| fmt_time(l.start)),
            "status": u.and_then(|u| u.status.clone()),
            "favorite": u.and_then(|u| u.favorite).unwrap_or(false),
            "hidden": u.and_then(|u| u.hidden).unwrap_or(false),
        }));
    }
    let all: Vec<Value> = sessions.iter().map(|s| json!({ "game": s.game, "start": s.start, "end": s.end, "minutes": s.minutes, "source": s.source, "checkin": s.minutes < CHECKIN_MINUTES })).collect();
    let data = json!({ "generated": fmt_time(now), "statuses": STATUSES, "checkinMinutes": CHECKIN_MINUTES, "games": games, "sessions": all });
    (data, names.into_iter().collect())
}

/// Add new games to games.json and keep folders up to date (no network).
pub fn add_new_games(dir: &Path, reg: &mut Registry, games: &[Game]) -> bool {
    let mut changed = false;
    for g in games {
        match reg.get_mut(&g.name) {
            None => {
                reg.insert(g.name.clone(), Entry { folder: Some(g.folder.clone()), first_seen: Some(fmt_time(now())), app_id: g.steam_id.clone(), ..Default::default() });
                log(dir, &format!("New game found: {}", g.name));
                changed = true;
            }
            Some(e) if e.folder.as_deref() != Some(g.folder.as_str()) || (g.steam_id.is_some() && e.app_id != g.steam_id) => {
                e.folder = Some(g.folder.clone());
                if g.steam_id.is_some() {
                    e.app_id = g.steam_id.clone();
                }
                changed = true;
            }
            _ => {}
        }
    }
    changed
}

/// Delete the fetched images of an entry that is gone. Keep files another entry still uses.
pub fn delete_art(dir: &Path, reg: &Registry, gone: &Entry) {
    let files = |e: &Entry| -> Vec<String> {
        let m = e.meta.as_ref();
        [e.cover.clone(), m.and_then(|m| m["hero"].as_str().map(String::from)), m.and_then(|m| m["logo"].as_str().map(String::from))]
            .into_iter()
            .flatten()
            .filter(|f| f.starts_with("covers/"))
            .collect()
    };
    let used: HashSet<String> = reg.values().flat_map(files).collect();
    for f in files(gone).into_iter().filter(|f| !used.contains(f)) {
        let _ = fs::remove_file(dir.join(f));
    }
}

/// Uninstalled games with nothing worth keeping: no play time, no favorite, no own images,
/// no journal entry, and no status the user set. "Playing" counts as unset, because the tracker sets it.
fn forget_unused(dir: &Path, core: &mut Core, user: &mut UserData, sessions: &[Session], journal_games: &HashSet<String>) -> bool {
    let gone: Vec<String> = core
        .reg
        .keys()
        .filter(|n| {
            let u = user.get(*n);
            !core.games.iter().any(|g| &g.name == *n)
                && !core.live.contains_key(*n)
                && !sessions.iter().any(|s| &s.game == *n)
                && !core.cfg.manual_hours.contains_key(*n)
                && core.reg[*n].steam_before.is_none()
                && !journal_games.contains(*n)
                && !u.and_then(|u| u.favorite).unwrap_or(false)
                && u.map(|u| u.cover.is_none() && u.hero.is_none()).unwrap_or(true)
                && matches!(u.and_then(|u| u.status.as_deref()), None | Some("") | Some("Backlog") | Some("Plan to play") | Some("Playing"))
        })
        .cloned()
        .collect();
    for n in &gone {
        if let Some(e) = core.reg.remove(n) {
            delete_art(dir, &core.reg, &e);
        }
        user.remove(n);
        log(dir, &format!("Forgot uninstalled game with no play time: {n}"));
    }
    !gone.is_empty()
}

/// Covers are tried once per start. A game added again (new first-seen time) is tried again.
fn cover_key(name: &str, e: &Entry, cfg: &Config) -> String {
    format!("{name}|{}|{}", cfg.cover_app_id(name).unwrap_or_default(), e.first_seen.as_deref().unwrap_or(""))
}

/// Fetch what is missing: cover, details, tags (network), and the exe for Play.
fn fill_missing(dir: &Path, reg: &mut Registry, cfg: &Config, tried: &mut HashSet<String>) -> bool {
    let covers = dir.join("covers");
    let _ = fs::create_dir_all(&covers);
    let ignore = ignore_regex(cfg);
    let mut changed = false;
    for (name, e) in reg.iter_mut() {
        // Cover: once per tracker start. A new app ID in coverAppIds replaces the old cover.
        // Steam games: their own app ID, never a name search (it can find another game).
        let want = cfg.cover_app_id(name).or_else(|| e.steam_id(cfg));
        let missing_file = e.cover.as_ref().map(|c| !dir.join(c).exists()).unwrap_or(true);
        let wrong = want.as_ref().is_some_and(|w| e.app_id.as_ref() != Some(w) || e.cover.as_deref() != Some(format!("covers/{w}.jpg").as_str()));
        let need = missing_file || wrong;
        let key = cover_key(name, e, cfg);
        if need && tried.insert(key) {
            match want.clone().or_else(|| steam::find_app_id(name, e.folder.as_deref(), cfg)) {
                Some(id) if steam::get_cover(&id, &covers) => {
                    e.app_id = Some(id.clone());
                    e.cover = Some(format!("covers/{id}.jpg"));
                    log(dir, &format!("Cover saved: {name} (app {id})"));
                    changed = true;
                }
                Some(id) => {
                    log(dir, &format!("No portrait art on Steam: {name} (app {id})"));
                    if e.app_id.is_none() {
                        e.app_id = Some(id);
                        changed = true;
                    }
                }
                None => log(dir, &format!("No cover found: {name}")),
            }
        }
        // Not on Steam (for example a console game in an emulator): box art and details from
        // Wikipedia and Wikidata, once per tracker start.
        let no_cover = e.cover.as_ref().map(|c| !dir.join(c).exists()).unwrap_or(true);
        if e.app_id.is_none() && (no_cover || e.meta.is_none()) && tried.insert(format!("wiki|{name}|{}", e.first_seen.as_deref().unwrap_or(""))) {
            match wiki::lookup(dir, name) {
                Some(r) => {
                    if r.cover.is_some() {
                        e.cover = r.cover;
                    }
                    e.meta = Some(r.meta);
                    e.wiki_id = Some(r.qid);
                    changed = true;
                }
                None => log(dir, &format!("No details on Wikipedia: {name}")),
            }
        }
        // Details: once per app ID.
        if let Some(id) = e.app_id.clone() {
            if e.meta_app_id.as_deref() != Some(id.as_str()) && tried.insert(format!("meta|{name}|{id}|{}", e.first_seen.as_deref().unwrap_or(""))) {
                if let Some(meta) = steam::get_meta(dir, name, &id, &cfg.steam_language) {
                    e.meta = Some(meta);
                    e.meta_app_id = Some(id);
                    changed = true;
                }
            }
        }
        // Older entries have no Steam tags yet.
        if let (Some(id), Some(Value::Object(m))) = (e.app_id.clone(), e.meta.as_mut()) {
            if !m.contains_key("tags") && tried.insert(format!("tags|{name}|{}", e.first_seen.as_deref().unwrap_or(""))) {
                let tags = steam::get_tags(&id);
                if !tags.is_empty() {
                    m.insert("tags".into(), json!(tags));
                    changed = true;
                }
            }
        }
        // Exe for the Play button. Look again if the old exe is gone.
        if e.exe.as_ref().map(|x| !Path::new(x).exists()).unwrap_or(true) {
            if let Some(folder) = e.folder.clone() {
                if let Some(exe) = find_exe(&folder, ignore.as_ref()) {
                    if e.exe.as_deref() != Some(exe.as_str()) {
                        e.exe = Some(exe);
                        changed = true;
                    }
                }
            }
        }
    }
    changed
}

/// Take fetched details. The Steam counts may be newer.
fn take_details(slot: &mut Entry, mut e: Entry) {
    e.steam_minutes = slot.steam_minutes;
    e.steam_before = slot.steam_before;
    e.steam_last = slot.steam_last.take();
    e.steam_synced = slot.steam_synced.take();
    e.steam_counted = slot.steam_counted;
    e.steam_counted_n = slot.steam_counted_n;
    *slot = e;
}

/// One check: new games, running games, sessions. Then fill in covers and details.
fn tick(app: &AppHandle, sh: &Shared, sys: &mut System, tried: &mut HashSet<String>) {
    let dir = sh.dir.clone();
    // config.json is read again on every check, so hand edits work without a restart.
    let cfg: Config = read_json(&sh.file("config.json")).unwrap_or_else(|| sh.core.lock().unwrap().cfg.clone());
    let games = game_list(&cfg);
    let ignore = ignore_regex(&cfg);
    let running = running_games(sys, &games, ignore.as_ref());
    let now = now();
    let poll = cfg.poll() as i64;

    let mut reg = {
        let mut core = sh.core.lock().unwrap();
        if add_new_games(&dir, &mut core.reg, &games) {
            let _ = write_json(&sh.file("games.json"), &core.reg);
        }
        let names: Vec<String> = core.live.keys().cloned().collect();
        for n in names {
            let l = core.live[&n];
            if !running.contains(&n) {
                sh.add_session(&n, l.start, now);
                core.live.remove(&n);
            } else if (now - l.last_seen).num_seconds() > poll * 3 {
                // The PC was asleep: end the session at the last check, then start a new one.
                sh.add_session(&n, l.start, l.last_seen);
                core.live.insert(n, Live { start: now, last_seen: now });
            } else {
                core.live.get_mut(&n).unwrap().last_seen = now;
            }
        }
        for n in &running {
            if core.live.contains_key(n) {
                continue;
            }
            core.live.insert(n.clone(), Live { start: now, last_seen: now });
            log(&dir, &format!("Started: {n}"));
            // First play: set the status to "Playing" if it is empty, "Backlog" or "Plan to play".
            let mut u = sh.user_data();
            let e = u.entry(n.clone()).or_default();
            if matches!(e.status.as_deref(), None | Some("") | Some("Backlog") | Some("Plan to play")) {
                e.status = Some("Playing".into());
                sh.save_user_data(&u);
            }
        }
        sh.save_live(&core.live);
        core.cfg = cfg.clone();
        core.games = games;
        // Same test as fill_missing: no cover file and not tried since start.
        let covers_dir = dir.clone();
        core.fetching = core
            .reg
            .iter()
            .filter(|(n, e)| e.cover.as_ref().map(|c| !covers_dir.join(c).exists()).unwrap_or(true) && !tried.contains(&cover_key(n, e, &cfg)))
            .map(|(n, _)| n.clone())
            .collect();
        let mut user = sh.user_data();
        let sessions = read_sessions(&sh.file("sessions.csv"));
        let journal_games = crate::journal::linked_games(&sh.file("journal.json"));
        if forget_unused(&dir, &mut core, &mut user, &sessions, &journal_games) {
            let _ = write_json(&sh.file("games.json"), &core.reg);
            sh.save_user_data(&user);
        }
        if steam_sync(sh, &mut core, &sessions) {
            let _ = write_json(&sh.file("games.json"), &core.reg);
        }
        sh.rebuild(&mut core);
        core.reg.clone()
    };
    let _ = app.emit("data-changed", ());

    // Network work happens without the lock, so the window stays fast.
    let changed = fill_missing(&dir, &mut reg, &cfg, tried);
    let was_fetching = !std::mem::take(&mut sh.core.lock().unwrap().fetching).is_empty();
    if changed {
        let mut core = sh.core.lock().unwrap();
        // Take the fetched details. Skip games removed meanwhile.
        for (name, e) in reg {
            if let Some(slot) = core.reg.get_mut(&name) {
                take_details(slot, e);
            }
        }
        let _ = write_json(&sh.file("games.json"), &core.reg);
        sh.rebuild(&mut core);
        drop(core);
        let _ = app.emit("data-changed", ());
    } else if was_fetching {
        sh.rebuild(&mut sh.core.lock().unwrap());
        let _ = app.emit("data-changed", ());
    }
}

/// Close sessions left open by a crash or shutdown, at the last time the game was seen.
pub fn close_old_sessions(sh: &Shared) {
    let path = sh.file("state.json");
    if let Some(old) = read_json::<BTreeMap<String, LiveFile>>(&path) {
        for (name, l) in old {
            if let (Some(s), Some(e)) = (parse_time(&l.start), parse_time(&l.last_seen)) {
                sh.add_session(&name, s, e);
            }
        }
    }
    let _ = fs::remove_file(path);
}

/// On Quit: end the sessions of games that still run, now.
pub fn end_all_sessions(sh: &Shared) {
    if let Ok(mut core) = sh.core.lock() {
        let now = now();
        let live = std::mem::take(&mut core.live);
        for (name, l) in live {
            sh.add_session(&name, l.start, now);
        }
        sh.save_live(&core.live);
    }
}

/// Seconds between quick checks while a game runs.
const QUICK_SECONDS: u64 = 5;

pub fn run(app: AppHandle, sh: Arc<Shared>, rx: Receiver<()>) {
    let mut sys = match System::new() {
        Ok(s) => s,
        Err(e) => {
            log(&sh.dir, &format!("Cannot read running programs, tracking is off: {e}"));
            return;
        }
    };
    let mut tried = HashSet::new();
    tick(&app, &sh, &mut sys, &mut tried);
    let mut last_full = now();
    loop {
        // While a game runs, check every 5 seconds whether it still runs, so the end of a session
        // shows up fast. This quick check only compares names; the full check (save, refresh the
        // window) runs when a game starts or stops, when woken, or every pollSeconds.
        let (poll, playing, games, ignore) = {
            let c = sh.core.lock().unwrap();
            (c.cfg.poll(), c.live.keys().cloned().collect::<HashSet<String>>(), c.games.clone(), ignore_regex(&c.cfg))
        };
        let wait = if playing.is_empty() { poll } else { QUICK_SECONDS.min(poll) };
        match rx.recv_timeout(Duration::from_secs(wait)) {
            Ok(()) => while rx.try_recv().is_ok() {}, // several wake-ups count as one
            Err(RecvTimeoutError::Timeout) => {
                // Wall clock, so time asleep counts too: after a sleep the full check runs at once.
                let due = (now() - last_full).num_seconds() >= poll as i64;
                if !playing.is_empty() && !due && running_games(&mut sys, &games, ignore.as_ref()) == playing {
                    continue;
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
        tick(&app, &sh, &mut sys, &mut tried);
        last_full = now();
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_only_inno_uninstallers() {
        let dir = std::env::temp_dir().join(format!("gp-unins-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("uninstall.exe"), b"").unwrap();
        fs::write(dir.join("unins000.dat"), b"").unwrap();
        assert_eq!(find_uninstaller(&dir.to_string_lossy()), None);
        fs::write(dir.join("unins001.exe"), b"").unwrap();
        assert_eq!(find_uninstaller(&dir.to_string_lossy()), Some(dir.join("unins001.exe")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dir_size_counts_nested_files() {
        let dir = std::env::temp_dir().join(format!("gp-size-{}", std::process::id()));
        fs::create_dir_all(dir.join("a/b")).unwrap();
        fs::write(dir.join("x.bin"), [0u8; 100]).unwrap();
        fs::write(dir.join("a/b/y.bin"), [0u8; 50]).unwrap();
        assert_eq!(dir_size(&dir), 150);
        assert_eq!(dir_size(&dir.join("missing")), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    fn core_with(names: &[&str], installed: &[&str]) -> Core {
        Core {
            cfg: Config::default(),
            games: installed.iter().map(|n| Game { name: n.to_string(), folder: format!("D:/g/{n}"), steam_id: None }).collect(),
            reg: names.iter().map(|n| (n.to_string(), Entry::default())).collect(),
            live: BTreeMap::new(),
            data: Value::Null,
            known: HashSet::new(),
            fetching: HashSet::new(),
        }
    }

    #[test]
    fn forgets_only_unused_uninstalled_games() {
        let dir = std::env::temp_dir().join("ghostplay-test-forget");
        let _ = fs::create_dir_all(&dir);
        let mut core = core_with(&["Gta", "Re2", "Fav", "Done", "Mio"], &["Mio"]);
        let mut user = UserData::new();
        user.insert("Gta".into(), UserEntry { status: Some("Playing".into()), ..Default::default() });
        user.insert("Fav".into(), UserEntry { favorite: Some(true), ..Default::default() });
        user.insert("Done".into(), UserEntry { status: Some("Completed".into()), ..Default::default() });
        let sessions = vec![Session { game: "Re2".into(), start: "2026-12-01T10:00:00".into(), end: "2026-12-01T12:00:00".into(), minutes: 120.0, source: String::new() }];
        assert!(forget_unused(&dir, &mut core, &mut user, &sessions, &HashSet::new()));
        let left: Vec<&str> = core.reg.keys().map(|s| s.as_str()).collect();
        assert_eq!(left, ["Done", "Fav", "Mio", "Re2"]);
        assert!(!user.contains_key("Gta"));
    }

    #[test]
    fn keeps_journal_game_without_sessions() {
        let dir = std::env::temp_dir().join("ghostplay-test-forget-journal");
        let _ = fs::create_dir_all(&dir);
        let mut core = core_with(&["Journal", "Plain"], &[]);
        let mut user = UserData::new();
        let keep: HashSet<String> = ["Journal".to_string()].into();
        assert!(forget_unused(&dir, &mut core, &mut user, &[], &keep));
        assert!(core.reg.contains_key("Journal"));
        assert!(!core.reg.contains_key("Plain"));
    }

    #[test]
    fn old_status_names_move() {
        let mut u = UserData::new();
        for (n, s) in [("A", "Abandoned"), ("B", "Not played"), ("C", "Beaten")] {
            u.insert(n.into(), UserEntry { status: Some(s.into()), ..Default::default() });
        }
        migrate_statuses(&mut u);
        assert_eq!(u["A"].status.as_deref(), Some("Dropped"));
        assert_eq!(u["B"].status.as_deref(), Some("Backlog"));
        assert_eq!(u["C"].status.as_deref(), Some("Completed"));
    }

    #[test]
    fn sessions_survive_a_rewrite() {
        let path = std::env::temp_dir().join("ghostplay-test-sessions.csv");
        let list = vec![Session { game: "A \"quoted\" game".into(), start: "2026-12-01T10:00:00".into(), end: "2026-12-01T10:30:00".into(), minutes: 30.5, source: "steam".into() }];
        write_sessions(&path, &list).unwrap();
        let back = read_sessions(&path);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].game, list[0].game);
        assert_eq!(back[0].minutes, 30.5);
        assert_eq!(back[0].source, "steam");
        write_sessions(&path, &[]).unwrap();
        assert!(read_sessions(&path).is_empty());
    }

    /// Fake Steam folder with one game and a play time.
    fn fake_steam(dir: &Path, minutes: u32) {
        let cfg = dir.join("userdata/1/config");
        fs::create_dir_all(&cfg).unwrap();
        fs::create_dir_all(dir.join("steamapps")).unwrap();
        let text = format!("\"UserLocalConfigStore\" {{ \"Software\" {{ \"Valve\" {{ \"Steam\" {{ \"apps\" {{ \"10\" {{ \"Playtime\" \"{minutes}\" \"LastPlayed\" \"1700000000\" }} }} }} }} }} }}");
        fs::write(cfg.join("localconfig.vdf"), text).unwrap();
    }

    #[test]
    fn steam_time_counts_once() {
        let dir = std::env::temp_dir().join("ghostplay-test-steam");
        let _ = fs::remove_dir_all(&dir);
        let steam = dir.join("Steam");
        fake_steam(&steam, 100);
        let mut core = core_with(&["Game"], &["Game"]);
        core.reg.get_mut("Game").unwrap().app_id = Some("10".into());
        core.cfg.steam_games = vec!["10".into()];
        core.cfg.steam_path = steam.to_string_lossy().to_string();
        let (tx, _rx) = std::sync::mpsc::channel();
        let sh = Shared { dir: dir.clone(), core: Mutex::new(core_with(&[], &[])), wake: Mutex::new(tx) };

        // Import: the 100 Steam minutes count as "before GhostPlay".
        assert!(steam_sync(&sh, &mut core, &[]));
        assert_eq!(core.reg["Game"].steam_before, Some(100.0));

        // Steam +30, GhostPlay tracked 20 of them: 10 minutes were missed.
        fake_steam(&steam, 130);
        let s = |day: u32| Session { game: "Game".into(), start: format!("2999-01-{day:02}T10:00:00"), end: format!("2999-01-{day:02}T10:20:00"), minutes: 20.0, source: String::new() };
        let mut all = vec![s(1)];
        steam_sync(&sh, &mut core, &all);
        let saved = read_sessions(&dir.join("sessions.csv"));
        assert_eq!(saved.len(), 1);
        assert_eq!((saved[0].minutes, saved[0].source.as_str()), (10.0, "steam"));

        // Steam +23, GhostPlay tracked 20: launch time and rounding, not missed play.
        fake_steam(&steam, 153);
        all.push(s(2));
        steam_sync(&sh, &mut core, &all);
        assert_eq!(read_sessions(&dir.join("sessions.csv")).len(), 1);

        // Steam +20, all tracked by GhostPlay: nothing new.
        fake_steam(&steam, 173);
        all.push(s(3));
        steam_sync(&sh, &mut core, &all);
        assert_eq!(read_sessions(&dir.join("sessions.csv")).len(), 1);

        // Two sessions, but Steam writes the second one only at the next check.
        all.push(s(4));
        all.push(s(5));
        fake_steam(&steam, 193);
        steam_sync(&sh, &mut core, &all);
        fake_steam(&steam, 213);
        steam_sync(&sh, &mut core, &all);
        assert_eq!(read_sessions(&dir.join("sessions.csv")).len(), 1);

        // No Steam value (file half-written): no change, and no double count after.
        fs::write(steam.join("userdata/1/config/localconfig.vdf"), "").unwrap();
        steam_sync(&sh, &mut core, &all);
        fake_steam(&steam, 213);
        steam_sync(&sh, &mut core, &all);
        assert_eq!(read_sessions(&dir.join("sessions.csv")).len(), 1);
    }

    #[test]
    fn steam_sync_after_a_merge_counts_right() {
        let dir = std::env::temp_dir().join("ghostplay-test-steam-merge");
        let _ = fs::remove_dir_all(&dir);
        let steam = dir.join("Steam");
        fake_steam(&steam, 100);
        let mut core = core_with(&["Old", "Game"], &["Game"]);
        core.reg.get_mut("Old").unwrap().folder = Some("D:/Games/Old".into());
        core.reg.get_mut("Game").unwrap().app_id = Some("10".into());
        core.cfg.steam_games = vec!["10".into()];
        core.cfg.steam_path = steam.to_string_lossy().to_string();
        let (tx, _rx) = std::sync::mpsc::channel();
        let sh = Shared { dir: dir.clone(), core: Mutex::new(core_with(&[], &[])), wake: Mutex::new(tx) };
        steam_sync(&sh, &mut core, &[]);
        let row = |source: &str| Session { game: "Old".into(), start: "2999-01-01T10:00:00".into(), end: "2999-01-01T12:00:00".into(), minutes: 120.0, source: source.into() };
        write_sessions(&dir.join("sessions.csv"), &[row(""), row("steam")]).unwrap();

        crate::merge::apply(&sh, &mut core, "Old", "Game").unwrap();
        let saved = || read_sessions(&dir.join("sessions.csv"));
        steam_sync(&sh, &mut core, &saved());
        assert_eq!(saved().len(), 1);

        // Unseen Steam play must still show in full.
        fake_steam(&steam, 130);
        steam_sync(&sh, &mut core, &saved());
        assert_eq!(saved().iter().map(|s| s.minutes).collect::<Vec<_>>(), [120.0, 30.0]);
    }

    #[test]
    fn fetched_details_keep_steam_counts() {
        let mut slot = Entry { steam_counted: Some(80.0), ..Default::default() };
        take_details(&mut slot, Entry { cover: Some("covers/10.jpg".into()), steam_counted: Some(20.0), ..Default::default() });
        assert_eq!((slot.cover.as_deref(), slot.steam_counted), (Some("covers/10.jpg"), Some(80.0)));
    }

    #[test]
    fn folder_copy_with_same_app_id_is_not_steam() {
        let dir = std::env::temp_dir().join("ghostplay-test-steam-copy");
        let _ = fs::remove_dir_all(&dir);
        let steam = dir.join("Steam");
        fake_steam(&steam, 100);
        let mut core = core_with(&["Old copy", "Steam copy"], &["Steam copy"]);
        // The cover search gave the folder copy the same app ID.
        for (n, f) in [("Old copy", "D:/Games/Old copy"), ("Steam copy", "C:/Steam/steamapps/common/Game")] {
            let e = core.reg.get_mut(n).unwrap();
            e.app_id = Some("10".into());
            e.folder = Some(f.into());
        }
        core.cfg.steam_games = vec!["10".into()];
        core.cfg.steam_path = steam.to_string_lossy().to_string();
        let (tx, _rx) = std::sync::mpsc::channel();
        let sh = Shared { dir: dir.clone(), core: Mutex::new(core_with(&[], &[])), wake: Mutex::new(tx) };

        steam_sync(&sh, &mut core, &[]);
        fake_steam(&steam, 160);
        steam_sync(&sh, &mut core, &[]);
        assert_eq!(core.reg["Old copy"].steam_before, None);
        assert_eq!(core.reg["Steam copy"].steam_before, Some(100.0));
        let saved = read_sessions(&dir.join("sessions.csv"));
        assert_eq!(saved.iter().map(|s| s.game.as_str()).collect::<Vec<_>>(), ["Steam copy"]);

        let (data, _) = build_data(&dir, &core, &UserData::new(), &saved);
        let steam_of = |n: &str| data["games"].as_array().unwrap().iter().find(|g| g["name"] == n).unwrap()["steam"].clone();
        assert_eq!(steam_of("Old copy"), Value::Null);
        assert_eq!(steam_of("Steam copy"), "10");
    }
}
