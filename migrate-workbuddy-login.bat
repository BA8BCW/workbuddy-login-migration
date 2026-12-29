@echo off
rem SPDX-License-Identifier: GPL-3.0-or-later
rem Copyright (C) 2026 BA8BCW
rem
rem This program is free software: you can redistribute it and/or modify
rem it under the terms of the GNU General Public License as published by
rem the Free Software Foundation, either version 3 of the License, or
rem (at your option) any later version.
rem
rem This program is distributed in the hope that it will be useful,
rem but WITHOUT ANY WARRANTY; without even the implied warranty of
rem MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
rem GNU General Public License for more details.
rem
rem You should have received a copy of the GNU General Public License
rem along with this program.  If not, see <https://www.gnu.org/licenses/>.
setlocal EnableExtensions EnableDelayedExpansion
title WorkBuddy Login Migration Tool

rem ============================================================
rem  WorkBuddy login credential migration tool
rem
rem  Usage:
rem    Double-click and follow the menu
rem    Or run:
rem      migrate-workbuddy-login.bat export
rem      migrate-workbuddy-login.bat install [target config dir]
rem
rem  Notes:
rem    - Export only copies login auth file, no device IDs
rem    - Install stops target WorkBuddy processes first
rem    - Existing target file is backed up as .bak
rem ============================================================

set "SCRIPT_DIR=%~dp0"
set "BACKUP_DIR=%SCRIPT_DIR%workbuddy-login-backup"
set "BACKUP_AUTH=%BACKUP_DIR%\auth\workbuddy-desktop.info"

if /i "%~1"=="export"  goto :do_export
if /i "%~1"=="install" goto :do_install_arg
if /i "%~1"=="help"    goto :usage

:menu
cls
echo ============================================================
echo           WorkBuddy Login Migration Tool
echo ============================================================
echo.
echo   Backup dir: %BACKUP_DIR%
if exist "%BACKUP_AUTH%" (
    echo   Status    : backup found, ready to install
) else (
    echo   Status    : no backup found, export on source PC first
)
echo.
echo   [1] Export login state from this PC (create backup)
echo   [2] Install into WorkBuddy     (.workbuddy)
echo   [3] Install into WorkBuddy AI  (.workbuddy-ai)
echo   [4] Install into a custom config directory
echo   [0] Exit
echo.
set "CHOICE="
set /p "CHOICE=Select: "
if "%CHOICE%"=="1" goto :do_export
if "%CHOICE%"=="2" (
    set "TARGET_DIR=%USERPROFILE%\.workbuddy"
    set "TARGET_KIND=workbuddy"
    goto :do_install
)
if "%CHOICE%"=="3" (
    set "TARGET_DIR=%USERPROFILE%\.workbuddy-ai"
    set "TARGET_KIND=workbuddy-ai"
    goto :do_install
)
if "%CHOICE%"=="4" goto :ask_custom_dir
if "%CHOICE%"=="0" goto :eof
echo.
echo Invalid choice.
pause
goto :menu

:ask_custom_dir
echo.
echo Enter target config dir (the folder containing auth), e.g. C:\Users\Bob\.workbuddy
set "TARGET_DIR="
set /p "TARGET_DIR=Target dir: "
if not defined TARGET_DIR (
    echo No directory entered.
    pause
    goto :menu
)
set "TARGET_DIR=%TARGET_DIR:"=%"
set "TARGET_KIND=custom"
goto :do_install

:usage
echo Usage:
echo   %~nx0 export
echo   %~nx0 install [target config dir]
echo.
echo Default target dir: %%USERPROFILE%%\.workbuddy
exit /b 0

rem ============================================================
rem Export
rem ============================================================
:do_export
echo.
set "SRC_DIR=%USERPROFILE%\.workbuddy"
set "SRC_AUTH=%SRC_DIR%\auth\workbuddy-desktop.info"

if not exist "%SRC_AUTH%" (
    echo [ERROR] Source auth file not found:
    echo         %SRC_AUTH%
    echo         Make sure WorkBuddy is logged in on this PC.
    pause
    exit /b 1
)

