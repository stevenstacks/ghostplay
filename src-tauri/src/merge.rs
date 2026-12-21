//! Move all data of one game into another game.

use crate::journal::{self, Journal};
use crate::store::*;
use crate::tracker::{self, Core, Shared};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::path::Path;

const DATA_FILES: [&str; 5] = ["config.json", "sessions.csv", "games.json", "userdata.json", "journal.json"];

pub struct Data {
    pub cfg: Config,
    pub reg: Registry,
    pub sessions: Vec<Session>,
    pub user: UserData,
    pub journal: Journal,
}

#[derive(Debug, Default)]
pub struct Done {
    /// Session rows that moved to the target.
    pub moved: usize,
    pub gone: Option<Entry>,
    /// Custom images nobody uses now.
    pub drop_files: Vec<String>,
}

/// Change `d` in memory. No files.
pub fn merge_games(d: &mut Data, from: &str, into: &str, installed: &HashSet<String>, live: &HashSet<String>) -> Result<Done, String> {
    if from == into {
        return Err("Pick a different game to merge into.".into());
    }
    for n in [from, into] {
        if !d.reg.contains_key(n) && !d.sessions.iter().any(|s| s.game == n) {
            return Err(format!("Unknown game: {n}"));
        }
        if live.contains(n) {
            return Err(format!("Close {n} first."));
        }
    }
    if installed.contains(from) {
        return Err("Only uninstalled games can be merged.".into());
    }
    let from_id = d.reg.get(from).and_then(|e| e.steam_id(&d.cfg));
    let into_id = d.reg.get(into).and_then(|e| e.steam_id(&d.cfg));
    // Another Steam game's time is real, not a copy.
    let copy = from_id.is_none() || from_id == into_id;
    let before = d.reg.get(from).and_then(|e| e.steam_before).filter(|_| from_id.is_some() && from_id != into_id);

    let own = |s: &&Session| s.game == into && s.source.is_empty();
    let into_rows = d.sessions.iter().filter(own).count();
    if into_id.is_some() && copy {
        d.sessions.retain(|s| s.game != from || s.source != "steam");
    }
    let (mut moved, mut minutes, mut rows) = (0, 0.0, 0);
    for s in d.sessions.iter_mut().filter(|s| s.game == from) {
        s.game = into.into();
        moved += 1;
        if s.source.is_empty() {
            minutes += s.minutes;
            rows += 1;
        }
    }
    // Steam's total lacks these sessions.
    if let Some(e) = d.reg.get_mut(into).filter(|_| into_id.is_some()) {
        if let Some(c) = e.steam_counted {
            e.steam_counted = Some(c + minutes);
            e.steam_counted_n = Some(e.steam_counted_n.unwrap_or(into_rows) + rows);
        }
    }

    let mut drop_files = vec![];
    let source_user = d.user.remove(from);
    let source_status = source_user.as_ref().and_then(|u| u.status.clone());
    if let Some(mut s) = source_user {
        let t = d.user.entry(into.into()).or_default();
        if t.status.as_deref().is_none_or(str::is_empty) {
            t.status = s.status.take();
        }
        if s.favorite == Some(true) {
            t.favorite = Some(true);
        }
        for (mine, theirs) in [(&mut t.cover, s.cover), (&mut t.hero, s.hero)] {
            match theirs {
                Some(f) if mine.is_none() => *mine = Some(f),
                Some(f) if f.starts_with("covers/custom-") && mine.as_deref() != Some(f.as_str()) => drop_files.push(f),
                _ => {}
            }
        }
    }

    let linked = d.journal.entries.iter().any(|e| e.game.as_deref() == Some(into));
    for e in d.journal.entries.iter_mut().filter(|e| e.game.as_deref() == Some(from)) {
        if linked {
            e.game = None;
            // Unlinked entries keep their own status.
            e.status = source_status.clone();
        } else {
            e.game = Some(into.into());
        }
    }

    // Steam's old total has no rows.
    let hours = d.cfg.manual_hours.remove(from).into_iter().chain(before.map(|m| m / 60.0)).reduce(|a, b| a + b);
    if let Some(h) = hours {
        *d.cfg.manual_hours.entry(into.into()).or_insert(0.0) += h;
    }
    fn hand_over<V>(map: &mut std::collections::BTreeMap<String, V>, from: &str, into: &str) {
        if let Some(v) = map.remove(from) {
            map.entry(into.into()).or_insert(v);
        }
    }
    hand_over(&mut d.cfg.launch_exe, from, into);
    hand_over(&mut d.cfg.launch_args, from, into);
    hand_over(&mut d.cfg.cover_app_ids, from, into);
    // Or the next scan adds it again.
    if let Some(id) = from_id.filter(|id| into_id.as_ref() != Some(id)) {
        d.cfg.steam_games.retain(|x| x != &id);
        d.cfg.steam_skipped.push(id);
    }

    Ok(Done { moved, gone: d.reg.remove(from), drop_files })
}

