# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 BA8BCW
# WorkBuddy 登录凭据迁移工具 - PowerShell 图形界面
#
# 运行方式：
#   powershell -NoProfile -ExecutionPolicy Bypass -File gui\WorkBuddy-Migrate-Gui.ps1
# 或双击项目根目录下的 start-gui.cmd

param(
    [switch]$SelfTest
)

Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
[System.Windows.Forms.Application]::EnableVisualStyles()

$script:ScriptDir = $PSScriptRoot
$script:RootDir = Split-Path $PSScriptRoot -Parent

function Find-ProjectFile {
    param([string]$RelativePath)
    $candidates = @(
        (Join-Path $script:ScriptDir $RelativePath),
        (Join-Path $script:RootDir $RelativePath)
    )
    foreach ($c in $candidates) {
        if (Test-Path -LiteralPath $c) { return $c }
    }
    return $null
}

$script:Exe = @(
    (Join-Path $script:ScriptDir "workbuddy-migrate.exe"),
    (Join-Path $script:RootDir "target\release\workbuddy-migrate.exe"),
    (Join-Path $script:RootDir "workbuddy-migrate.exe")
) | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1

$script:Bat = Find-ProjectFile "migrate-workbuddy-login.bat"

$backupCandidate = Join-Path $script:RootDir "workbuddy-login-backup"
if (Test-Path -LiteralPath (Join-Path $script:ScriptDir "workbuddy-login-backup")) {
    $backupCandidate = Join-Path $script:ScriptDir "workbuddy-login-backup"
}
$script:BackupDir = $backupCandidate
$script:BackupAuth = Join-Path $script:BackupDir "auth\workbuddy-desktop.info"

# ============================================================
# 创建窗口
# ============================================================
$form = New-Object System.Windows.Forms.Form
$form.Text = "WorkBuddy 登录凭据迁移工具"
$form.Size = New-Object System.Drawing.Size(880, 680)
$form.StartPosition = "CenterScreen"
$form.FormBorderStyle = "FixedSingle"
$form.MaximizeBox = $false
$form.Font = New-Object System.Drawing.Font("Microsoft YaHei UI", 9)

$lblTitle = New-Object System.Windows.Forms.Label
$lblTitle.Text = "WorkBuddy 登录凭据迁移工具"
$lblTitle.Font = New-Object System.Drawing.Font("Microsoft YaHei UI", 14, [System.Drawing.FontStyle]::Bold)
$lblTitle.Location = New-Object System.Drawing.Point(14, 10)
$lblTitle.Size = New-Object System.Drawing.Size(840, 32)
$form.Controls.Add($lblTitle)

$lblExe = New-Object System.Windows.Forms.Label
$lblExe.Location = New-Object System.Drawing.Point(16, 46)
$lblExe.Size = New-Object System.Drawing.Size(840, 20)
$lblExe.Text = if ($script:Exe) {
    "引擎: 已找到（$script:Exe）"
} elseif ($script:Bat) {
    "引擎: 仅批处理脚本可用（校验/解密/恢复功能需要构建 workbuddy-migrate.exe）"
} else {
    "引擎: 未找到，请先执行 cargo build --release"
}
$form.Controls.Add($lblExe)

$lblBackup = New-Object System.Windows.Forms.Label
$lblBackup.Location = New-Object System.Drawing.Point(16, 68)
$lblBackup.Size = New-Object System.Drawing.Size(840, 20)
$lblBackup.Text = "备份目录: $($script:BackupDir)"
$form.Controls.Add($lblBackup)

$lblStatus = New-Object System.Windows.Forms.Label
$lblStatus.Location = New-Object System.Drawing.Point(16, 90)
$lblStatus.Size = New-Object System.Drawing.Size(840, 20)
$form.Controls.Add($lblStatus)

$lblKey = New-Object System.Windows.Forms.Label
$lblKey.Text = "加密密钥（校验/解密时可选）:"
$lblKey.Location = New-Object System.Drawing.Point(16, 122)
$lblKey.Size = New-Object System.Drawing.Size(200, 22)
$form.Controls.Add($lblKey)

$txtKey = New-Object System.Windows.Forms.TextBox
$txtKey.Location = New-Object System.Drawing.Point(220, 118)
$txtKey.Size = New-Object System.Drawing.Size(540, 26)
$txtKey.UseSystemPasswordChar = $true
$txtKey.Text = $env:WORKBUDDY_AT_REST_KEY
$form.Controls.Add($txtKey)

$chkShowKey = New-Object System.Windows.Forms.CheckBox
$chkShowKey.Text = "显示"
$chkShowKey.Location = New-Object System.Drawing.Point(770, 120)
$chkShowKey.Size = New-Object System.Drawing.Size(70, 22)
$chkShowKey.Add_CheckedChanged({ $txtKey.UseSystemPasswordChar = -not $chkShowKey.Checked })
$form.Controls.Add($chkShowKey)