if not exist "%BACKUP_DIR%\auth" mkdir "%BACKUP_DIR%\auth" >nul 2>&1
copy /Y "%SRC_AUTH%" "%BACKUP_AUTH%" >nul
if errorlevel 1 (
    echo [ERROR] Export failed, cannot write:
    echo         %BACKUP_AUTH%
    pause
    exit /b 1
)

if exist "%SRC_DIR%\keyblob" copy /Y "%SRC_DIR%\keyblob" "%BACKUP_DIR%\keyblob" >nul 2>&1

echo [OK] Exported login credential to:
echo      %BACKUP_DIR%
echo.
echo Next: copy this script folder (including workbuddy-login-backup)
echo to the target PC, then run this script and choose Install.
if /i "%~1"=="export" exit /b 0
pause
goto :menu

:do_install_arg
if not "%~2"=="" (
    set "TARGET_DIR=%~2"
    set "TARGET_KIND=custom"
) else (
    set "TARGET_DIR=%USERPROFILE%\.workbuddy"
    set "TARGET_KIND=workbuddy"
)

rem ============================================================
rem Install
rem ============================================================
:do_install
echo.
if not exist "%BACKUP_AUTH%" (
    echo [ERROR] Backup file not found:
    echo         %BACKUP_AUTH%
    echo         Run this script on the source PC and choose Export first.
    pause
    exit /b 1
)
if not defined TARGET_DIR (
    echo [ERROR] Target config dir not specified.
    pause
    exit /b 1
)

set "TARGET_AUTH=%TARGET_DIR%\auth\workbuddy-desktop.info"
set "TARGET_LOGOUT=%TARGET_DIR%\auth\workbuddy-desktop.info.logged-out"

echo Target config dir: %TARGET_DIR%
echo.

echo [1/5] Stopping WorkBuddy processes...
for %%P in (WorkBuddy.exe WorkBuddy-app.exe WorkBuddyUpdateService.exe "WorkBuddy AI.exe" workbuddy-editor-sdk-supervisor.exe) do (
    taskkill /F /IM %%P >nul 2>&1
)
timeout /t 1 /nobreak >nul

echo [2/5] Backing up existing target login file...
if not exist "%TARGET_DIR%\auth" mkdir "%TARGET_DIR%\auth" >nul 2>&1
if exist "%TARGET_AUTH%" (
    copy /Y "%TARGET_AUTH%" "%TARGET_AUTH%.bak" >nul
    if errorlevel 1 (
        echo [ERROR] Cannot back up target file, check permissions:
        echo         %TARGET_AUTH%
        pause
        exit /b 1
    )
    echo       Backup saved as: %TARGET_AUTH%.bak
) else (
    echo       No existing login file, skip backup.
)

echo [3/5] Writing new login credential...
copy /Y "%BACKUP_AUTH%" "%TARGET_AUTH%" >nul
if errorlevel 1 (
    echo [ERROR] Write failed. Check permissions or make sure WorkBuddy is closed.
    pause
    exit /b 1
)

echo [4/5] Removing logout marker...
if exist "%TARGET_LOGOUT%" del /F /Q "%TARGET_LOGOUT%" >nul 2>&1

echo [5/5] Starting WorkBuddy...
set "STARTED=0"
if /i "%TARGET_KIND%"=="workbuddy-ai" (
    if exist "%LOCALAPPDATA%\Programs\WorkBuddy AI\WorkBuddy AI.exe" (
        start "" "%LOCALAPPDATA%\Programs\WorkBuddy AI\WorkBuddy AI.exe"
        set "STARTED=1"
    )
) else (
    if exist "%LOCALAPPDATA%\Programs\WorkBuddy\WorkBuddy.exe" (
        start "" "%LOCALAPPDATA%\Programs\WorkBuddy\WorkBuddy.exe"
        set "STARTED=1"
    )
)
if "%STARTED%"=="0" (
    echo       Program not found automatically. Start target WorkBuddy manually.
)

echo.
echo [OK] Login credential installed:
echo      %TARGET_AUTH%
echo.
echo Tip: If target version differs too much and asks to login again,
echo      login normally once on target and retry.
if not "%~1"=="" exit /b 0
pause
goto :menu
