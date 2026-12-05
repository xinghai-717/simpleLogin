param(
    [Parameter(Mandatory = $true, Position = 0)]
    [string]$Version
)
# 改写 Cargo.toml 的 [package] version 行
# 单独成文件是为了避免 release.bat 里那串超长内联 -Command 被 cmd 截断
$ErrorActionPreference = 'Stop'

if ($Version -notmatch '^\d+\.\d+\.\d+$') {
    # 格式错由 release.bat 统一提示，这里只给退出码
    exit 2
}

$path = Join-Path (Get-Location).Path 'Cargo.toml'
if (-not (Test-Path -LiteralPath $path)) {
    Write-Host "[错误] 找不到 $path"
    exit 1
}

$text = [System.IO.File]::ReadAllText($path)
$q = [string][char]34
$pattern = '(?m)^version\s*=\s*' + [regex]::Escape($q) + '[^' + [regex]::Escape($q) + ']*' + [regex]::Escape($q)

if (-not [regex]::IsMatch($text, $pattern)) {
    Write-Host "[错误] Cargo.toml 里找不到 version = 行"
    exit 1
}

$replacement = 'version = ' + $q + $Version + $q
$text = [regex]::Replace($text, $pattern, $replacement, 1)
[System.IO.File]::WriteAllText($path, $text, (New-Object System.Text.UTF8Encoding($false)))
exit 0