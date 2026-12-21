mod journal;
mod merge;
mod steam;
mod steamlib;
mod store;
mod tracker;
mod wiki;

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use store::{log, read_json, write_json, Config, STATUSES};
use tauri::http::{header, Response, StatusCode};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use tracker::{Core, Shared};

type R = Result<Value, String>;

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn quit(app: &AppHandle) {
    if let Some(sh) = app.try_state::<Arc<Shared>>() {
        tracker::end_all_sessions(&sh);
        log(&sh.dir, "GhostPlay closed");
    }
    app.exit(0);
}

// ------------------------------------------------------------------ settings

/// A folder path from the window: no quotes, no "\" or "/" at the end, full path.
fn clean_path(p: &str) -> String {
    tracker::trim_sep(p.trim().trim_matches('"').trim())
}

/// Full path without the "\\?\" prefix that Windows adds.
fn full_path(p: &Path) -> String {
    let s = fs::canonicalize(p).map(|c| c.to_string_lossy().to_string()).unwrap_or_else(|_| p.to_string_lossy().to_string());
    tracker::trim_sep(s.strip_prefix(r"\\?\").unwrap_or(&s))
}

fn settings_json(app: &AppHandle, sh: &Shared) -> Value {
    let cfg = sh.core.lock().unwrap().cfg.clone();
    let folders: Vec<Value> = cfg
        .watch_folders
        .iter()
        .map(|f| {
            let p = Path::new(f);
            let count = fs::read_dir(p).map(|rd| rd.flatten().filter(|e| e.path().is_dir() && !e.file_name().to_string_lossy().starts_with('.')).count()).unwrap_or(0);
            json!({ "path": f, "exists": p.is_dir(), "games": count })
        })
        .collect();
    let auto = app.autolaunch().is_enabled().unwrap_or(false);
    json!({ "folders": folders, "startAtLogin": auto, "checkUpdates": cfg.check_updates, "version": app.package_info().version.to_string(), "steam": steam_json(&cfg) })
}

/// Installed Steam games and which ones the user imported or skipped.
fn steam_json(cfg: &Config) -> Value {
    let Some(root) = tracker::steam_root(cfg) else { return json!({ "found": false }) };
    let games: Vec<Value> = steamlib::installed(&root)
        .into_iter()
        .map(|g| {
            json!({ "appId": g.app_id, "name": g.name, "gb": (g.bytes as f64 / 1e9 * 10.0).round() / 10.0,
                    "imported": cfg.steam_games.contains(&g.app_id), "skipped": cfg.steam_skipped.contains(&g.app_id) })
        })
        .collect();
    let new = games.iter().filter(|g| g["imported"] == false && g["skipped"] == false).count();
    json!({ "found": true, "path": root.to_string_lossy(), "games": games, "new": new })
}

fn save_config(sh: &Shared, cfg: Config) -> Result<(), String> {
    write_json(&sh.file("config.json"), &cfg).map_err(|e| format!("Could not save settings: {e}"))?;
    sh.core.lock().unwrap().cfg = cfg;
    Ok(())
}

fn change_folders(app: &AppHandle, sh: &Shared, body: &Value) -> R {
    let mut cfg = sh.core.lock().unwrap().cfg.clone();
    let p = clean_path(body["path"].as_str().unwrap_or(""));
    let same = |a: &str, b: &str| tracker::trim_sep(a).to_lowercase() == tracker::trim_sep(b).to_lowercase();
    let hit = cfg.watch_folders.iter().position(|w| same(w, &p));
    match body["action"].as_str().unwrap_or("") {
        "add" => {
            if p.is_empty() {
                return Err("Enter a folder path.".into());
            }
            let pb = PathBuf::from(&p);
            if !pb.is_absolute() {
                let example = if cfg!(windows) { r"D:\Games" } else { "/Users/you/Games" };
                return Err(format!("Use a full path, for example {example}."));
            }
            if !pb.is_dir() {
                return Err(format!("Folder not found: {p}"));
            }
            let full = full_path(&pb);
            if Path::new(&full).parent().is_none() {
                return Err("Pick a folder inside the drive, not the whole drive.".into());
            }
            if cfg.watch_folders.iter().any(|w| same(w, &full)) {
                return Err("This folder is already in the list.".into());
            }
            let sep = std::path::MAIN_SEPARATOR;
            let low = full.to_lowercase();
            for w in &cfg.watch_folders {
                let wl = tracker::trim_sep(w).to_lowercase();
                if low.starts_with(&format!("{wl}{sep}")) {
                    return Err(format!("This folder is inside {w}, which is already in the list."));
                }
                if wl.starts_with(&format!("{low}{sep}")) {
                    return Err(format!("{w} is inside this folder. Remove it first, or pick another folder."));
                }
            }
            cfg.watch_folders.push(full.clone());
            save_config(sh, cfg)?;
            log(&sh.dir, &format!("Game folder added: {full}"));
        }
        "remove" => {
            let i = hit.ok_or("Folder not in the list.")?;
            let removed = cfg.watch_folders.remove(i);
            save_config(sh, cfg)?;
            log(&sh.dir, &format!("Game folder removed: {removed}"));
        }
        "open" => {
            let i = hit.ok_or("Folder not in the list.")?;
            let f = cfg.watch_folders[i].clone();
            if !Path::new(&f).is_dir() {
                return Err("Folder not found.".into());
            }
            app.opener().open_path(f, None::<&str>).map_err(|e| e.to_string())?;
            return Ok(settings_json(app, sh));
        }
        _ => return Err("Bad action".into()),
    }
    sh.wake(); // scan the folders now, so new games show up at once
    Ok(settings_json(app, sh))
}

// ------------------------------------------------------------------ commands

/// Minutes per game, as the library shows them (Steam time and manual hours included).
fn library_minutes(sh: &Shared) -> std::collections::HashMap<String, f64> {
    let core = sh.core.lock().unwrap();
    core.data["games"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| Some((g["name"].as_str()?.to_string(), g["minutes"].as_f64()?)))
        .collect()
}

/// One entry point for the window, with the same paths as the first (HTTP) version.
#[tauri::command]
async fn api(app: AppHandle, sh: State<'_, Arc<Shared>>, path: String, body: Option<Value>) -> R {
    let body = body.unwrap_or(Value::Null);
    match path.as_str() {
        "/api/data" => return Ok(sh.core.lock().unwrap().data.clone()),
        "/api/settings" => return Ok(settings_json(&app, &sh)),
        "/api/folders" => return change_folders(&app, &sh, &body),
        "/api/whats-new" => {
            // A fixed address only: the What's new page on the GhostPlay website.
            app.opener().open_url("https://ghostplay.eaiku.com/updates.html", None::<&str>).map_err(|e| e.to_string())?;
            return Ok(json!({ "ok": true }));
        }
        "/api/journal" | "journal" => {
            let j = journal::load(&sh.file("journal.json"));
            let sessions = store::read_sessions(&sh.file("sessions.csv"));
            return Ok(journal::journal_json(&j, &sh.user_data(), &sessions, &library_minutes(&sh)));
        }
        "/api/journal/save" | "journal/save" => {
            let game = body["game"].as_str().filter(|g| !g.is_empty());
            if let Some(g) = game {
                if !sh.core.lock().unwrap().known.contains(g) {
                    return Err("Game not in the library".into());
                }
            }
            let path = sh.file("journal.json");
            let now = store::fmt_time(chrono::Local::now().naive_local());
            let (id, j, user) = {
                let _lock = journal::JOURNAL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                let mut j = journal::load(&path);
                let mut user = sh.user_data();
                let id = journal::save_entry(&mut j, &mut user, &body, &now)?;
                journal::save(&path, &j)?;
                if j.entries.iter().any(|e| e.id == id && journal::wants_cover(e)) {
                    spawn_cover(&app, sh.inner().clone(), id.clone());
                }
                sh.save_user_data(&user);
                (id, j, user)
            };
            sh.rebuild(&mut sh.core.lock().unwrap());
            let sessions = store::read_sessions(&sh.file("sessions.csv"));
            let e = j.entries.iter().find(|e| e.id == id).ok_or("Entry not found")?;
            return Ok(journal::entry_json(e, &user, &sessions, &library_minutes(&sh)));
        }
        "/api/journal/steam-find" | "journal/steam-find" => {
            // Only games with Steam play time: that proves the user played them there.
            let name = body["name"].as_str().unwrap_or("").trim().to_string();
            let cfg = sh.core.lock().unwrap().cfg.clone();
            let Some(root) = tracker::steam_root(&cfg).filter(|_| !name.is_empty()) else { return Ok(json!(null)) };
            let times = steamlib::playtimes(&root);
            let found = tauri::async_runtime::spawn_blocking(move || steam::find_app_id(&name, None, &cfg)).await.map_err(|e| e.to_string())?;
            let Some((id, minutes)) = found.and_then(|id| times.get(&id).map(|t| (id, t.0))).filter(|(_, m)| *m > 0.0) else { return Ok(json!(null)) };
            let game = sh.core.lock().unwrap().reg.iter().find(|(_, e)| e.app_id.as_deref() == Some(&id)).map(|(n, _)| n.clone());
            return Ok(json!({ "appId": id, "minutes": minutes, "game": game }));
        }
        "/api/steam-add" | "steam-add" => {
            let now = store::fmt_time(chrono::Local::now().naive_local());
            let (id, name) = (body["appId"].as_str().unwrap_or(""), body["name"].as_str().unwrap_or(""));
            let (game, cfg) = {
                let mut core = sh.core.lock().unwrap();
                let mut cfg = core.cfg.clone();
                let game = journal::add_steam_game(&mut core.reg, &mut cfg, id, name, &now)?;
                write_json(&sh.file("games.json"), &core.reg).map_err(|e| e.to_string())?;
                core.known.insert(game.clone());
                (game, cfg)
            };
            save_config(&sh, cfg)?;
            log(&sh.dir, &format!("Steam game added from journal: {game}"));
            sh.wake();
            return Ok(json!({ "game": game }));
        }
        "/api/journal/delete" | "journal/delete" => {
            let path = sh.file("journal.json");
            let _lock = journal::JOURNAL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let mut j = journal::load(&path);
            let id = body["id"].as_str().unwrap_or("");
            journal::delete_entry(&mut j, id)?;
            journal::save(&path, &j)?;
            journal::remove_own_files(&sh.dir.join("covers"), id);
            return Ok(json!({ "ok": true }));
        }
        "/api/journal/art" | "journal/art" => {
            let id = body["id"].as_str().unwrap_or("").to_string();
            let reset = body["reset"].as_bool().unwrap_or(false);
            let path = sh.file("journal.json");
            let file = if reset {
                None
            } else {
                let app2 = app.clone();
                let picked = tauri::async_runtime::spawn_blocking(move || {
                    app2.dialog().file().set_title("Choose a poster image").add_filter("Images", &["jpg", "jpeg", "png"]).blocking_pick_file()
                })
                .await
                .map_err(|e| e.to_string())?;
                let Some(src) = picked.and_then(|p| p.into_path().ok()) else { return Ok(json!({ "ok": false })) };
                Some(save_journal_image(&sh.dir, &id, &src)?)
            };
            let (e, user) = {
                let _lock = journal::JOURNAL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                let mut j = journal::load(&path);
                let e = j.entries.iter_mut().find(|e| e.id == id).ok_or("Entry not found")?;
                if e.game.is_some() {
                    return Err("A linked game uses its library poster".into());
                }
                // The old picked file goes; a Steam or Wikipedia file may belong to the library.
                journal::remove_own_files(&sh.dir.join("covers"), &id);
                e.cover = file.clone();
                e.cover_tried = file.is_some();
                let e = e.clone();
                journal::save(&path, &j)?;
                (e, sh.user_data())
            };
            if file.is_none() {
                spawn_cover(&app, sh.inner().clone(), id.clone());
            }
            let sessions = store::read_sessions(&sh.file("sessions.csv"));
            return Ok(journal::entry_json(&e, &user, &sessions, &library_minutes(&sh)));
        }
        "/api/tags/save" | "tags/save" => {
            let path = sh.file("journal.json");
            let j = {
                let _lock = journal::JOURNAL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                let mut j = journal::load(&path);
                journal::tag_op(&mut j, &body)?;
                journal::save(&path, &j)?;
                j
            };
            let sessions = store::read_sessions(&sh.file("sessions.csv"));
            return Ok(journal::journal_json(&j, &sh.user_data(), &sessions, &library_minutes(&sh)));
        }
        "/api/scan" => {
            sh.wake();
            return Ok(json!({ "ok": true }));
        }
        "/api/update-check" => return check_update(&app).await,
        "/api/update-install" => return install_update(&app).await,
        "/api/steam-import" => {
            // ids: the games the user ticked. The other listed games count as skipped.
            let ids: Vec<String> = body["ids"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
            let shown: Vec<String> = body["shown"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
            let mut cfg = sh.core.lock().unwrap().cfg.clone();
            let new_ids: Vec<String> = ids.iter().filter(|id| !cfg.steam_games.contains(id)).cloned().collect();
            for id in &shown {
                let pick = ids.contains(id);
                cfg.steam_skipped.retain(|x| x != id);
                if pick && !cfg.steam_games.contains(id) {
                    cfg.steam_games.push(id.clone());
                } else if !pick && !cfg.steam_games.contains(id) {
                    cfg.steam_skipped.push(id.clone());
                }
            }
            save_config(&sh, cfg)?;
            log(&sh.dir, &format!("Steam import: {} games", ids.len()));
            // Add the games now: a merge can follow at once.
            let suggestions = {
                let mut core = sh.core.lock().unwrap();
                core.games = tracker::game_list(&core.cfg);
                let games = core.games.clone();
                if tracker::add_new_games(&sh.dir, &mut core.reg, &games) {
                    write_json(&sh.file("games.json"), &core.reg).map_err(|e| e.to_string())?;
                }
                sh.rebuild(&mut core);
                let sessions = store::read_sessions(&sh.file("sessions.csv"));
                let journal_games = journal::linked_games(&sh.file("journal.json"));
                merge::suggestions(&core, &sessions, &sh.user_data(), &journal_games, &new_ids)
            };
            sh.wake();
            let mut answer = settings_json(&app, &sh);
            answer["mergeSuggestions"] = json!(suggestions);
            return Ok(answer);
        }
        "/api/update-setting" => {
            let mut cfg = sh.core.lock().unwrap().cfg.clone();
            cfg.check_updates = body["enabled"].as_bool().unwrap_or(true);
            save_config(&sh, cfg)?;
            return Ok(settings_json(&app, &sh));
        }
        "/api/autostart" => {
            let on = body["enabled"].as_bool().unwrap_or(false);
            let al = app.autolaunch();
            if on { al.enable() } else { al.disable() }.map_err(|e| format!("Could not change start at sign-in: {e}"))?;
            let mut cfg = sh.core.lock().unwrap().cfg.clone();
            cfg.start_at_login = on;
            save_config(&sh, cfg)?;
            return Ok(settings_json(&app, &sh));
        }
        _ => {}
    }

    // Game actions: only for games GhostPlay knows.
    let name = body["name"].as_str().unwrap_or("").to_string();
    let (entry, folder, launch_exe, launch_args, steam_id) = {
        let core = sh.core.lock().unwrap();
        if !core.known.contains(&name) {
            return Err("Unknown game".into());
        }
        let e = core.reg.get(&name).cloned().unwrap_or_default();
        let folder = core.games.iter().find(|g| g.name == name).map(|g| g.folder.clone()).or(e.folder.clone());
        let steam_id = e.steam_id(&core.cfg);
        (e, folder, core.cfg.launch_exe.get(&name).cloned(), core.cfg.launch_args.get(&name).cloned(), steam_id)
    };
    match path.as_str() {
        "/api/launch" if steam_id.is_some() => {
            let id = steam_id.unwrap();
            log(&sh.dir, &format!("Launch: {name} -> Steam app {id}"));
            app.opener().open_url(format!("steam://rungameid/{id}"), None::<&str>).map_err(|e| format!("Could not open Steam: {e}"))?;
            // Steam can run setup scripts first, so check a few times.
            let sh2 = sh.inner().clone();
            std::thread::spawn(move || {
                for wait in [15, 25, 50] {
                    std::thread::sleep(std::time::Duration::from_secs(wait));
                    sh2.wake();
                }
            });
            Ok(json!({ "ok": true }))
        }
        "/api/uninstall" if steam_id.is_some() => {
            // Steam asks and uninstalls; the next scan sees the game is gone.
            app.opener().open_url(format!("steam://uninstall/{}", steam_id.unwrap()), None::<&str>).map_err(|e| format!("Could not open Steam: {e}"))?;
            Ok(sh.core.lock().unwrap().data.clone())
        }
        "/api/launch" => {
            let exe = launch_exe.or(entry.exe).filter(|x| Path::new(x).exists()).ok_or("No exe found for this game.")?;
            // launchArgs from config.json, else the arguments for a known emulator (Cemu).
            let args = launch_args.or_else(|| folder.as_deref().and_then(|f| tracker::emulator_args(&exe, f)));
            log(&sh.dir, &format!("Launch: {name} -> {exe} {}", args.as_deref().unwrap_or("")));
            let exe2 = exe.clone();
            tauri::async_runtime::spawn_blocking(move || launch(&exe2, args.as_deref()))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| format!("Could not start the game: {e}"))?;
            // Check soon, so the window shows "Playing".
            let sh2 = sh.inner().clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(8));
                sh2.wake();
            });
            Ok(json!({ "ok": true }))
        }
        "/api/folder" => {
            let f = folder.filter(|f| Path::new(f).is_dir()).ok_or("Folder not found.")?;
            app.opener().open_path(f, None::<&str>).map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true }))
        }
        "/api/art" => {
            // The user's own poster ("cover") or banner ("hero"): pick an image, or reset to the fetched one.
            let kind = match body["kind"].as_str() {
                Some(k @ ("cover" | "hero")) => k,
                _ => return Err("Bad image kind".into()),
            };
            let new_file = if body["reset"].as_bool().unwrap_or(false) {
                None
            } else {
                let title = if kind == "cover" { "Choose a poster image" } else { "Choose a banner image" };
                let app2 = app.clone();
                let picked = tauri::async_runtime::spawn_blocking(move || {
                    app2.dialog().file().set_title(title).add_filter("Images", &["jpg", "jpeg", "png"]).blocking_pick_file()
                })
                .await
                .map_err(|e| e.to_string())?;
                let Some(src) = picked.and_then(|p| p.into_path().ok()) else { return Ok(sh.core.lock().unwrap().data.clone()) };
                Some(save_custom_image(&sh.dir, &name, kind, &src)?)
            };
            let mut u = sh.user_data();
            let e = u.entry(name.clone()).or_default();
            let slot = if kind == "cover" { &mut e.cover } else { &mut e.hero };
            if let Some(old) = slot.take() {
                if old.starts_with("covers/custom-") {
                    let _ = fs::remove_file(sh.dir.join(&old));
                }
            }
            let action = if new_file.is_some() { "set" } else { "reset" };
            *slot = new_file;
            sh.save_user_data(&u);
            log(&sh.dir, &format!("Custom {}: {name} {action}", if kind == "cover" { "poster" } else { "banner" }));
            let mut core = sh.core.lock().unwrap();
            sh.rebuild(&mut core);
            Ok(core.data.clone())
        }
        "/api/size" => {
            let f = folder.filter(|f| Path::new(f).is_dir()).ok_or("Folder not found.")?;
            let bytes = tauri::async_runtime::spawn_blocking(move || tracker::dir_size(Path::new(&f))).await.map_err(|e| e.to_string())?;
            Ok(json!({ "bytes": bytes }))
        }
        "/api/uninstall" => {
            let f = folder.filter(|f| Path::new(f).is_dir()).ok_or("Folder not found.")?;
            {
                let core = sh.core.lock().unwrap();
                if core.live.contains_key(&name) {
                    return Err("Close the game first.".into());
                }
                // Safety: only a game folder GhostPlay found, never a watch folder or a drive.
                let same = |a: &str, b: &str| tracker::trim_sep(a).to_lowercase() == tracker::trim_sep(b).to_lowercase();
                let parent = Path::new(&f).parent().map(|p| p.to_string_lossy().to_string());
                let in_watch = parent.as_deref().is_some_and(|p| core.cfg.watch_folders.iter().any(|w| same(w, p)));
                let is_extra = core.cfg.extra_games.iter().any(|g| same(&g.folder, &f));
                if parent.is_none() || !(in_watch || is_extra) || core.cfg.watch_folders.iter().any(|w| same(w, &f)) {
                    return Err("GhostPlay can only uninstall a game folder inside your game folders.".into());
                }
            }
            // The game's own uninstaller also removes its shortcuts and its Windows Apps entry.
            #[cfg(windows)]
            if let Some(u) = tracker::find_uninstaller(&f) {
                let code = tauri::async_runtime::spawn_blocking(move || run_uninstaller(&u))
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| format!("Could not start the game's uninstaller: {e}"))?;
                if code != 0 {
                    return Err(format!("The game's uninstaller stopped (code {code}). GhostPlay removed nothing else."));
                }
                log(&sh.dir, &format!("Uninstalled with the game's uninstaller: {name} -> {f}"));
            }
            let f2 = f.clone();
            if Path::new(&f).exists() {
                tauri::async_runtime::spawn_blocking(move || trash::delete(&f2))
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| format!("Could not move the folder to the Recycle Bin: {e}"))?;
                log(&sh.dir, &format!("Uninstalled (moved to Recycle Bin): {name} -> {f}"));
            }
            let mut core = sh.core.lock().unwrap();
            core.games = tracker::game_list(&core.cfg);
            sh.rebuild(&mut core);
            Ok(core.data.clone())
        }
        "/api/remove" => {
            // Folder games: only when uninstalled, or the next scan finds them again.
            let mut core = sh.core.lock().unwrap();
            if core.live.contains_key(&name) || (steam_id.is_none() && core.games.iter().any(|g| g.name == name)) {
                return Err("Only uninstalled games can be removed. Use Hide for installed games.".into());
            }
            if let Some(id) = &steam_id {
                let mut cfg = core.cfg.clone();
                cfg.steam_games.retain(|x| x != id);
                cfg.steam_skipped.push(id.clone());
                write_json(&sh.file("config.json"), &cfg).map_err(|e| e.to_string())?;
                core.games.retain(|g| g.name != name);
                core.cfg = cfg;
            }
            let path = sh.file("sessions.csv");
            let all = store::read_sessions(&path);
            let keep: Vec<_> = all.iter().filter(|s| s.game != name).cloned().collect();
            if keep.len() != all.len() {
                store::write_sessions(&path, &keep).map_err(|e| format!("Could not save sessions: {e}"))?;
            }
            if let Some(e) = core.reg.remove(&name) {
                tracker::delete_art(&sh.dir, &core.reg, &e);
                write_json(&sh.file("games.json"), &core.reg).map_err(|e| e.to_string())?;
            }
            let mut u = sh.user_data();
            if let Some(e) = u.remove(&name) {
                for f in [e.cover, e.hero].into_iter().flatten().filter(|f| f.starts_with("covers/custom-")) {
                    let _ = fs::remove_file(sh.dir.join(f));
                }
                sh.save_user_data(&u);
            }
            let mut cfg = core.cfg.clone();
            let had = cfg.manual_hours.remove(&name).is_some()
                | cfg.launch_exe.remove(&name).is_some()
                | cfg.launch_args.remove(&name).is_some()
                | cfg.cover_app_ids.remove(&name).is_some();
            if had {
                write_json(&sh.file("config.json"), &cfg).map_err(|e| e.to_string())?;
                core.cfg = cfg;
            }
            log(&sh.dir, &format!("Removed from library: {name} ({} sessions deleted)", all.len() - keep.len()));
            sh.rebuild(&mut core);
            Ok(core.data.clone())
        }
        "/api/merge" => {
            let into = body["into"].as_str().unwrap_or("");
            let mut core = sh.core.lock().unwrap();
            merge::apply(&sh, &mut core, &name, into)?;
            sh.rebuild(&mut core);
            Ok(core.data.clone())
        }
        "/api/set" => {
            let mut u = sh.user_data();
            let e = u.entry(name).or_default();
            if let Some(s) = body.get("status") {
                let s = s.as_str().unwrap_or("");
                if !s.is_empty() && !STATUSES.contains(&s) {
                    return Err("Bad status".into());
                }
                e.status = (!s.is_empty()).then(|| s.to_string());
            }
            if let Some(f) = body.get("favorite") {
                e.favorite = Some(f.as_bool().unwrap_or(false));
            }
            if let Some(h) = body.get("hidden") {
                e.hidden = Some(h.as_bool().unwrap_or(false));
            }
            sh.save_user_data(&u);
            let mut core = sh.core.lock().unwrap();
            sh.rebuild(&mut core);
            Ok(core.data.clone())
        }
        _ => Err("Not found".into()),
    }
}

