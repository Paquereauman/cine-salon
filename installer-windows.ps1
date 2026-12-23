# Installation de Cine Salon pour Windows (PowerShell 5.1, sans droits administrateur).
# Source UTF-8 ; le "e" accentue du nom du raccourci est construit par code pour rester
# compatible avec PowerShell 5.1 meme si le fichier est enregistre sans BOM.
# Hypothese : l'identifiant winget du paquet mpv est mpv-player.mpv.

$ErrorActionPreference = 'Stop'

function Fail([string]$Message) {
    Write-Host $Message -ForegroundColor Red
    exit 1
}

function Find-Mpv {
    $candidates = @(
        (Join-Path $HOME 'scoop\apps\mpv\current\mpv.exe'),
        'C:\Program Files\mpv\mpv.exe',
        'C:\Program Files\MPV Player\mpv.exe'
    )
    if ($env:LOCALAPPDATA) { $candidates += (Join-Path $env:LOCALAPPDATA 'Microsoft\WinGet\Links\mpv.exe') }
    foreach ($path in $candidates) {
        if (Test-Path -LiteralPath $path -PathType Leaf) { return $path }
    }
    $cmd = Get-Command mpv -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($cmd) { return $cmd.Source }
    return $null
}

$mpv = Find-Mpv
if (-not $mpv) {
    if (Get-Command scoop -ErrorAction SilentlyContinue) {
        Write-Host 'mpv est introuvable ; installation avec Scoop...'
        & scoop install mpv
    } elseif (Get-Command winget -ErrorAction SilentlyContinue) {
        Write-Host 'mpv est introuvable ; installation avec winget...'
        & winget install --id mpv-player.mpv -e --accept-source-agreements --accept-package-agreements
    } else {
        Fail 'mpv est introuvable. Installez-le avec Scoop (scoop install mpv) ou winget (winget install --id mpv-player.mpv -e), ou depuis https://mpv.io, puis relancez ce script.'
    }
    # Recharge le PATH depuis le registre au cas ou l'installateur vient de le modifier.
    $env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' + [Environment]::GetEnvironmentVariable('Path', 'User')
    $mpv = Find-Mpv
    if (-not $mpv) { Fail 'mpv a ete installe mais reste introuvable. Fermez puis rouvrez votre session, puis relancez ce script.' }
}

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Fail 'Cargo est introuvable. Installez Rust (toolchain stable MSVC) et les Build Tools Visual Studio, puis relancez ce script.'
}

$targetDir = Join-Path $HOME '.cine-salon\build'
$env:CARGO_TARGET_DIR = $targetDir
Push-Location $PSScriptRoot
try {
    & cargo +stable-x86_64-pc-windows-msvc build --release
    if ($LASTEXITCODE -ne 0) { Fail 'La compilation a echoue.' }
} finally {
    Pop-Location
}

$built = Join-Path $targetDir 'release\cine-salon.exe'
if (-not (Test-Path -LiteralPath $built -PathType Leaf)) {
    Fail "L'executable compile est introuvable : $built"
}

$appDir = Join-Path $HOME '.cine-salon\app'
New-Item -ItemType Directory -Path $appDir -Force | Out-Null
$exe = Join-Path $appDir 'cine-salon.exe'
try {
    Copy-Item -LiteralPath $built -Destination $exe -Force
} catch {
    Fail "Impossible de copier cine-salon.exe (fermez Cine Salon s'il est ouvert), puis relancez ce script."
}

$appName = "Cin$([char]0xE9) Salon"
$wsh = New-Object -ComObject WScript.Shell
$shortcuts = @(
    (Join-Path ([Environment]::GetFolderPath('Desktop')) "$appName.lnk"),
    (Join-Path ([Environment]::GetFolderPath('Programs')) "$appName.lnk")
)
foreach ($lnk in $shortcuts) {
    $dir = Split-Path -Parent $lnk
    if (-not (Test-Path -LiteralPath $dir)) {
        New-Item -ItemType Directory -Path $dir -Force | Out-Null
    }
    $sc = $wsh.CreateShortcut($lnk)
    $sc.TargetPath = $exe
    $sc.WorkingDirectory = $appDir
    $sc.Description = $appName
    $sc.Save()
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($sc)
}
[void][Runtime.InteropServices.Marshal]::ReleaseComObject($wsh)

Write-Host "Cine Salon est installe : $exe"
Write-Host "Raccourcis crees sur le Bureau et dans le menu Demarrer."
