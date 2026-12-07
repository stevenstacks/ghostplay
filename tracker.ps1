# GhostPlay - records play sessions for games outside Steam, and serves the dashboard on http://localhost.
# Every game folder inside a watch folder counts as one game.
# When any exe from that folder runs, the game is "playing".

$Root         = $PSScriptRoot
$ConfigFile   = Join-Path $Root 'config.json'
$SessionsFile = Join-Path $Root 'sessions.csv'
$StateFile    = Join-Path $Root 'state.json'
$UserFile     = Join-Path $Root 'userdata.json'   # status, favorite, hidden (from the dashboard)
$LogFile      = Join-Path $Root 'tracker.log'
$RegistryFile = Join-Path $Root 'games.json'   # every game ever found; never shrinks

# Only one tracker may run.
$mutex = New-Object System.Threading.Mutex($false, 'Local\GhostPlayMutex')
if (-not $mutex.WaitOne(0)) { exit }

function Write-Log($msg) {
    Add-Content -Path $LogFile -Value ("{0}  {1}" -f (Get-Date).ToString('s'), $msg)
}

function Get-Config { [IO.File]::ReadAllText($ConfigFile) | ConvertFrom-Json }
function Save-Config($cfg) {
    [IO.File]::WriteAllText($ConfigFile, ($cfg | ConvertTo-Json -Depth 8), (New-Object Text.UTF8Encoding $false))
}

# Settings page: the game folders, if they exist, and how many games each holds.
function Get-SettingsJson {
    $folders = @(foreach ($wf in @($script:cfg.watchFolders)) {
        $exists = Test-Path $wf -PathType Container
        $count = 0
        if ($exists) { $count = @(Get-ChildItem $wf -Directory -ErrorAction SilentlyContinue).Count }
        [ordered]@{ path = [string]$wf; exists = $exists; games = $count }
    })
    $browse = 'idle'
    if ($script:Browse -and -not $script:Browse.Proc.HasExited) { $browse = 'open' }
    return ([ordered]@{ folders = $folders; browse = $browse } | ConvertTo-Json -Depth 4 -Compress)
}

