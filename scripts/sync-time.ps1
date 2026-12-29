# 自动校准系统时间脚本
# 确保 Windows Time 服务运行，并通过 NTP 服务器同步系统时钟
$ErrorActionPreference = 'Stop'

$logDir  = Join-Path (Split-Path -Parent $PSScriptRoot) 'logs'
$logFile = Join-Path $logDir 'time-sync.log'
New-Item -ItemType Directory -Force -Path $logDir | Out-Null

function Write-Log([string]$Message) {
    $line = '[{0}] {1}' -f (Get-Date -Format 'yyyy-MM-dd HH:mm:ss'), $Message
    Add-Content -Path $logFile -Value $line -Encoding UTF8
    Write-Output $line
}

$ntpPeers = 'ntp.aliyun.com,0x8 ntp.ntsc.ac.cn,0x8 time.windows.com,0x8'

try {
    # 1. 确保 W32Time 服务为自动启动且正在运行
    $svc = Get-Service W32Time
    if ($svc.StartType -ne 'Automatic') {
        Set-Service W32Time -StartupType Automatic
    }
    if ((Get-Service W32Time).Status -ne 'Running') {
        Start-Service W32Time
        Start-Sleep -Seconds 2
    }

    # 2. 执行时间同步
    $output = (& w32tm /resync 2>&1 | Out-String).Trim()
    if ($LASTEXITCODE -ne 0) {
        Write-Log "首次同步失败(退出码 $LASTEXITCODE)，重新配置 NTP 源后重试：$output"
        & w32tm /config /manualpeerlist:$ntpPeers /syncfromflags:manual /update | Out-Null
        Restart-Service W32Time
        Start-Sleep -Seconds 3
        $output = (& w32tm /resync 2>&1 | Out-String).Trim()
        if ($LASTEXITCODE -ne 0) {
            throw "同步失败(退出码 $LASTEXITCODE)：$output"
        }
    }

    Write-Log ('时间校准成功，当前系统时间：{0}' -f (Get-Date -Format 'yyyy-MM-dd HH:mm:ss'))
    exit 0
}
catch {
    Write-Log "时间校准失败：$($_.Exception.Message)"
    exit 1
}