# ============================================================
# 按钮区
# ============================================================
$panelButtons = New-Object System.Windows.Forms.FlowLayoutPanel
$panelButtons.Location = New-Object System.Drawing.Point(14, 156)
$panelButtons.Size = New-Object System.Drawing.Size(840, 146)
$panelButtons.WrapContents = $true
$form.Controls.Add($panelButtons)

function New-ActionButton {
    param([string]$Text)
    $b = New-Object System.Windows.Forms.Button
    $b.Text = $Text
    $b.Size = New-Object System.Drawing.Size(202, 34)
    $b.Margin = New-Object System.Windows.Forms.Padding(3)
    return $b
}

$btnExport = New-ActionButton "1. 导出本机登录状态"
$btnInstallWb = New-ActionButton "2. 导入到 WorkBuddy"
$btnInstallAi = New-ActionButton "3. 导入到 WorkBuddy AI"
$btnInstallCustom = New-ActionButton "4. 导入到自定义目录..."
$btnVerify = New-ActionButton "5. 校验备份结构"
$btnVerifyKey = New-ActionButton "6. 校验并解密（需要密钥）"
$btnDecrypt = New-ActionButton "7. 解密到 JSON 文件..."
$btnRestore = New-ActionButton "8. 恢复 WorkBuddy 备份(.bak)"
$btnOpen = New-ActionButton "打开备份文件夹"
$btnClear = New-ActionButton "清空日志"

$panelButtons.Controls.AddRange(@(
    $btnExport, $btnInstallWb, $btnInstallAi, $btnInstallCustom,
    $btnVerify, $btnVerifyKey, $btnDecrypt, $btnRestore, $btnOpen, $btnClear
))

# ============================================================
# 日志区
# ============================================================
$grpLog = New-Object System.Windows.Forms.GroupBox
$grpLog.Text = "运行日志"
$grpLog.Location = New-Object System.Drawing.Point(14, 308)
$grpLog.Size = New-Object System.Drawing.Size(840, 320)
$form.Controls.Add($grpLog)

$txtLog = New-Object System.Windows.Forms.TextBox
$txtLog.Location = New-Object System.Drawing.Point(10, 24)
$txtLog.Size = New-Object System.Drawing.Size(820, 286)
$txtLog.Multiline = $true
$txtLog.ScrollBars = "Vertical"
$txtLog.ReadOnly = $true
$txtLog.BackColor = [System.Drawing.Color]::White
$txtLog.Font = New-Object System.Drawing.Font("Consolas", 9)
$grpLog.Controls.Add($txtLog)

# ============================================================
# 辅助函数
# ============================================================
function Write-Log {
    param([string]$Text)
    $stamp = Get-Date -Format "HH:mm:ss"
    foreach ($line in ($Text -split "`r?`n")) {
        $txtLog.AppendText("[$stamp] $line`r`n")
    }
    $txtLog.SelectionStart = $txtLog.TextLength
    $txtLog.ScrollToCaret()
}

function Update-BackupStatus {
    if (Test-Path -LiteralPath $script:BackupAuth) {
        $item = Get-Item -LiteralPath $script:BackupAuth
        $lblStatus.Text = "备份状态: 已找到备份（$($item.LastWriteTime.ToString('yyyy-MM-dd HH:mm:ss'))，$($item.Length) 字节），可以导入"
        $lblStatus.ForeColor = [System.Drawing.Color]::DarkGreen
    } else {
        $lblStatus.Text = "备份状态: 未找到备份，请先在源电脑上导出"
        $lblStatus.ForeColor = [System.Drawing.Color]::Firebrick
    }
}

function Show-Tip {
    param([string]$Message, [string]$Title = "提示", [string]$Icon = "Information")
    [System.Windows.Forms.MessageBox]::Show($form, $Message, $Title, "OK", $Icon) | Out-Null
}

