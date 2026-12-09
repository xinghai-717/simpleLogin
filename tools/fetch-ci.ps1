<#
.SYNOPSIS
    把 GitHub Actions 刚编好的 debug 包拉到本地 dist 目录。

.DESCRIPTION
    CI 每次往 master 推送都会覆盖仓库里 ci-latest 这个预发布，脚本只认它：
    先取附带的 SHA256.txt，和本地已有文件比哈希，不一样才真的下载。

    下载用 curl 分段并发拉（默认 64 段，-Parallel 可调），最后拼成一个文件再
    校哈希。不走幽灵下载器：它的 aria2 兼容接口会把任务变成"新建下载"对话框，
    没人点就一直挂着。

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
    [int]$Parallel = 64,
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

# 从 pwsh 7 里拉起来时，PSModulePath 只有 7 的目录，5.1 会认不出常用 cmdlet
if ($PSVersionTable.PSVersion.Major -le 5) {
    $env:PSModulePath = "$env:SystemRoot\system32\WindowsPowerShell\v1.0\Modules"
}

function Get-Sha256([string]$Path) {
    $sha = [System.Security.Cryptography.SHA256]::Create()
    $fs = [System.IO.File]::OpenRead($Path)
    try { return (([BitConverter]::ToString($sha.ComputeHash($fs))) -replace '-', '').ToLower() }
    finally { $fs.Dispose(); $sha.Dispose() }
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
    $text = [System.Text.Encoding]::UTF8.GetString($resp.RawContentStream.ToArray())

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

# curl 分段并发，每段单独落盘，拼起来之前逐段核对长度
function Download-WithCurl([string]$Url, [string]$Dest, [int64]$ExpectSize) {
    $partDir = Join-Path (Split-Path -Parent $Dest) '.ci-parts'
    Remove-Item -LiteralPath $partDir -Recurse -Force -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force -Path $partDir | Out-Null

    $count = [Math]::Max(1, [Math]::Min($Parallel, 64))
    $chunk = [int64][Math]::Ceiling($ExpectSize / $count)
    $parts = @()
    for ($i = 0; $i -lt $count; $i++) {
        $start = $i * $chunk
        if ($start -ge $ExpectSize) { break }
        $end = [Math]::Min($start + $chunk - 1, $ExpectSize - 1)
        $parts += [pscustomobject]@{
            Index = $i
            Start = $start
            End   = $end
            Len   = $end - $start + 1
            File  = (Join-Path $partDir ("part{0:D3}" -f $i))
        }
    }

    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    foreach ($p in $parts) {
        Start-Process -FilePath 'curl.exe' -NoNewWindow -PassThru -ArgumentList @(
            '-sS', '-L', '--retry', '3', '--retry-delay', '1', '--connect-timeout', '20',
            '-r', "$($p.Start)-$($p.End)", '-o', $p.File, $Url
        ) | Out-Null
    }

    $lastPrint = -10
    while ($true) {
        Start-Sleep -Milliseconds 800
        $done = 0
        foreach ($p in $parts) {
            if (Test-Path -LiteralPath $p.File) { $done += (Get-Item -LiteralPath $p.File).Length }
        }
        if (($sw.Elapsed.TotalSeconds - $lastPrint) -ge 3) {
            $lastPrint = $sw.Elapsed.TotalSeconds
            $pct = if ($ExpectSize -gt 0) { 100.0 * $done / $ExpectSize } else { 0 }
            $mbps = ($done / 1MB) / [Math]::Max($sw.Elapsed.TotalSeconds, 0.1)
            Write-Host ("  {0,5:N1}%  {1,7:N1} / {2,7:N1} MB  {3,6:N2} MB/s" -f $pct, ($done / 1MB), ($ExpectSize / 1MB), $mbps)
        }
        $running = $false
        foreach ($p in $parts) {
            $f = Get-Item -LiteralPath $p.File -ErrorAction SilentlyContinue
            if (-not $f -or $f.Length -lt $p.Len) { $running = $true; break }
        }
        if (-not $running) { break }
        if ($sw.Elapsed.TotalSeconds -gt 1800) { throw '分段下载超过 30 分钟，放弃本轮' }
    }

    foreach ($p in $parts) {
        $f = Get-Item -LiteralPath $p.File -ErrorAction SilentlyContinue
        if (-not $f -or $f.Length -ne $p.Len) {
            $actual = if ($f) { $f.Length } else { 0 }
            throw "分段 $($p.Index) 长度不对（期望 $($p.Len)，实际 $actual），服务器可能不支持 Range"
        }
    }

    $tmp = "$Dest.download"
    Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
    $out = [System.IO.File]::Open($tmp, 'Create')
    try {
        foreach ($p in $parts) {
            $in = [System.IO.File]::OpenRead($p.File)
            try { $in.CopyTo($out) } finally { $in.Dispose() }
        }
    }
    finally { $out.Dispose() }

    Remove-Item -LiteralPath $partDir -Recurse -Force -ErrorAction SilentlyContinue
    Move-Item -LiteralPath $tmp -Destination $Dest -Force
    Write-Host ("下载完成：{0:N1} MB，{1} 段并发，用时 {2:N1} 秒" -f ($ExpectSize / 1MB), $parts.Count, $sw.Elapsed.TotalSeconds)
}

function Sync-Once {
    $info = Get-RemoteManifest
    if (-not $info) {
        Write-Host "还没有 $Tag 产物（CI 可能还在跑，或者还没跑过一次）"
        return $false
    }

    $short = if ($info.Commit.Length -ge 7) { $info.Commit.Substring(0, 7) } else { $info.Commit }
    if (Test-Path -LiteralPath $outPath) {
        $localHash = Get-Sha256 $outPath
        if ($localHash -eq $info.Sha256) {
            Write-Host "已是最新：$short v$($info.Version) $($info.Size) 字节"
            return $false
        }
    }

    Write-Host "发现新构建：$short v$($info.Version) $($info.Size) 字节，开始下载…"
    $url = "https://github.com/$Repo/releases/download/$Tag/$Name"
    Download-WithCurl $url $outPath $info.Size

    $got = Get-Sha256 $outPath
    if ($got -ne $info.Sha256) {
        Remove-Item -LiteralPath $outPath -Force
        throw "哈希对不上（期望 $($info.Sha256)，实际 $got），多半是 CI 刚好又传了新的一版，下一轮再拉"
    }
    Write-Host "已更新 dist\$Name，commit $short，校验通过"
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