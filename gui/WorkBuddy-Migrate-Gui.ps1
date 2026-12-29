# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 BA8BCW
# WorkBuddy Login Migration Tool - PowerShell GUI wrapper

Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
[System.Windows.Forms.Application]::EnableVisualStyles()

$script:BackupDir = Join-Path (Split-Path $PSScriptRoot -Parent) "workbuddy-login-backup"
if (-not (Test-Path $script:BackupDir)) {
    # When the GUI is distributed next to the exe, backup lives beside the GUI.
    $candidate = Join-Path $PSScriptRoot "workbuddy-login-backup"
    if (Test-Path $candidate) { $script:BackupDir = $candidate }
}

function Find-MigrateExe {
    $candidates = @(
        (Join-Path $PSScriptRoot "workbuddy-migrate.exe"),
        (Join-Path (Split-Path $PSScriptRoot -Parent) "target\release\workbuddy-migrate.exe"),
        (Join-Path (Split-Path $PSScriptRoot -Parent) "workbuddy-migrate.exe")
    )
    foreach ($c in $candidates) {
        if (Test-Path $c) { return $c }
    }
    return $null
}

$script:Exe = Find-MigrateExe

$form = New-Object System.Windows.Forms.Form
$form.Text = "WorkBuddy Login Migration Tool"
$form.Size = New-Object System.Drawing.Size(820, 640)
$form.StartPosition = "CenterScreen"
$form.Font = New-Object System.Drawing.Font("Segoe UI", 9)

$lblExe = New-Object System.Windows.Forms.Label
$lblExe.Location = New-Object System.Drawing.Point(12, 10)
$lblExe.Size = New-Object System.Drawing.Size(780, 20)
$lblExe.Text = if ($script:Exe) { "Engine: $script:Exe" } else { "Engine not found. Build with: cargo build --release" }
$form.Controls.Add($lblExe)

$lblBackup = New-Object System.Windows.Forms.Label
$lblBackup.Location = New-Object System.Drawing.Point(12, 32)
$lblBackup.Size = New-Object System.Drawing.Size(780, 20)
$lblBackup.Text = "Backup dir: $script:BackupDir"
$form.Controls.Add($lblBackup)

$lblKey = New-Object System.Windows.Forms.Label
$lblKey.Location = New-Object System.Drawing.Point(12, 62)
$lblKey.Size = New-Object System.Drawing.Size(340, 20)
$lblKey.Text = "At-rest key (optional, for Verify/Decrypt):"
$form.Controls.Add($lblKey)

$txtKey = New-Object System.Windows.Forms.TextBox
$txtKey.Location = New-Object System.Drawing.Point(360, 58)
$txtKey.Size = New-Object System.Drawing.Size(430, 24)
$txtKey.UseSystemPasswordChar = $true
$txtKey.Text = $env:WORKBUDDY_AT_REST_KEY
$form.Controls.Add($txtKey)

$btnPanel = New-Object System.Windows.Forms.FlowLayoutPanel
$btnPanel.Location = New-Object System.Drawing.Point(12, 92)
$btnPanel.Size = New-Object System.Drawing.Size(780, 160)

function New-Btn($text, $width) {
    $b = New-Object System.Windows.Forms.Button
    $b.Text = $text
    $b.Size = New-Object System.Drawing.Size($width, 34)
    $b.Margin = New-Object System.Windows.Forms.Padding(4)
    return $b
}

$btnExport = New-Btn "1. Export current login" 220
$btnInstallWb = New-Btn "2. Install into WorkBuddy" 220
$btnInstallAi = New-Btn "3. Install into WorkBuddy AI" 220
$btnInstallCustom = New-Btn "4. Install into custom dir..." 220
$btnVerify = New-Btn "5. Verify backup structure" 220
$btnVerifyKey = New-Btn "6. Verify + decrypt (needs key)" 220
$btnDecrypt = New-Btn "7. Decrypt to JSON file..." 220
$btnRestore = New-Btn "8. Restore WorkBuddy .bak" 220
$btnOpen = New-Btn "Open backup folder" 220
$btnClear = New-Btn "Clear log" 220

$btnPanel.Controls.AddRange(@($btnExport, $btnInstallWb, $btnInstallAi, $btnInstallCustom, $btnVerify, $btnVerifyKey, $btnDecrypt, $btnRestore, $btnOpen, $btnClear))
$form.Controls.Add($btnPanel)

$txtLog = New-Object System.Windows.Forms.TextBox
$txtLog.Location = New-Object System.Drawing.Point(12, 260)
$txtLog.Size = New-Object System.Drawing.Size(780, 330)
$txtLog.Multiline = $true
$txtLog.ScrollBars = "Vertical"
$txtLog.ReadOnly = $true
$txtLog.Font = New-Object System.Drawing.Font("Consolas", 9)
$form.Controls.Add($txtLog)

function Write-Log($text) {
    $stamp = Get-Date -Format "HH:mm:ss"
    $txtLog.AppendText("[$stamp] $text`r`n")
}

