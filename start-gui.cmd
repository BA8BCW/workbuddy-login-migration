@echo off
setlocal
set "GUI=%~dp0gui\WorkBuddy-Migrate-Gui.ps1"
if not exist "%GUI%" set "GUI=%~dp0WorkBuddy-Migrate-Gui.ps1"
if not exist "%GUI%" (
    echo GUI script not found: WorkBuddy-Migrate-Gui.ps1
    pause
    exit /b 1
)
powershell -NoProfile -ExecutionPolicy Bypass -File "%GUI%"
endlocal
