# SPDX-License-Identifier: GPL-3.0-or-later
# Build release artifacts and publish them to GitHub Releases using gh CLI.

param(
    [Parameter(Mandatory = $true)]
    [string]$Tag,
    [string]$Title = "",
    [string]$Notes = ""
)

$ErrorActionPreference = "Stop"
$Root = Split-Path $PSScriptRoot -Parent
if (-not $Title) { $Title = "WorkBuddy Login Migration $Tag" }
if (-not $Notes) { $Notes = "Release $Tag" }

Push-Location $Root
try {
    & (Join-Path $PSScriptRoot "build-release.ps1")
    if ($LASTEXITCODE -ne 0) { throw "build-release failed" }

    $zip = Join-Path $Root "workbuddy-login-migration-win-x64.zip"
    $sums = Join-Path $Root "dist\SHA256SUMS.txt"
    if (-not (Test-Path $zip)) { throw "missing artifact: $zip" }
    if (-not (Test-Path $sums)) { throw "missing artifact: $sums" }

    function Invoke-Gh {
        param([string[]]$GhArgs)
        $prev = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        try {
            $output = & gh @GhArgs 2>&1
            $code = $LASTEXITCODE
        }
        finally {
            $ErrorActionPreference = $prev
        }
        foreach ($line in $output) { Write-Host $line }
        return $code
    }

    $code = Invoke-Gh @("auth", "status")
    if ($code -ne 0) { throw "gh is not logged in. Run: gh auth login" }

    $prev = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        & gh release view $Tag *> $null
        $exists = ($LASTEXITCODE -eq 0)
    }
    finally {
        $ErrorActionPreference = $prev
    }

    if ($exists) {
        Write-Host "Release $Tag already exists, uploading assets with --clobber..."
        $code = Invoke-Gh @("release", "upload", $Tag, $zip, $sums, "--clobber")
        if ($code -ne 0) { throw "gh release upload failed (exit $code)" }
    }
    else {
        Write-Host "Creating release $Tag ..."
        $code = Invoke-Gh @("release", "create", $Tag, $zip, $sums, "--title", $Title, "--notes", $Notes)
        if ($code -ne 0) { throw "gh release create failed (exit $code)" }
    }

    Write-Host "[OK] Published release $Tag"
}
finally {
    Pop-Location
}