/// Start a game. Windows: through the shell (like a double-click in Explorer), so a game set to
/// "Run as administrator" shows the admin prompt instead of failing. The game folder is the working folder.
#[cfg(windows)]
fn launch(exe: &str, args: Option<&str>) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let p = Path::new(exe);
    let file = wide(p.as_os_str());
    let dir = p.parent().map(|d| wide(d.as_os_str()));
    let verb = wide(std::ffi::OsStr::new("open"));
    let params = args.map(|a| wide(std::ffi::OsStr::new(a)));
    // SAFETY: all strings are NUL-terminated UTF-16 buffers that live until the call returns.
    let r = unsafe {
        ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), params.as_ref().map_or(std::ptr::null(), |a| a.as_ptr()), dir.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()), SW_SHOWNORMAL)
    };
    // A value above 32 means success. 5 = access denied (the user said No to the admin prompt).
    match r as isize {
        n if n > 32 => Ok(()),
        5 => Err(std::io::Error::other("the admin prompt was cancelled")),
        n => Err(std::io::Error::other(format!("Windows error {n}"))),
    }
}

/// Run an Inno Setup uninstaller silently and wait. Windows shows the admin prompt if it needs one.
#[cfg(windows)]
fn run_uninstaller(exe: &Path) -> std::io::Result<u32> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let file = wide(exe.as_os_str());
    let params = wide(std::ffi::OsStr::new("/VERYSILENT /SUPPRESSMSGBOXES /NORESTART"));
    // SAFETY: zeroed is a valid empty SHELLEXECUTEINFOW; the buffers live until the call returns.
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    info.lpFile = file.as_ptr();
    info.lpParameters = params.as_ptr();
    if unsafe { ShellExecuteExW(&mut info) } == 0 || info.hProcess.is_null() {
        let e = std::io::Error::last_os_error();
        return Err(if e.raw_os_error() == Some(1223) { std::io::Error::other("the admin prompt was cancelled") } else { e });
    }
    let mut code = 0u32;
    // SAFETY: hProcess is a valid handle that we own and close here.
    unsafe {
        WaitForSingleObject(info.hProcess, 10 * 60 * 1000);
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
    }
    // Inno finishes from a copy in Temp; wait until it deleted the uninstaller.
    for _ in 0..240 {
        if !exe.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    Ok(code)
}