# Clean a folder path from the page: no quotes, no trailing "\", full path.
function Get-CleanPath([string]$p) {
    $p = $p.Trim().Trim('"').Trim()
    if (-not $p) { return '' }
    $p = $p.TrimEnd('\')
    if ($p -match '^[A-Za-z]:$') { return $p + '\' }   # a drive root stays "D:\"
    return $p
}

function Get-GameList($cfg) {
    $list = @()
    foreach ($wf in $cfg.watchFolders) {
        if (Test-Path $wf) {
            foreach ($d in Get-ChildItem $wf -Directory) {
                $list += [pscustomobject]@{ Name = $d.Name; Folder = $d.FullName.TrimEnd('\') }
            }
        }
    }
    foreach ($g in $cfg.extraGames) {
        $list += [pscustomobject]@{ Name = $g.name; Folder = $g.folder.TrimEnd('\') }
    }
    return $list
}

# --- Cover art (Steam portrait art, 600x900) ---------------------------------
$CoverDir = Join-Path $Root 'covers'
$script:CoverTried = @{}   # try each game once per tracker start

function Find-AppId($name, $folder, $cfg) {
    if ($cfg.coverAppIds -and ($cfg.coverAppIds.PSObject.Properties.Name -contains $name)) {
        return [string]$cfg.coverAppIds.$name
    }
    if ($folder -and (Test-Path $folder)) {
        $files = Get-ChildItem $folder -Recurse -Depth 2 -File -ErrorAction SilentlyContinue |
                 Where-Object { $_.Name -match '^(steam_appid\.txt|steam_emu\.ini|steam_api.*\.ini|cream_api\.ini)$' }
        foreach ($f in $files) {
            $txt = Get-Content $f.FullName -Raw -ErrorAction SilentlyContinue
            if ($f.Name -eq 'steam_appid.txt' -and $txt -match '^\s*(\d+)') { return $Matches[1] }
            if ($txt -match '(?im)^\s*app_?id\s*=\s*(\d+)') { return $Matches[1] }
        }
    }
    $term = [uri]::EscapeDataString($name)
    $r = Invoke-RestMethod "https://store.steampowered.com/api/storesearch/?term=$term&cc=us&l=english" -TimeoutSec 20
    if ($r.items -and $r.items.Count -gt 0) { return [string]$r.items[0].id }
    return $null
}

function Get-Cover($name, $entry, $cfg) {
    $script:CoverTried[$name] = $true
    try {
        $appId = Find-AppId $name $entry.folder $cfg
        if (-not $appId) { Write-Log "No cover found: $name"; return $false }
        New-Item -ItemType Directory -Force $CoverDir | Out-Null
        $file = Join-Path $CoverDir "$appId.jpg"
        $urls = @("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/$appId/library_600x900.jpg",
                  "https://cdn.cloudflare.steamstatic.com/steam/apps/$appId/library_600x900.jpg")
        foreach ($u in $urls) {
            try {
                Invoke-WebRequest $u -OutFile $file -UseBasicParsing -TimeoutSec 30
                $entry.appId = $appId
                $entry.cover = "covers/$appId.jpg"
                Write-Log "Cover saved: $name (app $appId)"
                return $true
            } catch { }
        }
        Write-Log "No portrait art on Steam: $name (app $appId)"
    } catch { Write-Log "Cover error for ${name}: $_" }
    return $false
}

# Steam user tags from the store page (the API gives only broad genres, e.g. just "Action").
# Returns the top tags in Steam's order; the dashboard picks the genre-like ones.
function Get-Tags($appId) {
    try {
        $s = New-Object Microsoft.PowerShell.Commands.WebRequestSession
        foreach ($c in @(@('birthtime', '0'), @('lastagecheckage', '1-January-1980'), @('wants_mature_content', '1'))) {
            $s.Cookies.Add((New-Object System.Net.Cookie($c[0], $c[1], '/', 'store.steampowered.com')))   # skip the age check page
        }
        $r = Invoke-WebRequest "https://store.steampowered.com/app/$appId/?l=english" -WebSession $s -UseBasicParsing -TimeoutSec 30
        $html = [Text.Encoding]::UTF8.GetString($r.RawContentStream.ToArray())
        $tags = [regex]::Matches($html, '<a[^>]*class="app_tag"[^>]*>\s*([^<]+?)\s*</a>') |
                ForEach-Object { [Net.WebUtility]::HtmlDecode($_.Groups[1].Value) } | Select-Object -First 20
        return ,@($tags)
    } catch { Write-Log "Tags error for app ${appId}: $_" }
    return ,@()
}
# Game details from the Steam store: description, developer, genres, hero image, logo.
function Get-Meta($name, $entry, $cfg) {
    $appId = $entry.appId
    try {
        $lang = 'english'
        if ($cfg.steamLanguage) { $lang = $cfg.steamLanguage }
        $r   = Invoke-WebRequest "https://store.steampowered.com/api/appdetails?appids=$appId&l=$lang" -UseBasicParsing -TimeoutSec 30
        $txt = [Text.Encoding]::UTF8.GetString($r.RawContentStream.ToArray())
        $d   = ($txt | ConvertFrom-Json).$appId.data
        $meta = @{}
        if ($d) {
            $desc = [Net.WebUtility]::HtmlDecode(($d.short_description -replace '<[^>]+>', ''))
            $meta = @{
                description = $desc.Trim()
                developers  = @($d.developers)
                publishers  = @($d.publishers)
                releaseDate = $d.release_date.date
                genres      = @($d.genres | ForEach-Object { $_.description })
                metacritic  = $(if ($d.metacritic) { $d.metacritic.score } else { $null })
            }
            $meta.tags = Get-Tags $appId
        }
        $base = "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/$appId"
        foreach ($img in @(@{ key = 'hero'; url = "$base/library_hero.jpg"; file = "${appId}_hero.jpg" },
                           @{ key = 'logo'; url = "$base/logo.png";         file = "${appId}_logo.png" })) {
            try {
                Invoke-WebRequest $img.url -OutFile (Join-Path $CoverDir $img.file) -UseBasicParsing -TimeoutSec 30
                $meta[$img.key] = "covers/$($img.file)"
            } catch { }
        }
        $entry.meta      = $meta
        $entry.metaAppId = $appId
        Write-Log "Details saved: $name (app $appId)"
        return $true
    } catch { Write-Log "Details error for ${name}: $_" }
    return $false
}

# The exe that the Play button starts: the largest exe in the game folder, not an uninstaller.
function Find-Exe($folder, $ignore) {
    if (-not $folder -or -not (Test-Path $folder)) { return $null }
    foreach ($depth in 0, 2) {
        $exe = Get-ChildItem $folder -Filter *.exe -File -Recurse -Depth $depth -ErrorAction SilentlyContinue |
               Where-Object { $_.BaseName -notmatch $ignore -and $_.DirectoryName -notmatch '\\_' } |
               Sort-Object Length -Descending | Select-Object -First 1
        if ($exe) { return $exe.FullName }
    }
    return $null
}

# Keep a permanent record of each game, so uninstalled games stay in the library.
function Update-Registry($games, $cfg) {
    $reg = @{}
    if (Test-Path $RegistryFile) {
        $old = Get-Content $RegistryFile -Raw | ConvertFrom-Json
        foreach ($p in $old.PSObject.Properties) {
            $e = @{}
            foreach ($q in $p.Value.PSObject.Properties) { $e[$q.Name] = $q.Value }
            $reg[$p.Name] = $e
        }
    }
    $changed = $false
    foreach ($g in $games) {
        if (-not $reg.ContainsKey($g.Name)) {
            $reg[$g.Name] = @{ folder = $g.Folder; firstSeen = (Get-Date).ToString('s') }
            $changed = $true
            Write-Log "New game found: $($g.Name)"
        } elseif ($reg[$g.Name].folder -ne $g.Folder) {
            $reg[$g.Name].folder = $g.Folder
            $changed = $true
        }
    }
    # Fetch missing covers. A new app ID in coverAppIds replaces the old cover.
    foreach ($n in @($reg.Keys)) {
        $e = $reg[$n]
        $want = $null
        if ($cfg.coverAppIds -and ($cfg.coverAppIds.PSObject.Properties.Name -contains $n)) { $want = [string]$cfg.coverAppIds.$n }
        $need = (-not $e.cover) -or ($want -and $e.appId -ne $want) -or
                ($e.cover -and -not (Test-Path (Join-Path $Root $e.cover)))
        if ($need -and -not $script:CoverTried.ContainsKey("$n|$want")) {
            $script:CoverTried["$n|$want"] = $true
            if (Get-Cover $n $e $cfg) { $changed = $true }
        }
        # Fetch details once per app ID.
        if ($e.appId -and $e.metaAppId -ne $e.appId -and -not $script:CoverTried.ContainsKey("meta|$n|$($e.appId)")) {
            $script:CoverTried["meta|$n|$($e.appId)"] = $true
            if (Get-Meta $n $e $cfg) { $changed = $true }
        }
        # Older entries have no Steam tags yet: fetch them once.
        if ($e.appId -and $e.meta -and -not ($e.meta.PSObject.Properties.Name -contains 'tags') -and -not ($e.meta -is [hashtable] -and $e.meta.ContainsKey('tags')) -and
            -not $script:CoverTried.ContainsKey("tags|$n")) {
            $script:CoverTried["tags|$n"] = $true
            $tags = Get-Tags $e.appId
            if ($tags.Count) {
                if ($e.meta -is [hashtable]) { $e.meta.tags = $tags } else { $e.meta | Add-Member -NotePropertyName tags -NotePropertyValue $tags -Force }
                $changed = $true
                Write-Log "Tags saved: $n"
            }
        }
        # Find the exe for the Play button. Look again if the old exe is gone.
        if (-not $e.exe -or -not (Test-Path $e.exe)) {
            $exe = Find-Exe $e.folder $cfg.ignoreExe
            if ($exe -and $exe -ne $e.exe) { $e.exe = $exe; $changed = $true }
        }
    }
    if ($changed -or -not (Test-Path $RegistryFile)) {
        (ConvertTo-Json -InputObject $reg -Depth 6) | Set-Content -Path $RegistryFile -Encoding UTF8
    }
    return $reg
}

function Get-RunningGames($games, $ignore) {
    # Read each process path only once: a process can close between two reads, and then Path is null.
    $paths = @(foreach ($p in Get-Process) {
        $path = $p.Path
        if ($path -and ($p.ProcessName -notmatch $ignore)) { $path }
    })
    $running = @{}
    foreach ($g in $games) {
        $prefix = $g.Folder + '\'
        foreach ($path in $paths) {
            if ($path.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
                $running[$g.Name] = $true
                break
            }
        }
    }
    return $running
}

function Add-Session($name, [datetime]$start, [datetime]$end) {
    $minutes = [math]::Round(($end - $start).TotalMinutes, 1)
    if ($minutes -lt 1) { return }   # ignore very short starts
    [pscustomobject]@{
        Game    = $name
        Start   = $start.ToString('s')
        End     = $end.ToString('s')
        Minutes = $minutes
    } | Export-Csv -Path $SessionsFile -Append -NoTypeInformation -Encoding UTF8
    Write-Log "Session: $name  $minutes min"
}

function Save-State($state) {
    $obj = @{}
    foreach ($k in $state.Keys) {
        $obj[$k] = @{ Start = $state[$k].Start.ToString('s'); LastSeen = $state[$k].LastSeen.ToString('s') }
    }
    ($obj | ConvertTo-Json -Depth 4) | Set-Content -Path $StateFile -Encoding UTF8
}

# --- User data: status, favorite, hidden (set from the dashboard) -----------
$Statuses = @('Not played', 'Plan to play', 'Playing', 'On hold', 'Beaten', 'Completed', 'Abandoned')

function Get-UserData {
    $u = @{}
    if (Test-Path $UserFile) {
        $o = Get-Content $UserFile -Raw | ConvertFrom-Json
        foreach ($p in $o.PSObject.Properties) {
            $e = @{}
            foreach ($q in $p.Value.PSObject.Properties) { $e[$q.Name] = $q.Value }
            $u[$p.Name] = $e
        }
    }
    return $u
}

function Save-UserData($u) {
    (ConvertTo-Json -InputObject $u -Depth 4) | Set-Content -Path $UserFile -Encoding UTF8
}

# --- Data for the dashboard (JSON) -------------------------------------------
function Build-Data($cfg, $games, $state, $reg, $user) {
    $sessions = @()
    if (Test-Path $SessionsFile) { $sessions = @(Import-Csv $SessionsFile) }
    $now = Get-Date

    # Include every game ever found, and every game with sessions, even if uninstalled.
    $names = @($reg.Keys) + @($sessions | ForEach-Object Game) | Sort-Object -Unique
    $script:KnownNames = @{}

    $out = @()
    foreach ($n in $names) {
        $script:KnownNames[$n] = $true
        $mine    = @($sessions | Where-Object { $_.Game -eq $n })
        $minutes = 0.0
        foreach ($s in $mine) { $minutes += [double]$s.Minutes }
        $last  = $null; $first = $null
        if ($mine.Count -gt 0) {
            $last  = ($mine | ForEach-Object { [datetime]$_.End }   | Measure-Object -Maximum).Maximum
            $first = ($mine | ForEach-Object { [datetime]$_.Start } | Measure-Object -Minimum).Minimum
        }
        $playing = $state.ContainsKey($n)
        if ($playing) {
            $minutes += ($state[$n].LastSeen - $state[$n].Start).TotalMinutes
            $last = $now
            if (-not $first) { $first = $state[$n].Start }
        }
        if ($cfg.manualHours -and ($cfg.manualHours.PSObject.Properties.Name -contains $n)) {
            $minutes += [double]$cfg.manualHours.$n * 60
        }
        $g  = $games | Where-Object { $_.Name -eq $n } | Select-Object -First 1
        $r  = $(if ($reg.ContainsKey($n)) { $reg[$n] } else { @{} })
        $ud = $(if ($user.ContainsKey($n)) { $user[$n] } else { @{} })
        $out += @{
            name         = $n
            folder       = $(if ($g) { $g.Folder } else { $r.folder })
            installed    = [bool]$g
            cover        = $r.cover
            meta         = $r.meta
            canLaunch    = [bool]($g -and ($r.exe -or ($cfg.launchExe -and ($cfg.launchExe.PSObject.Properties.Name -contains $n))))
            minutes      = [math]::Round($minutes, 1)
            sessions     = $mine.Count + $(if ($playing) { 1 } else { 0 })
            lastPlayed   = $(if ($last)  { ([datetime]$last).ToString('s') }  else { $null })
            firstPlayed  = $(if ($first) { ([datetime]$first).ToString('s') } else { $null })
            playing      = $playing
            playingSince = $(if ($playing) { $state[$n].Start.ToString('s') } else { $null })
            status       = $ud.status
            favorite     = [bool]$ud.favorite
            hidden       = [bool]$ud.hidden
        }
    }

    $all = @($sessions | ForEach-Object {
        @{ game = $_.Game; start = $_.Start; end = $_.End; minutes = [double]$_.Minutes }
    })
    $data = @{ generated = $now.ToString('s'); statuses = $Statuses; games = $out; sessions = $all }
    return (ConvertTo-Json -InputObject $data -Depth 8 -Compress)
}

function Update-DataJson {
    $script:DataJson = Build-Data $script:cfg $script:Games $script:state $script:Reg (Get-UserData)
}

# --- One check of running games ----------------------------------------------
function Invoke-Tick {
    $script:cfg   = Get-Config
    $script:Games = Get-GameList $script:cfg
    $script:Reg   = Update-Registry $script:Games $script:cfg
    $running      = Get-RunningGames $script:Games $script:cfg.ignoreExe
    $now          = Get-Date
    $poll         = [int]$script:cfg.pollSeconds
    $state        = $script:state

    foreach ($n in @($state.Keys)) {
        $gap = ($now - $state[$n].LastSeen).TotalSeconds
        if (-not $running.ContainsKey($n)) {
            Add-Session $n $state[$n].Start $now
            $state.Remove($n)
        } elseif ($gap -gt ($poll * 3)) {
            # PC was asleep: end the session at the last check, then start a new one.
            Add-Session $n $state[$n].Start $state[$n].LastSeen
            $state[$n] = @{ Start = $now; LastSeen = $now }
        } else {
            $state[$n].LastSeen = $now
        }
    }
    foreach ($n in $running.Keys) {
        if (-not $state.ContainsKey($n)) {
            $state[$n] = @{ Start = $now; LastSeen = $now }
            Write-Log "Started: $n"
            # First play: set the status to "Playing" if it is empty, "Not played" or "Plan to play".
            $u = Get-UserData
            if (-not $u.ContainsKey($n)) { $u[$n] = @{} }
            if (@($null, '', 'Not played', 'Plan to play') -contains $u[$n].status) {
                $u[$n].status = 'Playing'
                Save-UserData $u
            }
        }
    }
    Save-State $state
    Update-DataJson
}

# --- Local web server (only this PC can connect) -----------------------------
function Send-Response($ctx, [int]$code, $body, [string]$type, [string]$cache = 'no-store') {
    $res = $ctx.Response
    if ($body -is [byte[]]) { $bytes = $body } else { $bytes = [Text.Encoding]::UTF8.GetBytes([string]$body) }
    $res.StatusCode  = $code
    $res.ContentType = $type
    $res.Headers['Cache-Control'] = $cache
    $res.Headers['X-Content-Type-Options'] = 'nosniff'
    $res.ContentLength64 = $bytes.Length
    $res.OutputStream.Write($bytes, 0, $bytes.Length)
    $res.OutputStream.Close()
}

function Invoke-Request($ctx) {
    $req  = $ctx.Request
    $path = $req.Url.AbsolutePath
    $okHosts = @("localhost:$Port", "127.0.0.1:$Port")

    # Block other websites: wrong Host (DNS rebinding) or a foreign Origin.
    if ($okHosts -notcontains $req.Headers['Host']) { return Send-Response $ctx 403 'Forbidden' 'text/plain' }
    $origin = $req.Headers['Origin']
    if ($origin -and (@($okHosts | ForEach-Object { "http://$_" }) -notcontains $origin)) {
        return Send-Response $ctx 403 'Forbidden' 'text/plain'
    }

    if ($req.HttpMethod -eq 'GET') {
        if ($path -eq '/' -or $path -eq '/index.html') {
            return Send-Response $ctx 200 ([IO.File]::ReadAllBytes((Join-Path $Root 'dashboard.html'))) 'text/html; charset=utf-8'
        }
        if ($path -eq '/api/data') { return Send-Response $ctx 200 $script:DataJson 'application/json; charset=utf-8' }
        if ($path -eq '/api/settings') { return Send-Response $ctx 200 (Get-SettingsJson) 'application/json; charset=utf-8' }
        if ($path -eq '/api/browse') {
            $b = $script:Browse
            if (-not $b) { return Send-Response $ctx 200 '{"state":"idle"}' 'application/json' }
            if (-not $b.Proc.HasExited) { return Send-Response $ctx 200 '{"state":"open"}' 'application/json' }
            $picked = ''
            if (Test-Path $b.Out) { $picked = ([IO.File]::ReadAllText($b.Out)).Trim(); Remove-Item $b.Out -ErrorAction SilentlyContinue }
            $b.Proc.Dispose()   # release the process handle
            $script:Browse = $null
            return Send-Response $ctx 200 (([ordered]@{ state = 'done'; path = $picked }) | ConvertTo-Json -Compress) 'application/json; charset=utf-8'
        }
        # Static files: covers/ and app/ (icons, manifest). The name pattern blocks "..\" paths.
        if ($path -match '^/(covers|app)/([A-Za-z0-9_-][A-Za-z0-9_.-]*\.(jpg|png|ico|webmanifest|woff2))$') {
            $file = Join-Path (Join-Path $Root $Matches[1]) $Matches[2]
            if (Test-Path $file -PathType Leaf) {
                $types = @{ jpg = 'image/jpeg'; png = 'image/png'; ico = 'image/x-icon'; webmanifest = 'application/manifest+json'; woff2 = 'font/woff2' }
                $cache = if ($Matches[1] -eq 'covers') { 'max-age=86400' } else { 'no-cache' }
        return Send-Response $ctx 200 ([IO.File]::ReadAllBytes($file)) $types[$Matches[3]] $cache
            }
        }
        return Send-Response $ctx 404 'Not found' 'text/plain'
    }

    if ($req.HttpMethod -ne 'POST') { return Send-Response $ctx 405 'Method not allowed' 'text/plain' }
    # A custom header forces a CORS preflight, which this server never allows. So only our own page can POST.
    if ($req.Headers['X-GhostPlay'] -ne '1') { return Send-Response $ctx 403 'Forbidden' 'text/plain' }

    $reader = New-Object IO.StreamReader($req.InputStream, [Text.Encoding]::UTF8)
    try { $body = $reader.ReadToEnd() | ConvertFrom-Json } finally { $reader.Dispose() }

    if ($path -eq '/api/folders') {
        $cfg  = Get-Config
        $list = @($cfg.watchFolders | ForEach-Object { [string]$_ })
        $p    = Get-CleanPath ([string]$body.path)
        $hit  = @($list | Where-Object { $_.TrimEnd('\') -ieq $p.TrimEnd('\') })
        switch ([string]$body.action) {
            'add' {
                if (-not $p) { return Send-Response $ctx 400 'Enter a folder path.' 'text/plain' }
                if ($p -notmatch '^([A-Za-z]:\\|\\\\[^\\]+\\[^\\]+)') { return Send-Response $ctx 400 'Use a full path, for example D:\Games.' 'text/plain' }
                if (-not (Test-Path -LiteralPath $p -PathType Container)) { return Send-Response $ctx 400 "Folder not found: $p" 'text/plain' }
                $p = (Get-Item -LiteralPath $p).FullName.TrimEnd('\')
                if ($p -match '^[A-Za-z]:$') { return Send-Response $ctx 400 'Pick a folder inside the drive, not the whole drive.' 'text/plain' }
                if ($hit.Count -or @($list | Where-Object { $_.TrimEnd('\') -ieq $p }).Count) { return Send-Response $ctx 400 'This folder is already in the list.' 'text/plain' }
                foreach ($w in $list) {
                    $w2 = $w.TrimEnd('\')
                    if ($p.StartsWith("$w2\", 'OrdinalIgnoreCase')) { return Send-Response $ctx 400 "This folder is inside $w2, which is already in the list." 'text/plain' }
                    if ($w2.StartsWith("$p\", 'OrdinalIgnoreCase')) { return Send-Response $ctx 400 "$w2 is inside this folder. Remove it first, or pick another folder." 'text/plain' }
                }
                $cfg.watchFolders = @($list + $p)
                Save-Config $cfg
                Write-Log "Game folder added: $p"
            }
            'remove' {
                if (-not $hit.Count) { return Send-Response $ctx 404 'Folder not in the list.' 'text/plain' }
                $cfg.watchFolders = @($list | Where-Object { $_ -ne $hit[0] })
                Save-Config $cfg
                Write-Log "Game folder removed: $($hit[0])"
            }
            'open' {
                if (-not $hit.Count -or -not (Test-Path -LiteralPath $hit[0] -PathType Container)) { return Send-Response $ctx 404 'Folder not found.' 'text/plain' }
                Start-Process explorer.exe -ArgumentList "`"$($hit[0])`""
                return Send-Response $ctx 200 (Get-SettingsJson) 'application/json; charset=utf-8'
            }
            default { return Send-Response $ctx 400 'Bad action' 'text/plain' }
        }
        $script:cfg = $cfg
        $script:NextTick = Get-Date   # scan the folders now, so new games show up at once
        return Send-Response $ctx 200 (Get-SettingsJson) 'application/json; charset=utf-8'
    }
    if ($path -eq '/api/browse') {
        if (-not ($script:Browse -and -not $script:Browse.Proc.HasExited)) {
            $out = Join-Path $env:TEMP "ghostplay-pick-$PID.txt"
            Remove-Item $out -ErrorAction SilentlyContinue
            $pickArgs = "-STA -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$(Join-Path $Root 'picker.ps1')`" -Out `"$out`""
            $script:Browse = @{ Proc = (Start-Process powershell.exe -ArgumentList $pickArgs -WindowStyle Hidden -PassThru); Out = $out }
        }
        return Send-Response $ctx 200 '{"state":"open"}' 'application/json'
    }

    $name   = [string]$body.name
    if (-not $script:KnownNames.ContainsKey($name)) { return Send-Response $ctx 404 'Unknown game' 'text/plain' }
    $entry = $(if ($script:Reg.ContainsKey($name)) { $script:Reg[$name] } else { @{} })

    switch ($path) {
        '/api/launch' {
            $exe = $entry.exe
            if ($script:cfg.launchExe -and ($script:cfg.launchExe.PSObject.Properties.Name -contains $name)) {
                $exe = [string]$script:cfg.launchExe.$name
            }
            if (-not $exe -or -not (Test-Path $exe -PathType Leaf)) { return Send-Response $ctx 404 'No exe' 'text/plain' }
            Write-Log "Launch: $name -> $exe"
            Start-Process -FilePath $exe -WorkingDirectory (Split-Path $exe)
            $script:NextTick = (Get-Date).AddSeconds(8)   # check soon, so the page shows "Playing"
            return Send-Response $ctx 200 '{"ok":true}' 'application/json'
        }
        '/api/folder' {
            if (-not $entry.folder -or -not (Test-Path $entry.folder -PathType Container)) { return Send-Response $ctx 404 'No folder' 'text/plain' }
            Start-Process explorer.exe -ArgumentList "`"$($entry.folder)`""
            return Send-Response $ctx 200 '{"ok":true}' 'application/json'
        }
        '/api/set' {
            $u = Get-UserData
            if (-not $u.ContainsKey($name)) { $u[$name] = @{} }
            $props = $body.PSObject.Properties.Name
            if ($props -contains 'status') {
                if ($body.status -and ($Statuses -notcontains $body.status)) { return Send-Response $ctx 400 'Bad status' 'text/plain' }
                $u[$name].status = $body.status
            }
            if ($props -contains 'favorite') { $u[$name].favorite = [bool]$body.favorite }
            if ($props -contains 'hidden')   { $u[$name].hidden   = [bool]$body.hidden }
            Save-UserData $u
            Update-DataJson
            return Send-Response $ctx 200 $script:DataJson 'application/json; charset=utf-8'
        }
    }
    return Send-Response $ctx 404 'Not found' 'text/plain'
}

# --- Start up ---------------------------------------------------------------
Write-Log 'Tracker started'
$script:cfg   = Get-Config
$script:state = @{}
$script:KnownNames = @{}

# Close sessions left open by a shutdown or crash. Use the last time we saw the game.
if (Test-Path $StateFile) {
    try {
        $old = Get-Content $StateFile -Raw | ConvertFrom-Json
        foreach ($p in $old.PSObject.Properties) {
            Add-Session $p.Name ([datetime]$p.Value.Start) ([datetime]$p.Value.LastSeen)
        }
    } catch { Write-Log "Bad state file: $_" }
    Remove-Item $StateFile -ErrorAction SilentlyContinue
}

$Port = 47821
if ($script:cfg.port) { $Port = [int]$script:cfg.port }
$listener = New-Object System.Net.HttpListener
$listener.Prefixes.Add("http://localhost:$Port/")
try { $listener.Start() } catch { Write-Log "Cannot start web server on port ${Port}: $_"; exit 1 }
Write-Log "Dashboard: http://localhost:$Port/"

# --- Main loop: check games every pollSeconds, answer the dashboard in between ---
$script:NextTick = Get-Date
$ctxTask = $listener.GetContextAsync()
while ($true) {
    if ((Get-Date) -ge $script:NextTick) {
        try { Invoke-Tick } catch { Write-Log "Error: $_ (line $($_.InvocationInfo.ScriptLineNumber): $($_.InvocationInfo.Line.Trim()))" }
        $poll = 60
        try { $poll = [math]::Max(5, [int]$script:cfg.pollSeconds) } catch { }
        if ($script:NextTick -le (Get-Date)) { $script:NextTick = (Get-Date).AddSeconds($poll) }
    }
    if ($ctxTask.Wait(500)) {
        $ctx     = $ctxTask.Result
        $ctxTask = $listener.GetContextAsync()
        try { Invoke-Request $ctx }
        catch {
            Write-Log "Web error: $_ (line $($_.InvocationInfo.ScriptLineNumber): $($_.InvocationInfo.Line.Trim()))"
            try { Send-Response $ctx 500 'Error' 'text/plain' } catch { }
        }
    }
}
