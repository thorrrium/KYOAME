@echo off
setlocal
cd /d "%~dp0.."
set "PYTHONPATH=%CD%\target\music-export-deps"
set "PYTHONUTF8=1"
chcp 65001 >nul
powershell.exe -NoProfile -Command "$OutputEncoding = [System.Text.UTF8Encoding]::new($false); Get-Clipboard -Raw | python -B tools\music_export.py --setup-youtube"
pause