/// Split an argument string: spaces separate, "double quotes" keep spaces.
#[cfg(not(windows))]
fn split_args(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted) = (vec![], String::new(), false);
    for c in s.chars() {
        match c {
            '"' => quoted = !quoted,
            ' ' if !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(not(windows))]
fn launch(exe: &str, args: Option<&str>) -> std::io::Result<()> {
    let p = Path::new(exe);
    let args = args.map(split_args).unwrap_or_default();
    if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        c.arg(p);
        if !args.is_empty() {
            c.arg("--args").args(&args);
        }
        c.spawn()?;
    } else {
        let mut c = std::process::Command::new(p);
        c.args(&args);
        if let Some(dir) = p.parent() {
            c.current_dir(dir);
        }
        c.spawn()?;
    }
    Ok(())
}

// ------------------------------------------------------------------ updates

/// The update found by the last check, kept for "Download & Install Now".
#[derive(Default)]
struct PendingUpdate(Mutex<Option<tauri_plugin_updater::Update>>);

/// Ask GitHub for latest.json of the newest published release (drafts do not count).
async fn check_update(app: &AppHandle) -> R {
    use tauri_plugin_updater::UpdaterExt;
    let current = app.package_info().version.to_string();
    let update = app.updater().map_err(|e| e.to_string())?.check().await.map_err(|e| format!("Could not check for updates: {e}"))?;
    let out = match &update {
        Some(u) => {
            // All versions the user missed, from the website's list (the What's new page).
            let (cur, new) = (current.clone(), u.version.clone());
            let changes = tauri::async_runtime::spawn_blocking(move || changes_between(&cur, &new)).await.unwrap_or_default();
            json!({ "available": true, "current": current, "version": u.version, "notes": u.body.clone().unwrap_or_default(), "changes": changes })
        }
        None => json!({ "available": false, "current": current }),
    };
    *app.state::<PendingUpdate>().0.lock().unwrap() = update;
    Ok(out)
}

