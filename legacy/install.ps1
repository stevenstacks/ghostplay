# Sets up GhostPlay for the current user. No admin needed. Safe to run again.
#  1. Scheduled task "GhostPlay": starts tracker.ps1 hidden at logon.
#     The tracker records play time and serves the app on http://localhost:<port>/
#  2. "GhostPlay" shortcuts (Start Menu + Desktop): open the app in its own Chrome or Edge window.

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

# 2. Shortcuts: open the app in its own Chrome or Edge window.
$browser = $null
foreach ($key in 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\chrome.exe',
                 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\chrome.exe',
                 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\msedge.exe') {
    $p = (Get-ItemProperty $key -ErrorAction SilentlyContinue).'(default)'
    if ($p -and (Test-Path $p)) { $browser = $p; break }
}
if ($browser) {
    $shell = New-Object -ComObject WScript.Shell
    foreach ($dir in [Environment]::GetFolderPath('Programs'), [Environment]::GetFolderPath('Desktop')) {
        $lnk = $shell.CreateShortcut((Join-Path $dir 'GhostPlay.lnk'))
        $lnk.TargetPath   = $browser
        $lnk.Arguments    = "--app=$Url --window-size=1400,900"
        $lnk.IconLocation = (Join-Path $Root 'app\icon.ico')
        $lnk.Description  = 'GhostPlay - game library and play-time tracker'
        $lnk.Save()
    }
    Write-Host 'Made "GhostPlay" shortcuts in the Start Menu and on the Desktop.'
} else {
    Write-Host "No Chrome or Edge found. Open $Url in your browser."
}

Start-ScheduledTask -TaskName 'GhostPlay'
Write-Host "Installed. GhostPlay: $Url"
