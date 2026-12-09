//! The local Steam library: installed games and Steam's own play time.
//! Reads only Steam's files on disk. No account, key or network.

use serde_json::{Map, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct SteamGame {
    pub app_id: String,
    pub name: String,
    pub folder: String,
    pub bytes: u64,
}

/// Steam's text format (VDF): "key" "value" or "key" { ... }. Keys in lower case,
/// because Steam writes the same key with different case.
pub fn parse_vdf(text: &str) -> Value {
    fn token(it: &mut std::iter::Peekable<std::str::Chars>) -> Option<String> {
        loop {
            match it.peek()? {
                c if c.is_whitespace() => {
                    it.next();
                }
                '/' => {
                    // Comment to the end of the line.
                    for c in it.by_ref() {
                        if c == '\n' {
                            break;
                        }
                    }
                }
                '{' | '}' => return Some(it.next()?.to_string()),
                '"' => {
                    it.next();
                    let mut s = String::new();
                    while let Some(c) = it.next() {
                        match c {
                            '\\' => {
                                if let Some(n) = it.next() {
                                    s.push(match n { 'n' => '\n', 't' => '\t', o => o });
                                }
                            }
                            '"' => break,
                            _ => s.push(c),
                        }
                    }
                    return Some(format!("\"{s}"));
                }
                _ => {
                    let mut s = String::from("\"");
                    while let Some(&c) = it.peek() {
                        if c.is_whitespace() || c == '{' || c == '}' || c == '"' {
                            break;
                        }
                        s.push(c);
                        it.next();
                    }
                    return Some(s);
                }
            }
        }
    }
    fn object(it: &mut std::iter::Peekable<std::str::Chars>) -> Map<String, Value> {
        let mut m = Map::new();
        while let Some(t) = token(it) {
            if t == "}" {
                break;
            }
            let Some(key) = t.strip_prefix('"').map(str::to_lowercase) else { continue };
            match token(it).as_deref() {
                Some("{") => {
                    let child = object(it);
                    // Same key twice: merge, so no data is lost.
                    match m.get_mut(&key) {
                        Some(Value::Object(old)) => old.extend(child),
                        _ => {
                            m.insert(key, Value::Object(child));
                        }
                    }
                }
                Some(v) if v.starts_with('"') => {
                    m.insert(key, Value::String(v[1..].to_string()));
                }
                _ => break,
            }
        }
        m
    }
    Value::Object(object(&mut text.chars().peekable()))
}

fn read_vdf(path: &Path) -> Option<Value> {
    Some(parse_vdf(&fs::read_to_string(path).ok()?))
}

/// The Steam folder: from config, the Windows registry, or the usual places.
pub fn steam_root(custom: &str) -> Option<PathBuf> {
    let mut tries: Vec<PathBuf> = vec![];
    if !custom.trim().is_empty() {
        tries.push(PathBuf::from(custom.trim()));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const NO_WINDOW: u32 = 0x0800_0000;
        if let Ok(out) = std::process::Command::new("reg")
            .args(["query", r"HKCU\Software\Valve\Steam", "/v", "SteamPath"])
            .creation_flags(NO_WINDOW)
            .output()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            if let Some(p) = text.lines().find_map(|l| l.split_once("REG_SZ").map(|(_, p)| p.trim().to_string())) {
                tries.push(PathBuf::from(p));
            }
        }
        tries.push(PathBuf::from(r"C:\Program Files (x86)\Steam"));
        tries.push(PathBuf::from(r"C:\Program Files\Steam"));
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        tries.push(Path::new(&home).join("Library/Application Support/Steam"));
    }
    tries.into_iter().find(|p| p.join("steamapps").is_dir())
}

/// Steam tools, not games.
fn is_tool(name: &str) -> bool {
    let n = name.to_lowercase();
    ["redistributable", "steamworks", "proton", "steam linux runtime", "dedicated server", "sdk", "soundtrack"].iter().any(|w| n.contains(w))
}

