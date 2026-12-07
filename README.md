<p align="center">
  <img src="brand/ghostplay-icon.png" width="96" alt="">
  <br>
  <img src="brand/ghostplay-text.png" width="300" alt="GhostPlay">
</p>

<p align="center">A light game library and play-time tracker for PC games outside Steam.</p>

![GhostPlay game page](docs/screenshot.png)

GhostPlay finds the games in your game folders, records how long you play each one, and shows them in a library with covers, details and a Play button. It works for every game, however you start it: from GhostPlay, a desktop shortcut or the game folder.

It runs on Windows with tools that are already installed: PowerShell and Chrome or Edge. There is nothing to build and no extra software to install.

## Features

- **Play time and last played** for each game, recorded automatically
- **Library** with covers in a grid, search, sorting and an Installed / All Games switch
- **Game page** with artwork, description, developer, release date, genres and Metacritic score from the Steam store
- **Play button**, and a button that opens the game folder
- **Status** (Plan to play, Playing, Beaten, Completed, …) and **favorites**
- **Statistics**: hours per week, most played games, games by status
- **Random game** picker
- **Themes**: Slime, Halloween and Witchcraft
- Opens in its own app window with its own icon
- Uninstalled games keep their history; hide any game you do not want to see

## Requirements

- Windows 10 or 11
- Windows PowerShell 5.1 (included in Windows)
- Google Chrome or Microsoft Edge (for the app window)

## Install

1. Clone the repo:
   ```powershell
   git clone https://github.com/stevenstacks/ghostplay.git
   cd ghostplay
   ```
2. Copy `config.example.json` to `config.json`.
3. In `config.json`, set `watchFolders` to the folders that hold your games. Each subfolder counts as one game.
4. Run the installer:
   ```powershell
   powershell -ExecutionPolicy Bypass -File install.ps1
   ```
5. Open **GhostPlay** from the Start Menu or the desktop.

If you skip steps 2 and 3, the installer makes `config.json` from the example. Edit it, then run `install.ps1` again.

The installer does not need admin rights. It adds:

- a scheduled task `GhostPlay` that starts the tracker when you sign in
- `GhostPlay` shortcuts in the Start Menu and on the desktop

## Settings (`config.json`)

| Key | What it does |
|---|---|
| `watchFolders` | Folders that hold your games. Each subfolder is one game. |
| `extraGames` | Games outside the watch folders: a list of `{ "name": "...", "folder": "..." }`. |
| `ignoreExe` | Exe names to skip when GhostPlay looks for the game exe (uninstallers, setup tools). Regular expression. |
| `launchExe` | Pick the exe for the Play button: `{ "Game name": "C:\\path\\to\\game.exe" }`. |
| `coverAppIds` | Pick the Steam app ID for covers and details when the automatic match is wrong: `{ "Game name": "883710" }`. |
| `manualHours` | Hours you played before you installed GhostPlay: `{ "Game name": 12 }`. |
| `steamLanguage` | Language for game descriptions, for example `english`. |
| `pollSeconds` | How often GhostPlay checks for running games. Default `60`. |
| `port` | Local port of the app. Default `47821`. |

After you change `config.json`, restart the tracker: run `install.ps1` again, or sign out and in.

## How it works

`tracker.ps1` runs in the background. Every 60 seconds it checks which programs run from your game folders. A game that runs starts a session, and the session ends when the game closes. A sleep or shutdown also ends the session at the last check.

The same script serves the app at `http://localhost:47821/`. Only your own PC can open it.

GhostPlay gets covers, artwork and game details from the public Steam store. It finds the Steam app ID in the game folder (`steam_appid.txt` and similar files) or by a search for the folder name.

## Your data

All data stays in the GhostPlay folder on your PC:

| File | What it holds |
|---|---|
| `sessions.csv` | Every play session: game, start, end, minutes |
| `games.json` | Every game GhostPlay has found, with its exe and details |
| `userdata.json` | Status, favorites and hidden games |
| `covers/` | Downloaded covers and artwork |
| `tracker.log` | Log of the tracker |

`sessions.csv` is a plain CSV file, so you can open it in Excel or Google Sheets. These files are in `.gitignore`.

## Uninstall

```powershell
powershell -ExecutionPolicy Bypass -File uninstall.ps1
```

This removes the scheduled task and the shortcuts. Your data files stay in the folder.

## Credits

- Icons: [Lucide](https://lucide.dev) (ISC license, `app/LICENSE-lucide.txt`)
- Font: [Creepster](https://fonts.google.com/specimen/Creepster) by Sideshow (SIL Open Font License, `app/LICENSE-Creepster-OFL.txt`)
- Game covers, artwork and details come from the Steam store and belong to their owners.
