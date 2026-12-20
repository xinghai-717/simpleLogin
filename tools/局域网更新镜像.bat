@echo off
chcp 65001 >nul
cd /d "%~dp0"

rem 优先用 pythonw，不弹黑框；没有就退回 python 并留下窗口看报错
where pythonw.exe >nul 2>nul
if %errorlevel%==0 (
    start "" pythonw.exe "lan-update-server.py"
) else (
    python "lan-update-server.py"
    pause
)
