# Removes the GhostPlay scheduled task and shortcuts (and those of older versions).
# Your data (sessions.csv, games.json, userdata.json, covers) stays in this folder.

foreach ($task in 'GhostPlay', 'GhostStack', 'Gamestack', 'GameTracker') {
    Stop-ScheduledTask -TaskName $task -ErrorAction SilentlyContinue
    Unregister-ScheduledTask -TaskName $task -Confirm:$false -ErrorAction SilentlyContinue
}
Get-CimInstance Win32_Process -Filter "Name='powershell.exe'" |
    Where-Object CommandLine -match 'tracker\.ps1' |
    ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
Remove-Item 'HKCU:\Software\Classes\gametracker' -Recurse -Force -ErrorAction SilentlyContinue
foreach ($dir in [Environment]::GetFolderPath('Programs'), [Environment]::GetFolderPath('Desktop')) {
    foreach ($name in 'GhostPlay.lnk', 'GhostStack.lnk', 'Gamestack.lnk', 'Game Library.lnk') {
        $file = Join-Path $dir $name
        if (Test-Path $file) { Remove-Item $file }
    }
}
Write-Host 'Uninstalled. Your data files are still in this folder.'
