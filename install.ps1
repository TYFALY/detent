# Installs the latest detent release for Windows (x64).
#
#   powershell -ExecutionPolicy Bypass -c "irm https://raw.githubusercontent.com/TYFALY/detent/main/install.ps1 | iex"
#
# Environment:
#   DETENT_INSTALL_DIR   where to put detent.exe (default %LOCALAPPDATA%\detent\bin)
#   DETENT_VERSION       a tag such as v0.2.0 (default: the latest release)
#   DETENT_INSTALL_FFMPEG 1 installs FFmpeg with winget without asking, 0 never asks
#   DETENT_GPU           auto (default): the NVIDIA build when the driver and the
#                        CUDA 12 runtime are installed; cuda; cpu

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$repo = 'TYFALY/detent'
$dir = if ($env:DETENT_INSTALL_DIR) { $env:DETENT_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'detent\bin' }

if (-not [Environment]::Is64BitOperatingSystem) {
    throw 'detent ships 64-bit Windows binaries only; build from source (see the README).'
}
# The OS architecture, also when this PowerShell runs as x64 under emulation.
$arch = try {
    [string][System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture
} catch {
    if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
}
$arm = $arch -match '^(Arm64|ARM64)$'

$base = if ($env:DETENT_VERSION) {
    "https://github.com/$repo/releases/download/$($env:DETENT_VERSION)"
} else {
    "https://github.com/$repo/releases/latest/download"
}

$gpu = if ($env:DETENT_GPU) { $env:DETENT_GPU.ToLowerInvariant() } else { 'auto' }
if ($gpu -notin @('auto', 'cuda', 'cpu')) { throw "DETENT_GPU must be auto, cuda or cpu (got $gpu)" }
$wantCuda = $false
if (-not $arm) {
    if ($gpu -eq 'cuda') { $wantCuda = $true }
    elseif ($gpu -eq 'auto' -and (Get-Command nvidia-smi -ErrorAction SilentlyContinue)) {
        # The CUDA 12 runtime: cuBLAS on PATH or in the toolkit folder.
        $dirs = @($env:Path -split ';') + @($(if ($env:CUDA_PATH) { Join-Path $env:CUDA_PATH 'bin' }))
        $cublas = $dirs | Where-Object { $_ -and (Test-Path -LiteralPath (Join-Path $_ 'cublas64_12.dll')) } | Select-Object -First 1
        if ($cublas) { $wantCuda = $true }
    }
}

# The archives to try, best first. An ARM64 machine falls back to the x64
# build, which Windows 11 runs under emulation.
$names = @()
if ($arm) { $names += 'detent-aarch64-pc-windows-msvc' }
if ($wantCuda) { $names += 'detent-x86_64-pc-windows-msvc-cuda' }
$names += 'detent-x86_64-pc-windows-msvc'

$tmp = Join-Path ([IO.Path]::GetTempPath()) ("detent-" + [Guid]::NewGuid())
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    $installed = $false
    foreach ($name in $names) {
        Write-Host "downloading $name.zip"
        $zip = Join-Path $tmp "$name.zip"
        try {
            Invoke-WebRequest -UseBasicParsing -Uri "$base/$name.zip" -OutFile $zip
            $sum = (Invoke-WebRequest -UseBasicParsing -Uri "$base/$name.zip.sha256").Content
        } catch {
            Write-Host "  not available ($($_.Exception.Message))"
            continue
        }
        if ($sum -is [byte[]]) { $sum = [Text.Encoding]::ASCII.GetString($sum) }
        $expected = ($sum -split '\s+')[0].ToLowerInvariant()
        $actual = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLowerInvariant()
        if ($expected -ne $actual) { throw "checksum mismatch for $name.zip (expected $expected, got $actual)" }
        Expand-Archive -Path $zip -DestinationPath $tmp -Force
        $exe = Join-Path $tmp "$name\detent.exe"
        if ($name -like '*-cuda') {
            $ok = try { & $exe --version *> $null; $LASTEXITCODE -eq 0 } catch { $false }
            if (-not $ok) {
                Write-Host '  the NVIDIA build does not start here (it needs the CUDA 12 runtime: cudart and cuBLAS)'
                continue
            }
            Write-Host 'using the NVIDIA build: speech recognition runs on the GPU'
        }
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        Copy-Item -Force $exe (Join-Path $dir 'detent.exe')
        Write-Host "installed $dir\detent.exe"
        $installed = $true
        break
    }
    if (-not $installed) { throw "download failed from $base" }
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