function Run-Engine {
    param([string[]]$Arguments, [string]$Title)
    if (-not $script:Exe) {
        [System.Windows.Forms.MessageBox]::Show("workbuddy-migrate.exe not found.`nBuild with: cargo build --release", $Title, "OK", "Warning") | Out-Null
        return
    }
    Write-Log "> $Title"
    Write-Log ("  " + $script:Exe + " " + ($Arguments -join " "))
    try {
        $psi = New-Object System.Diagnostics.ProcessStartInfo
        $psi.FileName = $script:Exe
        $psi.Arguments = ($Arguments | ForEach-Object {
            if ($_ -match '\s') { '"' + ($_ -replace '"', '\"') + '"' } else { $_ }
        }) -join " "
        $psi.UseShellExecute = $false
        $psi.RedirectStandardOutput = $true
        $psi.RedirectStandardError = $true
        $psi.CreateNoWindow = $true
        $key = $txtKey.Text.Trim()
        if ($key) { $psi.EnvironmentVariables["WORKBUDDY_AT_REST_KEY"] = $key }
        $p = New-Object System.Diagnostics.Process
        $p.StartInfo = $psi
        [void]$p.Start()
        $out = $p.StandardOutput.ReadToEnd()
        $err = $p.StandardError.ReadToEnd()
        $p.WaitForExit()
        if ($out.Trim()) { Write-Log $out.Trim() }
        if ($err.Trim()) { Write-Log $err.Trim() }
        if ($p.ExitCode -eq 0) {
            Write-Log "[DONE] $Title (exit 0)"
            return $true
        } else {
            Write-Log "[FAILED] $Title (exit $($p.ExitCode))"
            return $false
        }
    } catch {
        Write-Log "[ERROR] $($_.Exception.Message)"
        return $false
    }
}

$btnExport.Add_Click({
    $ok = Run-Engine -Arguments @("export", "--out", $script:BackupDir) -Title "Export login"
    if ($ok) {
        [System.Windows.Forms.MessageBox]::Show("Export succeeded.`n$($script:BackupDir)", "Export", "OK", "Information") | Out-Null
    }
})

$btnInstallWb.Add_Click({
    $ok = Run-Engine -Arguments @("install", $script:BackupDir) -Title "Install into WorkBuddy"
    if ($ok) {
        [System.Windows.Forms.MessageBox]::Show("Installed into WorkBuddy.`nWorkBuddy should start automatically.", "Install", "OK", "Information") | Out-Null
    }
})

$btnInstallAi.Add_Click({
    $ok = Run-Engine -Arguments @("install", $script:BackupDir, "--kind", "workbuddy-ai") -Title "Install into WorkBuddy AI"
    if ($ok) {
        [System.Windows.Forms.MessageBox]::Show("Installed into WorkBuddy AI.", "Install", "OK", "Information") | Out-Null
    }
})

$btnInstallCustom.Add_Click({
    $dlg = New-Object System.Windows.Forms.FolderBrowserDialog
    $dlg.Description = "Select target WorkBuddy config folder (the folder that contains auth)"
    if ($dlg.ShowDialog() -eq "OK") {
        $ok = Run-Engine -Arguments @("install", $script:BackupDir, "--target-dir", $dlg.SelectedPath, "--kind", "custom", "--no-launch") -Title "Install into custom dir"
        if ($ok) {
            [System.Windows.Forms.MessageBox]::Show("Installed into:`n$($dlg.SelectedPath)`nStart target WorkBuddy manually.", "Install", "OK", "Information") | Out-Null
        }
    }
})

$btnVerify.Add_Click({
    Run-Engine -Arguments @("verify", $script:BackupDir) -Title "Verify backup"
})

$btnVerifyKey.Add_Click({
    Run-Engine -Arguments @("verify", $script:BackupDir) -Title "Verify + decrypt"
})

$btnDecrypt.Add_Click({
    $dlg = New-Object System.Windows.Forms.SaveFileDialog
    $dlg.FileName = "workbuddy-decrypted.json"
    $dlg.Filter = "JSON files (*.json)|*.json|All files (*.*)|*.*"
    if ($dlg.ShowDialog() -eq "OK") {
        [System.Windows.Forms.MessageBox]::Show("Decrypted output contains plaintext login tokens.`nStore it securely and delete it after use.", "Security warning", "OK", "Warning") | Out-Null
        $ok = Run-Engine -Arguments @("decrypt", $script:BackupDir, "--out", $dlg.FileName) -Title "Decrypt auth"
        if ($ok) {
            [System.Windows.Forms.MessageBox]::Show("Decrypted JSON written to:`n$($dlg.FileName)", "Decrypt", "OK", "Information") | Out-Null
        }
    }
})

$btnRestore.Add_Click({
    $ans = [System.Windows.Forms.MessageBox]::Show("Restore WorkBuddy from workbuddy-desktop.info.bak?", "Restore", "YesNo", "Question")
    if ($ans -eq "Yes") {
        Run-Engine -Arguments @("restore") -Title "Restore WorkBuddy .bak"
    }
})

$btnOpen.Add_Click({
    if (Test-Path $script:BackupDir) {
        Start-Process explorer.exe $script:BackupDir
    } else {
        [System.Windows.Forms.MessageBox]::Show("Backup folder does not exist yet.", "Open folder", "OK", "Information") | Out-Null
    }
})

$btnClear.Add_Click({ $txtLog.Clear() })

Write-Log "WorkBuddy Login Migration Tool GUI ready."
if (-not $script:Exe) {
    Write-Log "Engine not found. Run: cargo build --release"
}

[void]$form.ShowDialog()
