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
- **Settings** page to add and remove game folders, with a folder picker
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
2. Run the installer:
   ```powershell
   powershell -ExecutionPolicy Bypass -File install.ps1
   ```
3. Open **GhostPlay** from the Start Menu or the desktop.
4. Go to **Settings** and add the folders that hold your games. Each folder inside them counts as one game.

If there is no `config.json`, the installer makes one from `config.example.json`.

The installer does not need admin rights. It adds:

- a scheduled task `GhostPlay` that starts the tracker when you sign in
- `GhostPlay` shortcuts in the Start Menu and on the desktop

**Pin to the taskbar:** the shortcut opens GhostPlay in a Chrome or Edge app window. When you pin that window, Windows shows the browser icon. For the GhostPlay icon, install GhostPlay as an app: open it in a normal browser tab, then use the install icon in the address bar (or browser menu > Install). Run `install.ps1` again after that, so it removes its own shortcuts.

## Add a new game

1. Install the game into its own folder inside one of your game folders, for example `D:\Games\My New Game`.
2. Wait up to one minute. The game shows up in the library under **Installed**, with its cover and details from Steam.
3. Play the game. Start it from GhostPlay or any other way. Play time counts while any exe from the game folder runs.

The folder name is the game name, and GhostPlay uses it to find the game on Steam. Sessions shorter than one minute are not saved.

If the game runs from somewhere else (for example a launcher that starts an exe in its own folder), add that folder in `extraGames`.

## Settings (`config.json`)

You can change the game folders on the **Settings** page. The other settings are in `config.json`.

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

GhostPlay reads `config.json` again at every check, so changes work within a minute. Only a new `port` needs a restart: run `install.ps1` again.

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
