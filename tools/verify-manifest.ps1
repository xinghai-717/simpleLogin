# 校验 dist\last.json 里的 checksum 与 dist\simplelogin.exe 是否一致
# 同样单独成文件，避免超长内联 -Command 被 cmd 拆坏
$ErrorActionPreference = 'Stop'

$manifestPath = 'dist\last.json'
$exePath = 'dist\simplelogin.exe'

if (-not (Test-Path -LiteralPath $manifestPath)) {
    Write-Host "[错误] 找不到 $manifestPath"
    exit 3
}
if (-not (Test-Path -LiteralPath $exePath)) {
    Write-Host "[错误] 找不到 $exePath"
    exit 3
}

# Get-Content -Raw 在 Windows PowerShell 5.1 下按 ANSI(936) 解码，清单里的中文
# 更新说明会变成乱码，进而让 ConvertFrom-Json 报 "':' or '}' expected"。
# 所以固定按 UTF-8 读文件。
$manifestText = [System.IO.File]::ReadAllText(
    (Resolve-Path -LiteralPath $manifestPath).Path,
    [System.Text.Encoding]::UTF8
)
$manifest = $manifestText | ConvertFrom-Json
$pkg = $manifest.packages.'x86_64-pc-windows-msvc'
if ($null -eq $pkg) {
    Write-Host "[错误] 清单里没有 x86_64-pc-windows-msvc 包"
    exit 3
}

$file = (Resolve-Path -LiteralPath $exePath).Path
$sha = [System.Security.Cryptography.SHA256]::Create()
$fs = [System.IO.File]::OpenRead($file)
try {
    $raw = $sha.ComputeHash($fs)
} finally {
    $fs.Dispose()
    $sha.Dispose()
}
$hex = ($raw | ForEach-Object { $_.ToString('x2') }) -join ''

if (('sha256:' + $hex) -eq $pkg.checksum) {
    Write-Host ('校验通过: version=' + $manifest.version + ' size=' + $pkg.size)
    exit 0
}

Write-Host '校验失败: checksum 与 dist\simplelogin.exe 不符'
exit 1