const CHANGELOG_URL: &str = "https://ghostplay.eaiku.com/updates.json";

/// "0.3.1" -> (0, 3, 1); "0.1" -> (0, 1, 0).
fn version_key(v: &str) -> (u64, u64, u64) {
    let mut p = v.trim_start_matches('v').split('.').map(|x| x.trim().parse().unwrap_or(0));
    (p.next().unwrap_or(0), p.next().unwrap_or(0), p.next().unwrap_or(0))
}

/// The changelog entries newer than `current` and up to `latest`, newest first. Empty when the list cannot be read.
fn changes_between(current: &str, latest: &str) -> Vec<Value> {
    #[allow(unused_mut)]
    let mut url = CHANGELOG_URL.to_string();
    // Test switch for debug builds only.
    #[cfg(debug_assertions)]
    if let Ok(u) = std::env::var("GHOSTPLAY_CHANGELOG_URL") {
        url = u;
    }
    let Some(list) = steam::get_json(&url) else { return vec![] };
    let (cur, new) = (version_key(current), version_key(latest));
    let mut out: Vec<Value> = list
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["version"].as_str().map(|v| (cur < version_key(v)) && (version_key(v) <= new)).unwrap_or(false))
        .map(|e| json!({ "version": e["version"], "title": e["title"], "date": e["date"], "items": e["items"] }))
        .collect();
    out.sort_by_key(|e| std::cmp::Reverse(version_key(e["version"].as_str().unwrap_or(""))));
    out
}

