# SPDX-License-Identifier: GPL-3.0-or-later
# Build release binary and package dist folder.

param(
    [switch]$SkipTests
)

$ErrorActionPreference = "Stop"
$Root = Split-Path $PSScriptRoot -Parent
Push-Location $Root
try {
    function Invoke-Cargo {
        param([string[]]$CargoArgs)
        $prev = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        try {
            & cargo @CargoArgs 2>&1 | ForEach-Object { Write-Host $_ }
            return $LASTEXITCODE
        }
        finally {
            $ErrorActionPreference = $prev
        }
    }

    Write-Host "[1/4] Running tests..."
    if (-not $SkipTests) {
        $code = Invoke-Cargo @("test")
        if ($code -ne 0) { throw "cargo test failed (exit $code)" }
    }

    Write-Host "[2/4] Building release binary..."
    $code = Invoke-Cargo @("build", "--release")
    if ($code -ne 0) { throw "cargo build --release failed (exit $code)" }

    Write-Host "[3/4] Preparing dist folder..."
    $Dist = Join-Path $Root "dist"
    if (Test-Path $Dist) { Remove-Item $Dist -Recurse -Force }
    New-Item -ItemType Directory -Path $Dist | Out-Null

    Copy-Item (Join-Path $Root "target\release\workbuddy-migrate.exe") $Dist
    Copy-Item (Join-Path $Root "migrate-workbuddy-login.bat") $Dist
    Copy-Item (Join-Path $Root "WorkBuddy-Migrate-Gui.ps1") $Dist -ErrorAction SilentlyContinue
    $Gui = Join-Path $Root "gui\WorkBuddy-Migrate-Gui.ps1"
    if (Test-Path $Gui) {
        Copy-Item $Gui (Join-Path $Dist "WorkBuddy-Migrate-Gui.ps1")
    }
    Copy-Item (Join-Path $Root "README.md") $Dist
    Copy-Item (Join-Path $Root "LICENSE") $Dist

    Write-Host "[4/4] Creating checksums and zip..."
    $exe = Join-Path $Dist "workbuddy-migrate.exe"
    $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $exe).Hash.ToLowerInvariant()
    "$hash  workbuddy-migrate.exe" | Set-Content -Encoding ASCII (Join-Path $Dist "SHA256SUMS.txt")

    $zip = Join-Path $Root "workbuddy-login-migration-win-x64.zip"
    if (Test-Path $zip) { Remove-Item $zip -Force }
    Compress-Archive -Path (Join-Path $Dist "*") -DestinationPath $zip

    Write-Host "[OK] Release artifacts:"
    Write-Host "     $Dist"
    Write-Host "     $zip"
    Write-Host "     SHA256: $hash"
}
finally {
    Pop-Location
}
