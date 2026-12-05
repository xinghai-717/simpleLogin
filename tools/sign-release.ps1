param(
    [Parameter(Mandatory = $true)][string]$Version,
    [Parameter(Mandatory = $true)][string]$Package,
    [Parameter(Mandatory = $true)][string]$Url,
    [Parameter(Mandatory = $true)][string]$Manifest,
    [string]$NotesFile = "",
    [string]$Key = "",
    [string]$Target = "x86_64-pc-windows-msvc",
    [string]$Shipup = ""
)

# 用 shipup-cli 给发布产物签名并写入 Manifest。
# 单独抽成 ps1 的原因：更新说明是多行中文，塞进批处理会被 cmd 撕碎。

$ErrorActionPreference = 'Stop'

if (-not $Shipup) {
    $cand = Join-Path $env:USERPROFILE ".cargo\bin\shipup-cli.exe"
    if (Test-Path -LiteralPath $cand) {
        $Shipup = $cand
    } elseif (Test-Path -LiteralPath "D:\Rust\.cargo\bin\shipup-cli.exe") {
        $Shipup = "D:\Rust\.cargo\bin\shipup-cli.exe"
    } else {
        $Shipup = "shipup-cli"
    }
}

$root = Split-Path -Parent $PSScriptRoot
if (-not $Key) { $Key = Join-Path $root "keys\ed25519.key" }

$notes = "SimpleLogin $Version"
if ($NotesFile) {
    $notesPath = $NotesFile
    if (-not (Test-Path -LiteralPath $notesPath)) { $notesPath = Join-Path $root $NotesFile }
    if (Test-Path -LiteralPath $notesPath) {
        $notes = [System.IO.File]::ReadAllText((Resolve-Path -LiteralPath $notesPath).Path, [System.Text.Encoding]::UTF8).Trim()
        # 统一成 \n：免得清单里全是 \r\n 转义，界面上还会多出空行
        $notes = ($notes -replace "`r`n", "`n") -replace "`r", ""
        Write-Host "更新说明: $notesPath ($($notes.Length) 字)"
    } else {
        Write-Host "[warn] 找不到更新说明 $NotesFile，退回默认文案"
    }
}

$callArgs = @(
    "release",
    "--version", $Version,
    "--target", $Target,
    "--package", $Package,
    "--url", $Url,
    "--package-type", "binary",
    "--manifest", $Manifest,
    "--notes", $notes
)

if (Test-Path -LiteralPath $Key) {
    $callArgs += @("--key", $Key)
} else {
    Write-Host "[warn] 没有找到私钥 $Key，清单将不带数字签名"
}

& $Shipup @callArgs
exit $LASTEXITCODE