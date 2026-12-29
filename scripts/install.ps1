# SPDX-License-Identifier: GPL-3.0-or-later
# Build (optional) and install tool to LocalAppData, then add to user PATH.

param(
    [switch]$Build
)

$ErrorActionPreference = "Stop"
$Root = Split-Path $PSScriptRoot -Parent
$InstallDir = Join-Path $env:LOCALAPPDATA "Programs\WorkBuddy-Login-Migrate"

$exeSource = Join-Path $Root "target\release\workbuddy-migrate.exe"
if ($Build -or -not (Test-Path $exeSource)) {
    Write-Host "[1/3] Building release binary..."
    Push-Location $Root
    $prev = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        & cargo build --release 2>&1 | ForEach-Object { Write-Host $_ }
        $code = $LASTEXITCODE
    }
    finally {
        $ErrorActionPreference = $prev
        Pop-Location
    }
    if ($code -ne 0) { throw "cargo build --release failed (exit $code)" }
}

Write-Host "[2/3] Installing to $InstallDir ..."
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
Copy-Item -Force $exeSource (Join-Path $InstallDir "workbuddy-migrate.exe")
$guiExe = Join-Path $Root "target\release\workbuddy-gui.exe"
if (Test-Path $guiExe) { Copy-Item -Force $guiExe (Join-Path $InstallDir "workbuddy-gui.exe") }
Copy-Item -Force (Join-Path $Root "migrate-workbuddy-login.bat") $InstallDir
$Gui = Join-Path $Root "gui\WorkBuddy-Migrate-Gui.ps1"
if (Test-Path $Gui) { Copy-Item -Force $Gui $InstallDir }
Copy-Item -Force (Join-Path $Root "README.md") $InstallDir
Copy-Item -Force (Join-Path $Root "LICENSE") $InstallDir

Copy-Item -Force (Join-Path $Root "start-gui.cmd") $InstallDir
$launcher = Join-Path $InstallDir "start-gui.cmd"

Write-Host "[3/3] Adding install directory to user PATH..."
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
if ([string]::IsNullOrWhiteSpace($userPath)) { $userPath = "" }
$parts = $userPath -split ";" | Where-Object { $_ -and $_.Trim() -ne "" }
if ($parts -notcontains $InstallDir) {
    $newPath = if ($userPath.Trim()) { $userPath.TrimEnd(";") + ";" + $InstallDir } else { $InstallDir }
    [Environment]::SetEnvironmentVariable("Path", $newPath, "User")
    Write-Host "     PATH updated. Reopen terminal to use 'workbuddy-migrate'."
}
else {
    Write-Host "     Already in PATH."
}

Write-Host "[OK] Installed:"
Write-Host "     $InstallDir\workbuddy-migrate.exe"
Write-Host "     $launcher"
