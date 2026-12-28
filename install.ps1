# Installs or upgrades the tuskwright CLI (with the web UI: `tuskwright serve`) from GitHub releases.
#   irm https://raw.githubusercontent.com/codejunction/tuskwright/main/install.ps1 | iex
# Run it again to upgrade. Variables:
#   $env:TUSKWRIGHT_VERSION = 'v0.1.1'  install that release instead of the latest
#   $env:TUSKWRIGHT_INSTALL = 'DIR'     install into DIR (default: where tuskwright already is, else
#                                       %LOCALAPPDATA%\Programs\tuskwright)
#   $env:TUSKWRIGHT_PG_TOOLS = '1'|'0'  download the PostgreSQL client tools when pg_dump is missing, or not (default: ask)
#   $env:TUSKWRIGHT_FORCE = '1'         reinstall when that version is already installed
#   $env:TUSKWRIGHT_RELEASES = 'URL'    download from URL/<version>/ instead of GitHub (a mirror)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$repo = 'codejunction/tuskwright'
# Upgrade in place: the folder of the tuskwright on PATH.
$existing = Get-Command tuskwright.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
$binDir = if ($env:TUSKWRIGHT_INSTALL) { $env:TUSKWRIGHT_INSTALL }
    elseif ($existing) { Split-Path $existing.Source }
    else { Join-Path $env:LOCALAPPDATA 'Programs\tuskwright' }
$exe = Join-Path $binDir 'tuskwright.exe'
$current = ''
if (Test-Path $exe) {
    try { $current = ((& $exe --version) -split ' ')[1] } catch { $current = '' }
}

$tag = if ($env:TUSKWRIGHT_VERSION) { $env:TUSKWRIGHT_VERSION } else {
    try { (Invoke-RestMethod "https://api.github.com/repos/$repo/releases/latest").tag_name }
    catch { throw "Cannot find a Tuskwright release ($($_.Exception.Message)). Releases: https://github.com/$repo/releases" }
}
$want = $tag.TrimStart('v')

if ($current -eq $want -and $env:TUSKWRIGHT_FORCE -ne '1') {
    Write-Host "tuskwright $want is already installed in $binDir (set `$env:TUSKWRIGHT_FORCE = '1' to reinstall)."
} else {
    if ($current) { Write-Host "Upgrading tuskwright $current to $want in $binDir" }
    else { Write-Host "Installing tuskwright $want into $binDir" }
    # One x64 build: Windows on ARM runs it under emulation.
    $asset = 'tuskwright-x86_64-pc-windows-msvc.zip'
    $from = if ($env:TUSKWRIGHT_RELEASES) { $env:TUSKWRIGHT_RELEASES } else { "https://github.com/$repo/releases/download" }
    $url = "$from/$tag/$asset"
    $tmp = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid())
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        $zip = Join-Path $tmp $asset
        try { Invoke-WebRequest -UseBasicParsing $url -OutFile $zip }
        catch { throw "No Tuskwright download at $url ($($_.Exception.Message)). Releases: https://github.com/$repo/releases" }
        $sum = Join-Path $tmp "$asset.sha256"
        Invoke-WebRequest -UseBasicParsing "$url.sha256" -OutFile $sum
        $wantSum = ((Get-Content -Raw $sum).Trim() -split '\s+')[0]
        if ((Get-FileHash -Algorithm SHA256 $zip).Hash -ne $wantSum.ToUpper()) { throw "checksum mismatch for $asset" }

        Expand-Archive -Path $zip -DestinationPath $tmp -Force
        New-Item -ItemType Directory -Force -Path $binDir | Out-Null
        $new = Get-ChildItem $tmp -Recurse -Filter tuskwright.exe | Select-Object -First 1
        # A running tuskwright.exe cannot be overwritten, but it can be renamed out of the way.
        $old = "$exe.old"
        Remove-Item $old -Force -ErrorAction SilentlyContinue
        if (Test-Path $exe) { Move-Item $exe $old -Force }
        Copy-Item $new.FullName $exe -Force
        Remove-Item $old -Force -ErrorAction SilentlyContinue
    } finally {
        Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
    }
    Write-Host "Installed $(& $exe --version) to $exe"
}

# `tw`, the short name: a hard link next to it, unless that is another program's name.
function Test-Ours($path) {
    if (-not $path) { return $false }
    try { return "$(& $path --version 2>$null)" -like 'tuskwright *' } catch { return $false }
}
$short = Join-Path $binDir 'tw.exe'
$serve = "'tuskwright serve'"
$taken = if (Test-Path $short) { $short }
    else { Get-Command tw -ErrorAction SilentlyContinue | Select-Object -First 1 | ForEach-Object { if ($_.Source) { $_.Source } else { "the $($_.CommandType) $($_.Name)" } } }
if ($taken -and -not (Test-Ours $taken)) {
    Write-Host "Note: 'tw' is another program here ($taken), so use 'tuskwright'."
} else {
    # The old one can be running: out of the way, like tuskwright.exe above.
    Remove-Item "$short.old" -Force -ErrorAction SilentlyContinue
    if (Test-Path $short) { Move-Item $short "$short.old" -Force }
    try { New-Item -ItemType HardLink -Path $short -Target $exe | Out-Null }
    catch { Copy-Item $exe $short -Force }
    Remove-Item "$short.old" -Force -ErrorAction SilentlyContinue
    $serve = "'tuskwright serve' (or 'tw serve')"
}

$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if (($userPath -split ';') -notcontains $binDir -and ($env:Path -split ';') -notcontains $binDir) {
    [Environment]::SetEnvironmentVariable('Path', (@($userPath, $binDir) | Where-Object { $_ }) -join ';', 'User')
    $env:Path = "$env:Path;$binDir"
    Write-Host "Added $binDir to your user PATH (open a new terminal to pick it up)."
}

# Reading live databases needs pg_dump: offer Tuskwright's own copy of the client tools.
& $exe pg-tools *> $null
if ($LASTEXITCODE -ne 0) {
    $choice = $env:TUSKWRIGHT_PG_TOOLS
    if (-not $choice) {
        $choice = '0'
        if ([Environment]::UserInteractive -and -not [Console]::IsInputRedirected) {
            Write-Host 'Reading live databases needs pg_dump, which is not installed.'
            $answer = Read-Host 'Download the PostgreSQL client tools (pg_dump, psql, pg_restore; about 50 MB) for Tuskwright? [Y/n]'
            if ($answer -notmatch '^[nN]') { $choice = '1' }
        }
    }
    if ($choice -eq '1') { & $exe pg-tools --install }
    else { Write-Host "Note: reading live databases needs pg_dump. Install the PostgreSQL client tools, or run 'tuskwright pg-tools --install'." }
}
Write-Host "Run $serve to open the UI in your browser."