/// Copy the data files before a change.
fn backup(dir: &Path) -> std::io::Result<()> {
    let root = dir.join("backup");
    fs::create_dir_all(&root)?;
    let base = format!("merge-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"));
    let mut to = root.join(&base);
    // Two merges in one second: keep both.
    let mut n = 2;
    while to.exists() {
        to = root.join(format!("{base}-{n}"));
        n += 1;
    }
    fs::create_dir(&to)?;
    for f in DATA_FILES {
        if dir.join(f).exists() {
            fs::copy(dir.join(f), to.join(f))?;
        }
    }
    Ok(())
}

/// Merge and save. The caller holds the core lock and rebuilds.
pub fn apply(sh: &Shared, core: &mut Core, from: &str, into: &str) -> Result<(), String> {
    let _lock = journal::JOURNAL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut d = Data {
        cfg: core.cfg.clone(),
        reg: core.reg.clone(),
        sessions: read_sessions(&sh.file("sessions.csv")),
        user: sh.user_data(),
        journal: journal::load(&sh.file("journal.json")),
    };
    let had_rows = d.sessions.iter().any(|s| s.game == from);
    let had_user = d.user.contains_key(from);
    let had_journal = d.journal.entries.iter().any(|e| e.game.as_deref() == Some(from));
    let old_cfg = serde_json::to_value(&d.cfg).map_err(|e| e.to_string())?;

    let installed = core.games.iter().map(|g| g.name.clone()).collect();
    let live = core.live.keys().cloned().collect();
    let done = merge_games(&mut d, from, into, &installed, &live)?;

    backup(&sh.dir).map_err(|e| format!("Could not make a backup: {e}"))?;
    if had_rows {
        write_sessions(&sh.file("sessions.csv"), &d.sessions).map_err(|e| format!("Could not save sessions: {e}"))?;
    }
    if had_user {
        write_json(&sh.file("userdata.json"), &d.user).map_err(|e| format!("Could not save game settings: {e}"))?;
    }
    if had_journal {
        journal::save(&sh.file("journal.json"), &d.journal)?;
    }
    if serde_json::to_value(&d.cfg).map_err(|e| e.to_string())? != old_cfg {
        write_json(&sh.file("config.json"), &d.cfg).map_err(|e| format!("Could not save settings: {e}"))?;
        core.cfg = d.cfg;
    }
    // Last, so a failed merge can run again.
    write_json(&sh.file("games.json"), &d.reg).map_err(|e| format!("Could not save games: {e}"))?;
    core.reg = d.reg;
    if let Some(e) = &done.gone {
        tracker::delete_art(&sh.dir, &core.reg, e);
    }
    for f in &done.drop_files {
        let _ = fs::remove_file(sh.dir.join(f));
    }
    log(&sh.dir, &format!("Merged: {from} -> {into} ({} sessions)", done.moved));
    Ok(())
}