function Invoke-Tool {
    param(
        [string]$Title,
        [string[]]$ExeArgs = @(),
        [string]$BatArgs = "",
        [switch]$ExeOnly
    )
    $useBat = $false
    if ($script:Exe -and -not ($ExeOnly -and -not $script:Exe)) {
        if ($BatArgs -and -not $ExeArgs.Count) {
            $useBat = $true
        }
    } else {
        if (-not $script:Exe -and -not $BatArgs) {
            Show-Tip "未找到 workbuddy-migrate.exe。`n请先构建：cargo build --release`n或运行：scripts\build-release.ps1" "缺少引擎" "Warning"
            return $false
        }
        $useBat = $true
    }

    $psi = New-Object System.Diagnostics.ProcessStartInfo
    if ($useBat) {
        if (-not $script:Bat) {
            Show-Tip "未找到 migrate-workbuddy-login.bat。" "缺少脚本" "Warning"
            return $false
        }
        $psi.FileName = $env:ComSpec
        $psi.Arguments = '/c ""' + $script:Bat + '" ' + $BatArgs + '"'
        $outEnc = [System.Text.Encoding]::GetEncoding(936)
    } else {
        $psi.FileName = $script:Exe
        $quoted = foreach ($a in $ExeArgs) {
            if ($a -match '[\s"]' -or $a -eq "") {
                '"' + ($a -replace '"', '\"') + '"'
            } else {
                $a
            }
        }
        $psi.Arguments = ($quoted -join " ")
        $outEnc = New-Object System.Text.UTF8Encoding($false)
    }
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $outEnc
    $psi.StandardErrorEncoding = $outEnc

    $key = $txtKey.Text.Trim()
    if ($key) { $psi.EnvironmentVariables["WORKBUDDY_AT_REST_KEY"] = $key }

    Write-Log "===== $Title ====="
    try {
        $p = New-Object System.Diagnostics.Process
        $p.StartInfo = $psi
        [void]$p.Start()
        $outTask = $p.StandardOutput.ReadToEndAsync()
        $errTask = $p.StandardError.ReadToEndAsync()
        $p.WaitForExit()
        $outText = $outTask.Result
        $errText = $errTask.Result
        if ($outText.Trim()) { Write-Log $outText.Trim() }
        if ($errText.Trim()) { Write-Log $errText.Trim() }
        if ($p.ExitCode -eq 0) {
            Write-Log "[完成] $Title（退出码 0）"
            Update-BackupStatus
            return $true
        } else {
            Write-Log "[失败] $Title（退出码 $($p.ExitCode)）"
            return $false
        }
    } catch {
        Write-Log "[异常] $($_.Exception.Message)"
        return $false
    }
}

# ============================================================
# 按钮事件
# ============================================================
$btnExport.Add_Click({
    $ok = Invoke-Tool -Title "导出本机登录状态" `
        -ExeArgs @("export", "--out", $script:BackupDir) `
        -BatArgs "export"
    if ($ok) { Show-Tip "导出成功。`n备份目录：$($script:BackupDir)" "导出完成" }
})

$btnInstallWb.Add_Click({
    $ans = [System.Windows.Forms.MessageBox]::Show($form, "将把备份导入到当前用户的 WorkBuddy（%USERPROFILE%\.workbuddy）。`n导入前会自动结束 WorkBuddy 相关进程，继续吗？", "导入到 WorkBuddy", "YesNo", "Question")
    if ($ans -ne "Yes") { return }
    $ok = Invoke-Tool -Title "导入到 WorkBuddy" `
        -ExeArgs @("install", $script:BackupDir, "--kind", "workbuddy") `
        -BatArgs "install"
    if ($ok) { Show-Tip "已导入到 WorkBuddy，脚本会尝试自动启动程序。" "导入完成" } else { Show-Tip "导入失败，请查看日志。" "导入失败" "Warning" }
})

$btnInstallAi.Add_Click({
    $ans = [System.Windows.Forms.MessageBox]::Show($form, "将把备份导入到当前用户的 WorkBuddy AI（%USERPROFILE%\.workbuddy-ai）。`n继续吗？", "导入到 WorkBuddy AI", "YesNo", "Question")
    if ($ans -ne "Yes") { return }
    $aiDir = Join-Path $env:USERPROFILE ".workbuddy-ai"
    $ok = Invoke-Tool -Title "导入到 WorkBuddy AI" `
        -ExeArgs @("install", $script:BackupDir, "--kind", "workbuddy-ai") `
        -BatArgs ('install "' + $aiDir + '"')
    if ($ok) {
        if (-not $script:Exe) {
            $aiExe = Join-Path $env:LOCALAPPDATA "Programs\WorkBuddy AI\WorkBuddy AI.exe"
            if (Test-Path -LiteralPath $aiExe) { Start-Process -FilePath $aiExe }
        }
        Show-Tip "已导入到 WorkBuddy AI。" "导入完成"
    } else {
        Show-Tip "导入失败，请查看日志。" "导入失败" "Warning"
    }
})

