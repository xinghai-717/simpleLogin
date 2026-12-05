@echo off
chcp 65001 >nul
setlocal EnableExtensions
cd /d "%~dp0"

rem ============================================================
rem  SimpleLogin 一键发布：升版本 -> release 构建 -> 签名清单 -> 整理 dist
rem  用法：release.bat 1.9.10
rem        或直接双击，交互输入版本号
rem  产物：dist\simplelogin.exe 与 dist\last.json，上传这两个文件即可
rem
rem  注意：所有 PowerShell 逻辑都放在 tools\*.ps1 里用 -File 调用。
rem  之前把整段脚本塞进 -Command "..." 的引号里，cmd 处理超长行时会把
rem  命令行拆坏（症状就是 'in.exe' / '-Command' is not recognized）。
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

echo.
echo [1/5] 写入版本号
powershell -NoProfile -ExecutionPolicy Bypass -File "tools\set-version.ps1" "%VERSION%"
if errorlevel 1 goto :bad_version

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
powershell -NoProfile -ExecutionPolicy Bypass -File "tools\verify-manifest.ps1"
if errorlevel 1 goto :verify_failed

echo.
echo ============================================================
echo  发布包已就绪：版本 %VERSION%
echo    dist\simplelogin.exe   -^> 上传为站点根目录的 simplelogin.exe
echo    dist\last.json         -^> 上传为站点根目录的 last.json
echo  仓库根的 latest.json 已同步（可直接提交）
echo ============================================================
goto :success

rem ============ 失败分支：回滚版本号 ============
:bad_version
echo [错误] 版本号必须形如 1.9.10（三段数字，不带 v）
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
if defined ORIGINAL powershell -NoProfile -ExecutionPolicy Bypass -File "tools\set-version.ps1" "%ORIGINAL%" >nul
echo 已把 Cargo.toml 版本回滚为 %ORIGINAL%
goto :failed

rem ============ 参数错误 ============
:no_version_field
echo [错误] Cargo.toml 里找不到 version 字段
goto :failed

rem ============ 结束 ============
:success
endlocal
exit /b 0

:failed
endlocal
exit /b 1