/// Download the update, check its signature, install it and start the new version.
/// The window gets "update-progress" events with { done, total } in bytes.
async fn install_update(app: &AppHandle) -> R {
    let update = app.state::<PendingUpdate>().0.lock().unwrap().clone().ok_or("No update to install. Check again.")?;
    log(&app.state::<Arc<Shared>>().dir, &format!("Update: installing {}", update.version));
    let (app2, mut done) = (app.clone(), 0u64);
    update
        .download_and_install(
            move |chunk, total| {
                done += chunk as u64;
                let _ = app2.emit("update-progress", json!({ "done": done, "total": total }));
            },
            || {},
        )
        .await
        .map_err(|e| format!("The update failed: {e}"))?;
    // Windows: the installer closes GhostPlay and starts it again. macOS: start the new version here.
    app.restart();
}

/// Copy a picked JPEG or PNG into covers/ as custom-<game>_<kind>-<time>.<ext>.
/// The time in the name makes the window load the new image at once.
fn save_custom_image(dir: &Path, name: &str, kind: &str, src: &Path) -> Result<String, String> {
    let bytes = fs::read(src).map_err(|e| format!("Could not read the image: {e}"))?;
    if bytes.len() > 30 * 1024 * 1024 {
        return Err("The image is too large (max 30 MB).".into());
    }
    let ext = if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "jpg"
    } else if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "png"
    } else {
        return Err("Use a JPG or PNG image.".into());
    };
    let mut slug: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    while slug.contains("--") {
        slug = slug.replace("--", "-");
    }
    let slug: String = slug.trim_matches('-').chars().take(40).collect();
    let file = format!("custom-{slug}_{kind}-{}.{ext}", chrono::Local::now().format("%Y%m%d%H%M%S"));
    fs::write(dir.join("covers").join(&file), bytes).map_err(|e| format!("Could not save the image: {e}"))?;
    Ok(format!("covers/{file}"))
}

