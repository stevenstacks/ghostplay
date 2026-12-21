<p align="center">
  <img src="brand/ghostplay-icon.png" width="96" alt="">
  <br>
  <img src="brand/ghostplay-text.png" width="300" alt="GhostPlay">
</p>

<p align="center">A light game library and play-time tracker for PC games outside Steam.</p>

![GhostPlay game page](docs/screenshot.png)

GhostPlay finds the games in your game folders, records how long you play each one, and shows them in a library with covers, details and a Play button. It works for every game, however you start it: from GhostPlay, a desktop shortcut or the game folder.

GhostPlay is a small desktop app for Windows and macOS, made with [Tauri](https://tauri.app). It uses the web view that is already part of the system, so the download is about 3 MB.

## Features

- **Play time and last played** for each game, recorded automatically
- **Library** with covers in a grid, search, sorting and an Installed / All Games switch
- **Game page** with artwork, description, developer, release date, genres and Metacritic score from the Steam store
- **Play button**, and a button that opens the game folder
- **Status** (Backlog, Plan to play, Playing, Played, Completed, …) and **favorites**
- **Statistics**: hours per week, most played games, games by status
- **Random game** picker
- **Settings** page to add and remove game folders, with a folder picker and a Scan now button
- **Themes**: Slime, Halloween and Witchcraft
- Runs in the tray (menu bar on macOS) and starts when you sign in
- Uninstalled games keep their history; hide any game you do not want to see
- **Uninstall** a game (the folder goes to the Recycle Bin) or **remove** it from the library
- **Merge** an uninstalled game into another game, for example an old copy into the Steam copy: play history, status, journal and settings move over. GhostPlay first copies your data files to `backup/merge-<time>/`
- **Steam import**: pick which installed Steam games to show, and start them through Steam (see [Steam games](#steam-games))

## Install

1. Open [ghostplay.eaiku.com](https://ghostplay.eaiku.com), or the [Releases](https://github.com/stevenstacks/ghostplay/releases) page.
2. Download the file for your system:
   - Windows 10 or 11: `GhostPlay_x.y.z_x64_en-US.msi` or `GhostPlay_x.y.z_x64-setup.exe`
   - macOS: `GhostPlay_x.y.z_universal.dmg`
3. Install and open **GhostPlay**.
4. Go to **Settings** and add the folders that hold your games. Each folder inside them counts as one game.

**macOS:** the app is not signed yet, so macOS blocks it the first time. Right-click GhostPlay in Applications, select **Open**, then select **Open** again. If macOS says the app is damaged, run `xattr -cr /Applications/GhostPlay.app` in Terminal.

When you close the window, GhostPlay keeps running in the tray, so play time still counts. To stop it, select **Quit GhostPlay** in the tray menu.

### Updates

From version 0.3.1, GhostPlay tells you when a new version is out. Select **Download & Install Now**, or **Remind Me Later** to be asked again the next day. To turn the check off, clear **Check for updates automatically** in **Settings**.

- GhostPlay asks GitHub for the newest release 10 seconds after it starts and every 6 hours. It sends no personal data.
- Each update is signed. GhostPlay installs it only when the signature matches the public key built into the app.
- Version 0.2.x has no updater: download 0.3.1 once by hand.

The list of changes is on [ghostplay.eaiku.com](https://ghostplay.eaiku.com/updates.html) (source: `docs/updates.json`).

## Add a new game

1. Install the game into its own folder inside one of the game folders you added in **Settings**, for example `D:\Games\My New Game`.
2. Wait up to one minute, or select **Scan now** in Settings. The game shows up in the library under **Installed**, with its cover and details from Steam.
3. Play the game. Start it from GhostPlay or any other way. Play time counts while any program from the game folder runs.

The folder name is the game name, and GhostPlay uses it to find the game on Steam. Sessions shorter than one minute are not saved.

You need no manual steps for a game in a game folder. Only a game that runs from somewhere else needs `extraGames` in `config.json` (see below).

On macOS, a game is a folder or an `.app` bundle inside a game folder. Windows games that run through Wine, CrossOver or Whisky run as a Wine program, not from the game folder, so GhostPlay cannot count their play time yet.

## Settings (`config.json`)

You can change the game folders on the **Settings** page. The other settings are in `config.json` in the data folder (see [Your data](#your-data)).

| Key | What it does |
|---|---|
| `watchFolders` | Folders that hold your games. Each subfolder is one game. |
| `extraGames` | Games outside the watch folders: a list of `{ "name": "...", "folder": "..." }`. |
| `ignoreExe` | Program names to skip (uninstallers, setup tools). Regular expression. |
| `launchExe` | Pick the program for the Play button: `{ "Game name": "C:\\path\\to\\game.exe" }`. |
| `launchArgs` | Extra arguments for the Play button: `{ "Game name": "-fullscreen" }`. |
| `coverAppIds` | Pick the Steam app ID for covers and details when the automatic match is wrong: `{ "Game name": "883710" }`. |
| `manualHours` | Hours you played before you installed GhostPlay: `{ "Game name": 12 }`. |
| `steamLanguage` | Language for game descriptions, for example `english`. |
| `pollSeconds` | How often GhostPlay checks for running games. Default `60`. |
| `steamPath` | The Steam folder, when GhostPlay cannot find it by itself. |

GhostPlay reads `config.json` again at every check, so changes work within a minute.

## How it works

Every 60 seconds GhostPlay checks which programs run from your game folders. A game that runs starts a session, and the session ends when the game closes. A sleep, a shutdown or **Quit** also ends the session.

GhostPlay gets covers, artwork and game details from the public Steam store. It finds the Steam app ID in the game folder (`steam_appid.txt`) or by a search for the folder name. It uses a search result only when its name is close to the folder name.

For a game that is not on Steam, GhostPlay gets the box art and description from Wikipedia, and the developer, publisher, release date, genres and review score from Wikidata. No account or API key is needed.

**Your own images:** on a game page, click the ⋯ (more options) button to pick your own poster or banner (JPG or PNG). "Reset" goes back to the fetched image. A banner looks best at 1920 pixels wide or more.

## Steam games

GhostPlay reads the Steam files on your computer. It needs no Steam login and no API key.

1. In **Settings → Steam**, click **Import games**.
2. Select the installed Steam games you want to see, then click **Import**. GhostPlay shows only the games you import.
3. Click **Play** to start a game through Steam.

- GhostPlay does not add new Steam games by itself. They show as "new" in Settings until you import or skip them.
- Your Steam play time before the import shows as one **Steam** row in the game's history. Steam keeps only a total, not single sessions.
- GhostPlay times a Steam game while GhostPlay runs, also when you start the game in Steam. When GhostPlay was closed, it adds the missed time from the Steam total as one row with the Steam logo. To get exact sessions, turn on **Start GhostPlay when you sign in**.
- **Uninstall** opens Steam's uninstall window. **Remove from library** only hides the game in GhostPlay.

**Emulators:** when the emulator is inside the game folder, play time counts like for any other game. For Cemu (Wii U), the Play button starts the game directly (`Cemu.exe -g <game>`). For other emulators, set `launchExe` and `launchArgs`.

## Your data

All data stays on your computer, in this folder:

- Windows: `%APPDATA%\com.stevenstacks.ghostplay`
- macOS: `~/Library/Application Support/com.stevenstacks.ghostplay`

| File | What it holds |
|---|---|
| `config.json` | Settings |
| `sessions.csv` | Every play session: game, start, end, minutes, and the source (empty for GhostPlay, `steam` for time from Steam) |
| `games.json` | Every game GhostPlay has found, with its exe and details |
| `userdata.json` | Status, favorites and hidden games |
| `covers/` | Downloaded covers and artwork |
| `tracker.log` | Log of the tracker |

`sessions.csv` is a plain CSV file, so you can open it in Excel or Google Sheets.

**From the PowerShell version:**

1. Run `legacy/uninstall.ps1`. This stops the old tracker, so no session counts twice.
2. Copy `config.json`, `sessions.csv`, `games.json`, `userdata.json` and `covers/` from the `legacy` folder into the data folder above.
3. Start GhostPlay.

## Build from source

You need [Rust](https://rustup.rs) and the Tauri CLI (`cargo install tauri-cli --version "^2"`). On Windows you also need the Visual Studio C++ Build Tools.

```sh
cd src-tauri
cargo tauri dev     # run with a debug build
cargo tauri build   # make the installers in src-tauri/target/release/bundle
```

The **Build** workflow in GitHub Actions makes the Windows and macOS installers.

## Repository layout

| Folder | What it holds |
|---|---|
| `ui/` | The app page (HTML, CSS, JavaScript) and its fonts and logos |
| `src-tauri/` | The app: tracker, Steam lookup and data files (Rust), icons, Tauri config |
| `brand/` | Source logos and icons, and `make_logos.py` that makes the sidebar logos |
| `docs/` | The download page at [ghostplay.eaiku.com](https://ghostplay.eaiku.com) (GitHub Pages), and the screenshot for this README |
| `legacy/` | The first version: a PowerShell tracker with a local web server, for Windows only (tag `v0.1-powershell`). It still works, but the app replaces it. |
| `.github/workflows/` | The Build workflow |

## Credits

- Icons: [Lucide](https://lucide.dev) (ISC license, `ui/app/LICENSE-lucide.txt`)
- Font: [Creepster](https://fonts.google.com/specimen/Creepster) by Sideshow (SIL Open Font License, `ui/app/LICENSE-Creepster-OFL.txt`)
- Game covers, artwork and details come from the Steam store and belong to their owners.
- For games not on Steam: descriptions from [Wikipedia](https://www.wikipedia.org) (CC BY-SA 4.0) and details from [Wikidata](https://www.wikidata.org) (CC0).
