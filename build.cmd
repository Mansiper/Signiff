@echo off
cd /d "%~dp0app"
call npm run tauri build -- --debug --no-bundle
