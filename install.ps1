# Sets up GhostPlay for the current user. No admin needed. Safe to run again.
#  1. Scheduled task "GhostPlay": starts tracker.ps1 hidden at logon.
#     The tracker records play time and serves the app on http://localhost:<port>/
#  2. "GhostPlay" shortcuts (Start Menu + Desktop): open the app in its own window.
#     If GhostPlay is installed as a browser app, the browser's shortcuts are used instead.

$Root    = $PSScriptRoot
$Tracker = Join-Path $Root 'tracker.ps1'

if (-not (Test-Path (Join-Path $Root 'config.json'))) {
    Copy-Item (Join-Path $Root 'config.example.json') (Join-Path $Root 'config.json')
    Write-Host 'Made config.json. Edit watchFolders in it to point to your game folders.'
}
$cfg  = Get-Content (Join-Path $Root 'config.json') -Raw | ConvertFrom-Json
$Port = 47821
if ($cfg.port) { $Port = [int]$cfg.port }
$Url  = "http://localhost:$Port/"

# Clean up names from older versions (GameTracker, Gamestack, GhostStack, Game Library, gametracker://).
foreach ($old in 'GameTracker', 'Gamestack', 'GhostStack') {
    Stop-ScheduledTask -TaskName $old -ErrorAction SilentlyContinue
    Unregister-ScheduledTask -TaskName $old -Confirm:$false -ErrorAction SilentlyContinue
}
Remove-Item 'HKCU:\Software\Classes\gametracker' -Recurse -Force -ErrorAction SilentlyContinue
foreach ($dir in [Environment]::GetFolderPath('Programs'), [Environment]::GetFolderPath('Desktop')) {
    foreach ($old in 'Game Library.lnk', 'Gamestack.lnk', 'GhostStack.lnk') { Remove-Item (Join-Path $dir $old) -ErrorAction SilentlyContinue }
}

# 1. Scheduled task
$action  = New-ScheduledTaskAction -Execute 'conhost.exe' -Argument "--headless powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$Tracker`""
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME
$set     = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew
Register-ScheduledTask -TaskName 'GhostPlay' -Action $action -Trigger $trigger -Settings $set `
    -Description 'GhostPlay: tracks play time of games outside Steam and serves the library app' -Force | Out-Null

# 2. Shortcuts.
# Best: GhostPlay installed as a browser app (Chrome/Edge menu > Install). Then the browser makes
# the shortcuts, and the taskbar shows and pins the GhostPlay icon. We make no shortcuts of our own.
# Else: our own app-window shortcuts. These work, but a pinned window shows the browser icon.
$shell = New-Object -ComObject WScript.Shell
function Test-OwnShortcut($file) {   # our shortcut, not the one the browser made for the installed app
    $l = $shell.CreateShortcut($file)
    return ($l.Arguments -match '--app=http://localhost') -and ($l.TargetPath -notmatch '_proxy\.exe$')
}
$installedApp = Get-ChildItem ([Environment]::GetFolderPath('Programs')), ([Environment]::GetFolderPath('Desktop')) -Recurse -Filter 'GhostPlay.lnk' -ErrorAction SilentlyContinue |
    Where-Object { $l = $shell.CreateShortcut($_.FullName); $l.TargetPath -match '_proxy\.exe$' -and $l.Arguments -match '--app-id=' } |
    Select-Object -First 1
$browser = $null
foreach ($key in 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\chrome.exe',
                 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\chrome.exe',
                 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\msedge.exe') {
    $p = (Get-ItemProperty $key -ErrorAction SilentlyContinue).'(default)'
    if ($p -and (Test-Path $p)) { $browser = $p; break }
}
if ($installedApp) {
    foreach ($dir in [Environment]::GetFolderPath('Programs'), [Environment]::GetFolderPath('Desktop')) {
        $own = Join-Path $dir 'GhostPlay.lnk'
        if ((Test-Path $own) -and (Test-OwnShortcut $own)) { Remove-Item $own }
    }
    Write-Host 'GhostPlay is installed as a browser app. Open it from the Start Menu.'
} elseif ($browser) {
    foreach ($dir in [Environment]::GetFolderPath('Programs'), [Environment]::GetFolderPath('Desktop')) {
        $lnk = $shell.CreateShortcut((Join-Path $dir 'GhostPlay.lnk'))
        $lnk.TargetPath   = $browser
        $lnk.Arguments    = "--app=$Url --window-size=1400,900"
        $lnk.IconLocation = (Join-Path $Root 'app\icon.ico')
        $lnk.Description  = 'GhostPlay - game library and play-time tracker'
        $lnk.Save()
    }
    Write-Host 'Made "GhostPlay" shortcuts in the Start Menu and on the Desktop.'
    Write-Host 'Tip: for the GhostPlay icon on a pinned taskbar button, open GhostPlay and install it as an app (browser menu > Install). Then run install.ps1 again.'
} else {
    Write-Host "No Chrome or Edge found. Open $Url in your browser."
}

Start-ScheduledTask -TaskName 'GhostPlay'
Write-Host "Installed. GhostPlay: $Url"
