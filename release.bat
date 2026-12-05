@echo off
chcp 65001 >nul
setlocal EnableExtensions
cd /d "%~dp0"

rem ============================================================
rem  SimpleLogin release script
rem  usage: release.bat 1.9.10   (or double click and type version)
rem  output: dist\simplelogin.exe + dist\last.json (upload both)
rem
rem  IMPORTANT: keep this file ASCII-only, UTF-8 without BOM, CRLF.
rem  Chinese text in a .bat breaks cmd's line parser: after chcp 65001 the
rem  file offset drifts on multibyte lines and cmd starts executing the
rem  tail of comment lines. That is where 'in.exe' / '-Command' came from.
rem  All PowerShell work lives in tools\*.ps1, called with -File.
rem ============================================================

rem ---- tool paths (fallback to PATH) ----
set "CARGO=D:\Rust\.cargo\bin\cargo.exe"
if not exist "%CARGO%" set "CARGO=cargo"

set "SHIPUP=%USERPROFILE%\.cargo\bin\shipup-cli.exe"
if exist "%SHIPUP%" goto :shipup_ready
if exist "D:\Rust\.cargo\bin\shipup-cli.exe" set "SHIPUP=D:\Rust\.cargo\bin\shipup-cli.exe"
if exist "%SHIPUP%" goto :shipup_ready
set "SHIPUP=shipup-cli"
:shipup_ready

rem ---- remember current version for rollback ----
set "ORIGINAL="
for /f "tokens=3" %%v in ('findstr /r /c:"^version = " Cargo.toml') do if not defined ORIGINAL set "ORIGINAL=%%~v"
if not defined ORIGINAL goto :no_version_field
echo Current version: %ORIGINAL%

rem ---- target version ----
set "VERSION=%~1"
if "%VERSION%"=="" set /p "VERSION=New version (x.y.z): "
if "%VERSION%"=="" goto :bad_version

echo.
echo [1/5] set version
powershell -NoProfile -ExecutionPolicy Bypass -File "tools\set-version.ps1" "%VERSION%"
if errorlevel 1 goto :bad_version

echo [2/5] cargo build --release
"%CARGO%" build --release --bin simple_login
if errorlevel 1 goto :build_failed

echo [3/5] sign and write manifest
if not exist dist mkdir dist
powershell -NoProfile -ExecutionPolicy Bypass -File "tools\sign-release.ps1" -Version "%VERSION%" -Package "target\release\simple_login.exe" -Url "https://simplelogin.wrh6.qzz.io/simplelogin.exe" -Manifest "dist\last.json" -NotesFile "tools\release-notes\%VERSION%.md" -Shipup "%SHIPUP%"
if errorlevel 1 goto :sign_failed

echo [4/5] arrange publish files
copy /y "target\release\simple_login.exe" "dist\simplelogin.exe" >nul
if errorlevel 1 goto :copy_failed
copy /y "dist\last.json" "latest.json" >nul

echo [5/5] verify manifest against exe
powershell -NoProfile -ExecutionPolicy Bypass -File "tools\verify-manifest.ps1"
if errorlevel 1 goto :verify_failed

echo.
echo ============================================================
echo  ready: version %VERSION%
echo    dist\simplelogin.exe  -^> upload as /simplelogin.exe
echo    dist\last.json        -^> upload as /last.json
echo  latest.json in repo root is synced (can be committed)
echo ============================================================
goto :success

rem ============ failure branches: rollback version ============
:bad_version
echo [ERROR] version must look like 1.9.10 (three numbers, no leading v)
goto :rollback

:build_failed
echo [ERROR] release build failed
goto :rollback

:sign_failed
echo [ERROR] shipup-cli sign / manifest failed
goto :rollback

:copy_failed
echo [ERROR] copy publish files failed
goto :rollback

:verify_failed
echo [ERROR] manifest verification failed, files kept for debugging
goto :rollback

:rollback
if defined ORIGINAL powershell -NoProfile -ExecutionPolicy Bypass -File "tools\set-version.ps1" "%ORIGINAL%" >nul
echo Cargo.toml version rolled back to %ORIGINAL%
goto :failed

rem ============ bad config ============
:no_version_field
echo [ERROR] no version field found in Cargo.toml
goto :failed

rem ============ exit ============
:success
endlocal
exit /b 0

:failed
endlocal
exit /b 1