@echo off
setlocal
if exist "%~dp0workbuddy-gui.exe" (
    start "" "%~dp0workbuddy-gui.exe"
    exit /b 0
)
set "GUI=%~dp0gui\WorkBuddy-Migrate-Gui.ps1"
if not exist "%GUI%" set "GUI=%~dp0WorkBuddy-Migrate-Gui.ps1"
if not exist "%GUI%" (
    echo workbuddy-gui.exe and WorkBuddy-Migrate-Gui.ps1 not found.
    pause
    exit /b 1
)
powershell -NoProfile -ExecutionPolicy Bypass -File "%GUI%"
endlocal