/// Names without ™, ® and ©, so they match covers and folder games.
fn clean_name(name: &str) -> String {
    name.replace(['™', '®', '©'], "").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// All fully installed Steam games, in every Steam library folder.
pub fn installed(root: &Path) -> Vec<SteamGame> {
    let mut libs = vec![root.to_path_buf()];
    if let Some(v) = read_vdf(&root.join("steamapps/libraryfolders.vdf")) {
        for lib in v["libraryfolders"].as_object().into_iter().flat_map(|m| m.values()) {
            if let Some(p) = lib["path"].as_str() {
                let p = PathBuf::from(p);
                if !libs.iter().any(|l| l.to_string_lossy().eq_ignore_ascii_case(&p.to_string_lossy())) {
                    libs.push(p);
                }
            }
        }
    }
    let mut games = vec![];
    for lib in libs {
        let apps = lib.join("steamapps");
        let Ok(rd) = fs::read_dir(&apps) else { continue };
        for e in rd.flatten() {
            let file = e.file_name().to_string_lossy().to_string();
            if !file.starts_with("appmanifest_") || !file.ends_with(".acf") {
                continue;
            }
            let Some(v) = read_vdf(&e.path()) else { continue };
            let s = &v["appstate"];
            let (Some(id), Some(name), Some(dir)) = (s["appid"].as_str(), s["name"].as_str(), s["installdir"].as_str()) else { continue };
            // Flag 4: fully installed. Updates add other flags, so test the bit.
            let flags: u64 = s["stateflags"].as_str().and_then(|f| f.parse().ok()).unwrap_or(0);
            let folder = apps.join("common").join(dir);
            if flags & 4 == 0 || is_tool(name) || !folder.is_dir() {
                continue;
            }
            games.push(SteamGame {
                app_id: id.to_string(),
                name: clean_name(name),
                folder: crate::tracker::trim_sep(&folder.to_string_lossy()),
                bytes: s["sizeondisk"].as_str().and_then(|b| b.parse().ok()).unwrap_or(0),
            });
        }
    }
    games.sort_by_key(|g| g.name.to_lowercase());
    games
}

/// Steam's play time per app ID: (minutes, last played as Unix seconds).
/// With more than one Steam account, the account used last.
pub fn playtimes(root: &Path) -> HashMap<String, (f64, i64)> {
    let mut out = HashMap::new();
    let newest = fs::read_dir(root.join("userdata"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("config/localconfig.vdf"))
        .filter_map(|p| Some((fs::metadata(&p).ok()?.modified().ok()?, p)))
        .max_by_key(|(t, _)| *t);
    let Some((_, path)) = newest else { return out };
    let Some(v) = read_vdf(&path) else { return out };
    let apps = &v["userlocalconfigstore"]["software"]["valve"]["steam"]["apps"];
    for (id, a) in apps.as_object().into_iter().flatten() {
        let minutes: f64 = a["playtime"].as_str().and_then(|m| m.parse().ok()).unwrap_or(0.0);
        let last: i64 = a["lastplayed"].as_str().and_then(|m| m.parse().ok()).unwrap_or(0);
        if minutes > 0.0 {
            out.insert(id.clone(), (minutes, last));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_vdf() {
        let v = parse_vdf("\"AppState\"\n{\n\t\"appid\"\t\t\"814380\"\n\t\"name\"\t\t\"Sekiro™: Shadows Die Twice\"\n\t\"UserConfig\" { \"language\" \"english\" }\n}");
        assert_eq!(v["appstate"]["appid"], "814380");
        assert_eq!(v["appstate"]["userconfig"]["language"], "english");
        assert_eq!(clean_name(v["appstate"]["name"].as_str().unwrap()), "Sekiro: Shadows Die Twice");
    }

    #[test]
    fn skips_tools() {
        assert!(is_tool("Steamworks Common Redistributables"));
        assert!(!is_tool("Red Dead Redemption 2"));
    }
}