/// Old copies with data, for the Steam games just imported.
pub fn suggestions(core: &Core, sessions: &[Session], user: &UserData, journal_games: &HashSet<String>, new_ids: &[String]) -> Vec<Value> {
    let mut out = vec![];
    for id in new_ids {
        let Some(into) = core.games.iter().find(|g| g.steam_id.as_ref() == Some(id)) else { continue };
        for (name, e) in &core.reg {
            let has_data = sessions.iter().any(|s| &s.game == name)
                || core.cfg.manual_hours.contains_key(name)
                || journal_games.contains(name)
                || user.get(name).is_some_and(|u| u.status.is_some() || u.favorite == Some(true) || u.hidden == Some(true) || u.cover.is_some() || u.hero.is_some());
            if name != &into.name
                && e.app_id.as_ref() == Some(id)
                && !e.is_from_steam()
                && !core.games.iter().any(|g| &g.name == name)
                && !core.live.contains_key(name)
                && has_data
            {
                out.push(json!({ "from": name, "into": into.name }));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::JEntry;
    use crate::tracker::Game;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    fn row(game: &str, minutes: f64, source: &str) -> Session {
        Session { game: game.into(), start: "2026-12-01T10:00:00".into(), end: "2026-12-01T11:00:00".into(), minutes, source: source.into() }
    }

    /// "Old" is a folder copy, "New" is the Steam copy.
    fn data() -> Data {
        let mut d = Data { cfg: Config::default(), reg: Registry::new(), sessions: vec![], user: UserData::new(), journal: Journal::default() };
        d.cfg.steam_games = vec!["10".into()];
        for (n, f) in [("Old", "D:/Games/Old"), ("New", "C:/Steam/steamapps/common/New")] {
            d.reg.insert(n.into(), Entry { folder: Some(f.into()), app_id: Some("10".into()), ..Default::default() });
        }
        d.sessions = vec![row("Old", 60.0, ""), row("Old", 30.0, "steam"), row("New", 20.0, ""), row("New", 5.0, "steam")];
        d
    }

    fn run(d: &mut Data) -> Done {
        merge_games(d, "Old", "New", &HashSet::new(), &HashSet::new()).unwrap()
    }

    fn entry(id: &str, game: &str) -> JEntry {
        JEntry { id: id.into(), name: id.into(), game: Some(game.into()), ..Default::default() }
    }

    #[test]
    fn moves_sessions_and_drops_steam_copies() {
        let mut d = data();
        let e = d.reg.get_mut("New").unwrap();
        (e.steam_counted, e.steam_counted_n) = (Some(20.0), Some(1));
        let done = run(&mut d);
        assert_eq!(done.moved, 1);
        assert!(done.gone.is_some() && !d.reg.contains_key("Old"));
        assert!(d.sessions.iter().all(|s| s.game == "New"));
        assert_eq!(d.sessions.iter().map(|s| s.minutes).sum::<f64>(), 85.0);
        assert_eq!((d.reg["New"].steam_counted, d.reg["New"].steam_counted_n), (Some(80.0), Some(2)));
    }

    #[test]
    fn keeps_steam_rows_for_a_folder_target_and_uncounted_stays() {
        let mut d = data();
        d.cfg.steam_games.clear();
        assert_eq!(run(&mut d).moved, 2);
        assert_eq!(d.sessions.len(), 4);
        assert_eq!(d.reg["New"].steam_counted, None);
    }

    #[test]
    fn userdata_conflicts() {
        let mut d = data();
        d.user.insert("Old".into(), UserEntry { status: Some("Completed".into()), favorite: Some(true), hidden: Some(true), cover: Some("covers/custom-old_cover.jpg".into()), hero: Some("covers/custom-old_hero.jpg".into()), ..Default::default() });
        d.user.insert("New".into(), UserEntry { status: Some("Playing".into()), cover: Some("covers/custom-new_cover.jpg".into()), ..Default::default() });
        let done = run(&mut d);
        let u = &d.user["New"];
        assert_eq!((u.status.as_deref(), u.favorite, u.hidden), (Some("Playing"), Some(true), None));
        assert_eq!(u.cover.as_deref(), Some("covers/custom-new_cover.jpg"));
        assert_eq!(u.hero.as_deref(), Some("covers/custom-old_hero.jpg"));
        assert_eq!(done.drop_files, ["covers/custom-old_cover.jpg"]);
        assert!(!d.user.contains_key("Old"));

        let mut d = data();
        d.user.insert("Old".into(), UserEntry { status: Some("Completed".into()), ..Default::default() });
        run(&mut d);
        assert_eq!(d.user["New"].status.as_deref(), Some("Completed"));
    }

    #[test]
    fn journal_relinks_or_unlinks() {
        let mut d = data();
        d.journal.entries = vec![entry("a", "Old")];
        run(&mut d);
        assert_eq!(d.journal.entries[0].game.as_deref(), Some("New"));

        let mut d = data();
        d.journal.entries = vec![entry("a", "Old"), entry("b", "New")];
        d.user.insert("Old".into(), UserEntry { status: Some("Dropped".into()), ..Default::default() });
        run(&mut d);
        assert_eq!(d.journal.entries.len(), 2);
        assert_eq!((d.journal.entries[0].game.as_deref(), d.journal.entries[0].status.as_deref()), (None, Some("Dropped")));
        assert_eq!(d.journal.entries[1].game.as_deref(), Some("New"));
    }

    #[test]
    fn config_keys_move_or_add_up() {
        let mut d = data();
        d.cfg.manual_hours = BTreeMap::from([("Old".into(), 2.0), ("New".into(), 3.0)]);
        d.cfg.launch_exe = BTreeMap::from([("Old".into(), "old.exe".into()), ("New".into(), "new.exe".into())]);
        d.cfg.launch_args.insert("Old".into(), "-x".into());
        d.cfg.cover_app_ids.insert("Old".into(), json!(7));
        run(&mut d);
        assert_eq!(d.cfg.manual_hours, BTreeMap::from([("New".to_string(), 5.0)]));
        assert_eq!(d.cfg.launch_exe, BTreeMap::from([("New".to_string(), "new.exe".to_string())]));
        assert_eq!(d.cfg.launch_args, BTreeMap::from([("New".to_string(), "-x".to_string())]));
        assert_eq!(d.cfg.cover_app_ids, BTreeMap::from([("New".to_string(), json!(7))]));
        assert_eq!(d.cfg.steam_games, ["10"]);
    }

    #[test]
    fn another_steam_game_keeps_its_time() {
        let mut d = data();
        d.cfg.steam_games = vec!["10".into(), "20".into()];
        let e = d.reg.get_mut("Old").unwrap();
        (e.folder, e.app_id, e.steam_before) = (None, Some("20".into()), Some(90.0));
        run(&mut d);
        assert_eq!(d.sessions.len(), 4);
        assert_eq!(d.cfg.manual_hours["New"], 1.5);
        assert_eq!((d.cfg.steam_games.clone(), d.cfg.steam_skipped.clone()), (vec!["10".to_string()], vec!["20".to_string()]));
    }

    #[test]
    fn refuses_bad_requests() {
        let set = |n: &str| HashSet::from([n.to_string()]);
        let none = HashSet::new();
        let no = |from: &str, into: &str, inst: &HashSet<String>, live: &HashSet<String>| {
            let mut d = data();
            assert!(merge_games(&mut d, from, into, inst, live).is_err());
            assert_eq!((d.reg.len(), d.sessions.len()), (2, 4));
        };
        no("Old", "Old", &none, &none);
        no("Nope", "New", &none, &none);
        no("Old", "Nope", &none, &none);
        no("Old", "New", &set("Old"), &none);
        no("Old", "New", &none, &set("Old"));
        no("Old", "New", &none, &set("New"));
    }

    fn shared(dir: &Path, d: &Data) -> (Shared, Core) {
        let core = |cfg: Config, reg: Registry| Core { cfg, games: vec![], reg, live: BTreeMap::new(), data: Value::Null, known: HashSet::new(), fetching: HashSet::new() };
        let (tx, _rx) = std::sync::mpsc::channel();
        let sh = Shared { dir: dir.into(), core: Mutex::new(core(Config::default(), Registry::new())), wake: Mutex::new(tx) };
        (sh, core(d.cfg.clone(), d.reg.clone()))
    }

    #[test]
    fn apply_backs_up_and_saves() {
        let dir = std::env::temp_dir().join(format!("gp-merge-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("covers")).unwrap();
        let d = data();
        write_sessions(&dir.join("sessions.csv"), &d.sessions).unwrap();
        write_json(&dir.join("games.json"), &d.reg).unwrap();
        let (sh, mut core) = shared(&dir, &d);

        apply(&sh, &mut core, "Old", "New").unwrap();
        assert!(read_sessions(&dir.join("sessions.csv")).iter().all(|s| s.game == "New"));
        assert!(!read_json::<Registry>(&dir.join("games.json")).unwrap().contains_key("Old"));
        assert!(!dir.join("journal.json").exists());
        let copy = fs::read_dir(dir.join("backup")).unwrap().next().unwrap().unwrap().path();
        assert_eq!(read_sessions(&copy.join("sessions.csv")).iter().filter(|s| s.game == "Old").count(), 2);
        assert!(read_json::<Registry>(&copy.join("games.json")).unwrap().contains_key("Old"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn suggests_only_old_copies_with_data() {
        let mut d = data();
        d.reg.insert("Empty".into(), Entry { folder: Some("D:/Games/Empty".into()), app_id: Some("10".into()), ..Default::default() });
        let (_, mut core) = shared(Path::new("."), &d);
        core.games = vec![Game { name: "New".into(), folder: "C:/Steam/steamapps/common/New".into(), steam_id: Some("10".into()) }];
        let ask = |core: &Core, ids: &[String]| suggestions(core, &d.sessions, &d.user, &HashSet::new(), ids);
        assert_eq!(ask(&core, &["10".into()]), [json!({ "from": "Old", "into": "New" })]);
        assert!(ask(&core, &[]).is_empty());
        core.games.push(Game { name: "Old".into(), folder: "D:/Games/Old".into(), steam_id: None });
        assert!(ask(&core, &["10".into()]).is_empty());
    }
}