/// Copy a picked JPG or PNG to covers/journal-<id>-custom-<time>.<ext>. The time beats the cache.
fn save_journal_image(dir: &Path, id: &str, src: &Path) -> Result<String, String> {
    let bytes = fs::read(src).map_err(|e| format!("Could not read the image: {e}"))?;
    if bytes.len() > 30 * 1024 * 1024 {
        return Err("The image is too large (max 30 MB).".into());
    }
    let ext = if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "jpg"
    } else if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "png"
    } else {
        return Err("Use a JPG or PNG image.".into());
    };
    if !id.starts_with("j_") || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err("Bad entry id".into());
    }
    let file = format!("journal-{id}-custom-{}.{ext}", chrono::Local::now().format("%Y%m%d%H%M%S"));
    fs::create_dir_all(dir.join("covers")).map_err(|e| e.to_string())?;
    fs::write(dir.join("covers").join(&file), bytes).map_err(|e| format!("Could not save the image: {e}"))?;
    Ok(file)
}

static COVER_BUSY: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Find a poster in the background, so a save never waits for the network.
fn spawn_cover(app: &AppHandle, sh: Arc<Shared>, id: String) {
    {
        let mut busy = COVER_BUSY.lock().unwrap_or_else(|e| e.into_inner());
        if busy.contains(&id) {
            return;
        }
        busy.push(id.clone());
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let path = sh.file("journal.json");
        // A second round runs when the name changed during the search.
        for _ in 0..3 {
            let name = {
                let _lock = journal::JOURNAL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                journal::load(&path).entries.into_iter().find(|e| e.id == id && journal::wants_cover(e)).map(|e| e.name)
            };
            let Some(name) = name else { break };
            let cfg = sh.core.lock().unwrap().cfg.clone();
            let found = journal::fetch_cover(&sh.dir, &cfg, &name);
            let _lock = journal::JOURNAL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let mut j = journal::load(&path);
            let Some(e) = j.entries.iter_mut().find(|e| e.id == id && e.name == name && journal::wants_cover(e)) else { continue };
            log(&sh.dir, &format!("Journal cover {}: {name}", if found.is_some() { "saved" } else { "not found" }));
            e.cover = found;
            e.cover_tried = true;
            if journal::save(&path, &j).is_ok() {
                let _ = app.emit("data-changed", ());
            }
            break;
        }
        COVER_BUSY.lock().unwrap_or_else(|e| e.into_inner()).retain(|x| x != &id);
    });
}

