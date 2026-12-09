<#
.SYNOPSIS
    把 GitHub Actions 刚编好的 debug 包拉到本地 dist 目录。

.DESCRIPTION
    CI 每次往 master 推送都会覆盖仓库里 ci-latest 这个预发布，脚本只认它：
    先取附带的 SHA256.txt，和本地已有文件比哈希，不一样才真的下载，所以
    反复跑不会反复拉几十兆，也不会把产物写脏（先下到 .download 再改名）。

.EXAMPLE
    tools\fetch-ci.ps1
    检查一次，有新包就拉到 dist\simplelogin_debug.exe。

.EXAMPLE
    tools\fetch-ci.ps1 -Watch
    一直挂着，每 30 秒看一眼，CI 一出包就自动下载。
#>
[CmdletBinding()]
param(
    [string]$Repo = 'xinghai-717/simpleLogin',
    [string]$Tag = 'ci-latest',
    [string]$OutDir = 'dist',
    [string]$Name = 'simplelogin_debug.exe',
    [switch]$Watch,
    [int]$IntervalSec = 30
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$root = Split-Path -Parent $PSScriptRoot
$outPath = Join-Path (Join-Path $root $OutDir) $Name
$outDirFull = Split-Path -Parent $outPath
if (-not (Test-Path -LiteralPath $outDirFull)) {
    New-Item -ItemType Directory -Force -Path $outDirFull | Out-Null
}

function Get-RemoteManifest {
    # 加个随机参数躲开缓存，否则拿到的是上一次构建的哈希
    $url = "https://github.com/$Repo/releases/download/$Tag/SHA256.txt?t=$(Get-Random)"
    try {
        $resp = Invoke-WebRequest -Uri $url -UseBasicParsing -TimeoutSec 60 -MaximumRedirection 5
    }
    catch {
        return $null
    }
    $bytes = $resp.RawContentStream.ToArray()
    $text = [System.Text.Encoding]::UTF8.GetString($bytes)

    $info = @{ Sha256 = ''; Size = 0; Commit = ''; Version = ''; Profile = '' }
    foreach ($line in ($text -split "`r?`n")) {
        if ($line -match '^profile:\s*(\S+)') { $info.Profile = $Matches[1] }
        elseif ($line -match '^version:\s*(\S+)') { $info.Version = $Matches[1] }
        elseif ($line -match '^commit:\s*([0-9a-f]+)') { $info.Commit = $Matches[1] }
        elseif ($line -match '^sha256:\s*([0-9a-fA-F]{64})\s+\S+\s+size=(\d+)') {
            $info.Sha256 = $Matches[1].ToLower()
            $info.Size = [int64]$Matches[2]
        }
    }
    if (-not $info.Sha256) { return $null }
    return $info
}

function Sync-Once {
    $info = Get-RemoteManifest
    if (-not $info) {
        Write-Host "还没有 $Tag 产物（CI 可能还在跑，或者还没跑过一次）"
        return $false
    }

    $short = if ($info.Commit.Length -ge 7) { $info.Commit.Substring(0, 7) } else { $info.Commit }
    if (Test-Path -LiteralPath $outPath) {
        $localHash = (Get-FileHash -LiteralPath $outPath -Algorithm SHA256).Hash.ToLower()
        if ($localHash -eq $info.Sha256) {
            Write-Host "已是最新：$short v$($info.Version) $($info.Size) 字节"
            return $false
        }
    }

    Write-Host "发现新构建：$short v$($info.Version) $($info.Size) 字节，开始下载…"
    $tmp = "$outPath.download"
    $url = "https://github.com/$Repo/releases/download/$Tag/$Name"
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    Invoke-WebRequest -Uri $url -OutFile $tmp -UseBasicParsing -TimeoutSec 1800 -MaximumRedirection 5
    $got = (Get-FileHash -LiteralPath $tmp -Algorithm SHA256).Hash.ToLower()
    if ($got -ne $info.Sha256) {
        Remove-Item -LiteralPath $tmp -Force
        throw "哈希对不上（期望 $($info.Sha256)，实际 $got），多半是 CI 刚好又传了新的一版，下一轮再拉"
    }
    Move-Item -LiteralPath $tmp -Destination $outPath -Force
    Write-Host ("已更新 dist\{0}：{1} 字节，用时 {2:N1} 秒，commit {3}" -f $Name, $info.Size, $sw.Elapsed.TotalSeconds, $short)
    return $true
}

if ($Watch) {
    Write-Host "盯着 $Repo 的 $Tag，每 $IntervalSec 秒看一次（Ctrl+C 退出）"
    while ($true) {
        try { Sync-Once | Out-Null } catch { Write-Host "本轮失败：$($_.Exception.Message)" }
        Start-Sleep -Seconds $IntervalSec
    }
}

try {
    Sync-Once | Out-Null
}
catch {
    Write-Host "失败：$($_.Exception.Message)"
    exit 1
}