$btnInstallCustom.Add_Click({
    $dlg = New-Object System.Windows.Forms.FolderBrowserDialog
    $dlg.Description = "请选择目标 WorkBuddy 配置目录（包含 auth 子目录的那个文件夹）"
    $dlg.ShowNewFolderButton = $true
    if ($dlg.ShowDialog($form) -ne "OK") { return }
    $target = $dlg.SelectedPath
    if (-not $target) { return }
    $ok = Invoke-Tool -Title "导入到自定义目录" `
        -ExeArgs @("install", $script:BackupDir, "--target-dir", $target, "--kind", "custom", "--no-launch") `
        -BatArgs ('install "' + $target + '"')
    if ($ok) { Show-Tip "已导入到：`n$target`n请手动启动目标 WorkBuddy。" "导入完成" } else { Show-Tip "导入失败，请查看日志。" "导入失败" "Warning" }
})

$btnVerify.Add_Click({
    if (-not $script:Exe) {
        Show-Tip "校验功能需要 workbuddy-migrate.exe。`n请先构建：cargo build --release" "缺少引擎" "Warning"
        return
    }
    [void](Invoke-Tool -Title "校验备份结构" -ExeArgs @("verify", $script:BackupDir))
})

$btnVerifyKey.Add_Click({
    if (-not $script:Exe) {
        Show-Tip "校验功能需要 workbuddy-migrate.exe。`n请先构建：cargo build --release" "缺少引擎" "Warning"
        return
    }
    if (-not $txtKey.Text.Trim()) {
        Show-Tip "请先在“加密密钥”输入框中填写 at-rest 密钥（Base64）。`n不填密钥只能执行“校验备份结构”。" "需要密钥" "Warning"
        return
    }
    [void](Invoke-Tool -Title "校验并解密" -ExeArgs @("verify", $script:BackupDir))
})

$btnDecrypt.Add_Click({
    if (-not $script:Exe) {
        Show-Tip "解密功能需要 workbuddy-migrate.exe。`n请先构建：cargo build --release" "缺少引擎" "Warning"
        return
    }
    if (-not $txtKey.Text.Trim()) {
        Show-Tip "请先在“加密密钥”输入框中填写 at-rest 密钥（Base64）。" "需要密钥" "Warning"
        return
    }
    $dlg = New-Object System.Windows.Forms.SaveFileDialog
    $dlg.Title = "保存解密后的 JSON"
    $dlg.FileName = "workbuddy-decrypted.json"
    $dlg.Filter = "JSON 文件 (*.json)|*.json|所有文件 (*.*)|*.*"
    $dlg.InitialDirectory = $script:RootDir
    if ($dlg.ShowDialog($form) -ne "OK") { return }
    $ans = [System.Windows.Forms.MessageBox]::Show($form, "解密结果包含明文登录令牌，请妥善保管并在使用后及时删除。`n确定继续吗？", "安全提示", "YesNo", "Warning")
    if ($ans -ne "Yes") { return }
    $ok = Invoke-Tool -Title "解密到 JSON 文件" -ExeArgs @("decrypt", $script:BackupDir, "--out", $dlg.FileName)
    if ($ok) { Show-Tip "解密结果已写入：`n$($dlg.FileName)" "解密完成" }
})

$btnRestore.Add_Click({
    if (-not $script:Exe) {
        Show-Tip "恢复功能需要 workbuddy-migrate.exe。`n请先构建：cargo build --release" "缺少引擎" "Warning"
        return
    }
    $ans = [System.Windows.Forms.MessageBox]::Show($form, "将用 workbuddy-desktop.info.bak 恢复 WorkBuddy 原来的登录文件，继续吗？", "恢复 WorkBuddy 备份", "YesNo", "Question")
    if ($ans -ne "Yes") { return }
    $ok = Invoke-Tool -Title "恢复 WorkBuddy 备份" -ExeArgs @("restore", "--kind", "workbuddy")
    if ($ok) { Show-Tip "已恢复原来的登录文件。" "恢复完成" }
})

$btnOpen.Add_Click({
    if (Test-Path -LiteralPath $script:BackupDir) {
        Start-Process explorer.exe -ArgumentList $script:BackupDir
    } else {
        Show-Tip "备份目录还不存在，请先导出登录状态。`n$($script:BackupDir)" "打开备份文件夹" "Information"
    }
})

$btnClear.Add_Click({ $txtLog.Clear() })

# ============================================================
# 启动
# ============================================================
Update-BackupStatus
Write-Log "WorkBuddy 登录凭据迁移工具已启动。"
Write-Log "备份目录: $($script:BackupDir)"
if ($script:Exe) {
    Write-Log "引擎: $($script:Exe)"
} elseif ($script:Bat) {
    Write-Log "未找到 workbuddy-migrate.exe，当前仅支持批处理提供的导出/导入功能。"
} else {
    Write-Log "未找到可用引擎，请先构建项目。"
}

if ($SelfTest) {
    Write-Output "SELFTEST_OK form=$($form.Text) buttons=$($panelButtons.Controls.Count)"
    exit 0
}

[void]$form.ShowDialog()
$form.Dispose()
