@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"

rem ============================================================
rem  SimpleLogin 一键发布：升版本 -> release 构建 -> 签名清单 -> 整理 dist
rem  用法：release.bat 1.9.10
rem        或直接双击，交互输入版本号
rem  产物：dist\simplelogin.exe 与 dist\last.json，上传这两个文件即可
rem ============================================================

rem ---- 工具路径（找不到时回落到 PATH）----
set "CARGO=D:\Rust\.cargo\bin\cargo.exe"
if not exist "%CARGO%" set "CARGO=cargo"

set "SHIPUP=%USERPROFILE%\.cargo\bin\shipup-cli.exe"
if exist "%SHIPUP%" goto :shipup_ready
if exist "D:\Rust\.cargo\bin\shipup-cli.exe" set "SHIPUP=D:\Rust\.cargo\bin\shipup-cli.exe"
if exist "%SHIPUP%" goto :shipup_ready
set "SHIPUP=shipup-cli"
:shipup_ready

rem ---- 记录当前版本，失败时回滚 ----
set "ORIGINAL="
for /f "tokens=3" %%v in ('findstr /r /c:"^version = " Cargo.toml') do if not defined ORIGINAL set "ORIGINAL=%%~v"
if not defined ORIGINAL goto :no_version_field
echo 当前版本: %ORIGINAL%

rem ---- 版本号 ----
set "VERSION=%~1"
if "%VERSION%"=="" set /p "VERSION=请输入新版本号: "
if "%VERSION%"=="" goto :bad_version
set "NEW_VERSION=%VERSION%"
powershell -NoProfile -Command "if ($env:NEW_VERSION -notmatch '^[0-9]+\.[0-9]+\.[0-9]+$') { exit 1 }"
if errorlevel 1 goto :bad_version

echo.
echo [1/5] 写入版本号
call :set_version "%VERSION%"
if errorlevel 1 goto :bump_failed

echo [2/5] 构建 release
"%CARGO%" build --release --bin simple_login
if errorlevel 1 goto :build_failed

echo [3/5] 签名并生成清单
if not exist dist mkdir dist
"%SHIPUP%" release --version "%VERSION%" --target x86_64-pc-windows-msvc --package "target\release\simple_login.exe" --url "https://simplelogin.wrh6.qzz.io/simplelogin.exe" --package-type binary --key "keys\ed25519.key" --notes "SimpleLogin %VERSION%" --manifest "dist\last.json"
if errorlevel 1 goto :sign_failed

echo [4/5] 整理发布文件
copy /y "target\release\simple_login.exe" "dist\simplelogin.exe" >nul
if errorlevel 1 goto :copy_failed
copy /y "dist\last.json" "latest.json" >nul

echo [5/5] 校验清单与文件是否一致
powershell -NoProfile -Command "$m=Get-Content -LiteralPath 'dist\last.json' -Raw | ConvertFrom-Json; $p=$m.packages.'x86_64-pc-windows-msvc'; $fs=[System.IO.File]::OpenRead((Resolve-Path 'dist\simplelogin.exe').Path); try { $raw=(New-Object System.Security.Cryptography.SHA256Managed).ComputeHash($fs) } finally { $fs.Dispose() }; $hex=($raw | ForEach-Object { $_.ToString('x2') }) -join ''; if ('sha256:'+$hex -eq $p.checksum) { Write-Host ('校验通过: version=' + $m.version + ' size=' + $p.size) } else { Write-Host '校验失败: checksum 与 dist\simplelogin.exe 不符'; exit 1 }"
if errorlevel 1 goto :verify_failed

echo.
echo ============================================================
echo  发布包已就绪：版本 %VERSION%
echo    dist\simplelogin.exe   -> 上传为站点根目录的 simplelogin.exe
echo    dist\last.json         -> 上传为站点根目录的 last.json
echo  仓库根的 latest.json 已同步（可直接提交）
echo ============================================================
goto :success

rem ============ 失败分支：回滚版本号 ============
:bump_failed
echo [错误] 写入版本号失败
goto :rollback

:build_failed
echo [错误] release 构建失败
goto :rollback

:sign_failed
echo [错误] shipup-cli 签名/生成清单失败
goto :rollback

:copy_failed
echo [错误] 复制发布文件失败
goto :rollback

:verify_failed
echo [错误] 清单校验失败，保留现场供排查
goto :rollback

:rollback
if defined ORIGINAL call :set_version "%ORIGINAL%"
echo 已把 Cargo.toml 版本回滚为 %ORIGINAL%
goto :failed

rem ============ 参数错误 ============
:no_version_field
echo [错误] Cargo.toml 里找不到 version 字段
goto :failed

:bad_version
echo [错误] 版本号必须形如 1.9.10（三段数字，不带 v）
goto :failed

rem ============ 结束 ============
:success
endlocal
exit /b 0

:failed
endlocal
exit /b 1

rem ============ 子过程：改写 Cargo.toml 的版本号 ============
:set_version
set "NEW_VERSION=%~1"
powershell -NoProfile -ExecutionPolicy Bypass -Command "$q=[char]34; $p=(Resolve-Path 'Cargo.toml').Path; $t=[System.IO.File]::ReadAllText($p); $re=New-Object System.Text.RegularExpressions.Regex(('(?m)^version\s*=\s*'+$q+'[^'+$q+']*'+$q)); $t=$re.Replace($t,('version = '+$q+$env:NEW_VERSION+$q),1); [System.IO.File]::WriteAllText($p,$t,(New-Object System.Text.UTF8Encoding($false)))"
goto :eof
