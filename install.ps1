# Installs the latest detent release for Windows (x64).
#
#   powershell -ExecutionPolicy Bypass -c "irm https://raw.githubusercontent.com/TYFALY/detent/main/install.ps1 | iex"
#
# Environment:
#   DETENT_INSTALL_DIR   where to put detent.exe (default %LOCALAPPDATA%\detent\bin)
#   DETENT_VERSION       a tag such as v0.2.0 (default: the latest release)
#   DETENT_INSTALL_FFMPEG 1 installs FFmpeg with winget without asking, 0 never asks

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$repo = 'TYFALY/detent'
$dir = if ($env:DETENT_INSTALL_DIR) { $env:DETENT_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'detent\bin' }

if ([Environment]::Is64BitOperatingSystem -eq $false -or $env:PROCESSOR_ARCHITECTURE -eq 'ARM64') {
    throw 'detent ships a prebuilt binary for x64 Windows only; build from source (see the README).'
}

$base = if ($env:DETENT_VERSION) {
    "https://github.com/$repo/releases/download/$($env:DETENT_VERSION)"
} else {
    "https://github.com/$repo/releases/latest/download"
}
$name = 'detent-x86_64-pc-windows-msvc'

$tmp = Join-Path ([IO.Path]::GetTempPath()) ("detent-" + [Guid]::NewGuid())
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    Write-Host "downloading $name.zip"
    $zip = Join-Path $tmp "$name.zip"
    Invoke-WebRequest -UseBasicParsing -Uri "$base/$name.zip" -OutFile $zip
    $sum = (Invoke-WebRequest -UseBasicParsing -Uri "$base/$name.zip.sha256").Content
    if ($sum -is [byte[]]) { $sum = [Text.Encoding]::ASCII.GetString($sum) }
    $expected = ($sum -split '\s+')[0].ToLowerInvariant()
    $actual = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLowerInvariant()
    if ($expected -ne $actual) { throw "checksum mismatch (expected $expected, got $actual)" }

    Expand-Archive -Path $zip -DestinationPath $tmp -Force
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    Copy-Item -Force (Join-Path $tmp "$name\detent.exe") (Join-Path $dir 'detent.exe')
    Write-Host "installed $dir\detent.exe"
} finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}

$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if (-not (($userPath -split ';') -contains $dir)) {
    [Environment]::SetEnvironmentVariable('Path', ($userPath.TrimEnd(';') + ';' + $dir).TrimStart(';'), 'User')
    Write-Host "added $dir to your PATH (open a new terminal to use it)"
}

if (-not (Get-Command ffmpeg -ErrorAction SilentlyContinue)) {
    $winget = Get-Command winget -ErrorAction SilentlyContinue
    $answer = $env:DETENT_INSTALL_FFMPEG
    if (-not $answer -and $winget -and [Environment]::UserInteractive) {
        try {
            $reply = Read-Host 'detent needs FFmpeg. Install it now with "winget install Gyan.FFmpeg"? [y/N]'
            $answer = if ($reply -match '^[yY]') { '1' } else { '0' }
        } catch { $answer = '0' }
    }
    if ($answer -eq '1' -and $winget) {
        winget install --id Gyan.FFmpeg -e --accept-source-agreements --accept-package-agreements
        Write-Host 'FFmpeg installed (open a new terminal so it is on PATH)'
    } else {
        Write-Host 'detent needs FFmpeg:  winget install Gyan.FFmpeg'
    }
}

Write-Host ''
Write-Host 'next:'
Write-Host '  detent doctor                     # check this machine'
Write-Host '  claude mcp add detent -- detent mcp   # use it from Claude Code'