#[tauri::command]
async fn pick_folder(app: AppHandle) -> Option<String> {
    let picked = app.dialog().file().set_title("Choose a folder with games").blocking_pick_folder()?;
    picked.into_path().ok().map(|p| p.to_string_lossy().to_string())
}

// ------------------------------------------------------------------ app

/// Serves covers/<file> from the app data folder to the window ("covers" protocol).
fn covers_response(app: &AppHandle, path: &str) -> Response<Vec<u8>> {
    let name = urlencoding::decode(path.trim_start_matches('/')).map(|s| s.into_owned()).unwrap_or_default();
    let ok_name = regex::Regex::new(r"^[A-Za-z0-9_-][A-Za-z0-9_.-]*\.(jpg|png)$").unwrap();
    let not_found = || Response::builder().status(StatusCode::NOT_FOUND).body(vec![]).unwrap();
    if !ok_name.is_match(&name) {
        return not_found();
    }
    let Some(sh) = app.try_state::<Arc<Shared>>() else { return not_found() };
    match fs::read(sh.dir.join("covers").join(&name)) {
        Ok(bytes) => Response::builder()
            .header(header::CONTENT_TYPE, if name.ends_with(".png") { "image/png" } else { "image/jpeg" })
            .header(header::CACHE_CONTROL, "max-age=86400")
            .body(bytes)
            .unwrap(),
        Err(_) => not_found(),
    }
}

