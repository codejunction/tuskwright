# Installs the tuskwright CLI (with the web UI: `tuskwright serve`) from the latest GitHub release.
#   irm https://raw.githubusercontent.com/codejunction/tuskwright/main/install.ps1 | iex
# $env:TUSKWRIGHT_VERSION = 'v0.1.0' picks a release; $env:TUSKWRIGHT_INSTALL picks the folder.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$repo = 'codejunction/tuskwright'
$binDir = if ($env:TUSKWRIGHT_INSTALL) { $env:TUSKWRIGHT_INSTALL } else { Join-Path $env:LOCALAPPDATA 'Programs\tuskwright' }
# One x64 build: Windows on ARM runs it under emulation.
$asset = 'tuskwright-x86_64-pc-windows-msvc.zip'
$url = if ($env:TUSKWRIGHT_VERSION) {
    "https://github.com/$repo/releases/download/$($env:TUSKWRIGHT_VERSION)/$asset"
} else {
    "https://github.com/$repo/releases/latest/download/$asset"
}

$tmp = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid())
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    Write-Host "Downloading $url"
    $zip = Join-Path $tmp $asset
    try { Invoke-WebRequest -UseBasicParsing $url -OutFile $zip }
    catch { throw "No Tuskwright download at $url ($($_.Exception.Message)). Releases: https://github.com/$repo/releases" }
    $sum = Join-Path $tmp "$asset.sha256"
    Invoke-WebRequest -UseBasicParsing "$url.sha256" -OutFile $sum
    $want = ((Get-Content -Raw $sum).Trim() -split '\s+')[0]
    if ((Get-FileHash -Algorithm SHA256 $zip).Hash -ne $want.ToUpper()) { throw "checksum mismatch for $asset" }

    Expand-Archive -Path $zip -DestinationPath $tmp -Force
    New-Item -ItemType Directory -Force -Path $binDir | Out-Null
    $exe = Get-ChildItem $tmp -Recurse -Filter tuskwright.exe | Select-Object -First 1
    Copy-Item $exe.FullName (Join-Path $binDir 'tuskwright.exe') -Force
} finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}

$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if (($userPath -split ';') -notcontains $binDir) {
    [Environment]::SetEnvironmentVariable('Path', (@($userPath, $binDir) | Where-Object { $_ }) -join ';', 'User')
    $env:Path = "$env:Path;$binDir"
    Write-Host "Added $binDir to your user PATH (open a new terminal to pick it up)."
}
Write-Host "Installed $(& (Join-Path $binDir 'tuskwright.exe') --version) to $binDir"
if (-not (Get-Command pg_dump -ErrorAction SilentlyContinue)) {
    Write-Host 'Note: reading live databases needs pg_dump (the PostgreSQL client tools) on PATH.'
}
Write-Host "Run 'tuskwright serve' to open the UI in your browser."