fn setup_tray(app: &tauri::App) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open GhostPlay", true, None::<&str>)?;
    let scan = MenuItem::with_id(app, "scan", "Scan for new games", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "Quit GhostPlay", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &scan, &quit_item])?;
    let mut tray = TrayIconBuilder::with_id("main")
        .tooltip("GhostPlay")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id.as_ref() {
            "open" => show_main(app),
            "scan" => {
                if let Some(sh) = app.try_state::<Arc<Shared>>() {
                    sh.wake();
                }
            }
            "quit" => quit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app)))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(PendingUpdate::default())
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec!["--hidden"])))
        .register_uri_scheme_protocol("covers", |ctx, req| covers_response(ctx.app_handle(), req.uri().path()))
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            fs::create_dir_all(dir.join("covers"))?;
            let first_run = !dir.join("config.json").exists();
            let cfg: Config = if first_run {
                let c = Config::default();
                write_json(&dir.join("config.json"), &c)?;
                c
            } else {
                read_json(&dir.join("config.json")).unwrap_or_default()
            };
            // config.json decides "start at sign-in" (also for data copied from the old version).
            // Debug builds never register themselves.
            if !cfg!(debug_assertions) {
                let al = app.autolaunch();
                if al.is_enabled().unwrap_or(false) != cfg.start_at_login {
                    let _ = if cfg.start_at_login { al.enable() } else { al.disable() };
                }
            }
            let reg = read_json(&dir.join("games.json")).unwrap_or_default();
            let (tx, rx) = mpsc::channel();
            let sh = Arc::new(Shared {
                dir: dir.clone(),
                core: Mutex::new(Core { cfg, games: vec![], reg, live: BTreeMap::new(), data: json!({ "games": [], "sessions": [], "statuses": STATUSES }), known: Default::default(), fetching: Default::default() }),
                wake: Mutex::new(tx),
            });
            log(&dir, "GhostPlay started");
            tracker::close_old_sessions(&sh);
            {
                let mut core = sh.core.lock().unwrap();
                sh.rebuild(&mut core);
            }
            app.manage(sh.clone());
            setup_tray(app)?;
            let handle = app.handle().clone();
            // Entries added before this feature, or while offline, get a poster now.
            for e in journal::load(&sh.file("journal.json")).entries.iter().filter(|e| journal::wants_cover(e)) {
                spawn_cover(&handle, sh.clone(), e.id.clone());
            }
            std::thread::spawn(move || tracker::run(handle, sh, rx));
            // Started at sign-in: stay in the tray. Started by the user: show the window.
            if !std::env::args().any(|a| a == "--hidden") {
                show_main(app.handle());
            }
            Ok(())
        })
        .on_window_event(|w, e| {
            // Closing the window keeps GhostPlay running in the tray, so play time still counts.
            if let WindowEvent::CloseRequested { api, .. } = e {
                api.prevent_close();
                let _ = w.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![api, pick_folder])
        .build(tauri::generate_context!())
        .expect("error while starting GhostPlay");

    app.run(|app, e| {
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen { .. } = e {
            show_main(app);
        }
        let _ = (app, &e);
    });
}
