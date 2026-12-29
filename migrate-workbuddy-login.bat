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
title WorkBuddy 登录凭据迁移工具

rem ============================================================
rem  WorkBuddy 登录凭据迁移工具
rem
rem  使用方法：
rem    双击运行并按菜单操作
rem    或运行：
rem      migrate-workbuddy-login.bat export
rem      migrate-workbuddy-login.bat install [目标配置目录]
rem
rem  说明：
rem    - 导出只复制登录凭据文件，不包含设备 ID
rem    - 导入前会先结束目标 WorkBuddy 相关进程
rem    - 目标原有登录文件会备份为 .bak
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
echo            WorkBuddy 登录凭据迁移工具
echo ============================================================
echo.
echo   备份目录: %BACKUP_DIR%
if exist "%BACKUP_AUTH%" (
    echo   当前状态: 已找到备份，可以导入
) else (
    echo   当前状态: 未找到备份，请先在源电脑上导出
)
echo.
echo   [1] 导出本机登录状态（创建备份）
echo   [2] 导入到 WorkBuddy     (.workbuddy)
echo   [3] 导入到 WorkBuddy AI  (.workbuddy-ai)
echo   [4] 导入到自定义配置目录
echo   [0] 退出
echo.
set "CHOICE="
set /p "CHOICE=请选择: "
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
echo 无效的选择。
pause
goto :menu

:ask_custom_dir
echo.
echo 请输入目标配置目录（包含 auth 文件夹的那个目录），例如 C:\Users\Bob\.workbuddy
set "TARGET_DIR="
set /p "TARGET_DIR=目标目录: "
if not defined TARGET_DIR (
    echo 未输入目录。
    pause
    goto :menu
)
set "TARGET_DIR=%TARGET_DIR:"=%"
set "TARGET_KIND=custom"
goto :do_install

:usage
echo 用法:
echo   %~nx0 export
echo   %~nx0 install [目标配置目录]
echo.
echo 默认目标目录: %%USERPROFILE%%\.workbuddy
exit /b 0

rem ============================================================
rem 导出
rem ============================================================
:do_export
echo.
set "SRC_DIR=%USERPROFILE%\.workbuddy"
set "SRC_AUTH=%SRC_DIR%\auth\workbuddy-desktop.info"

if not exist "%SRC_AUTH%" (
    echo [错误] 找不到源登录文件:
    echo        %SRC_AUTH%
    echo        请确认本机 WorkBuddy 已登录。
    pause
    exit /b 1
)

if not exist "%BACKUP_DIR%\auth" mkdir "%BACKUP_DIR%\auth" >nul 2>&1
copy /Y "%SRC_AUTH%" "%BACKUP_AUTH%" >nul
if errorlevel 1 (
    echo [错误] 导出失败，无法写入:
    echo        %BACKUP_AUTH%
    pause
    exit /b 1
)

if exist "%SRC_DIR%\keyblob" copy /Y "%SRC_DIR%\keyblob" "%BACKUP_DIR%\keyblob" >nul 2>&1

echo [成功] 登录凭据已导出到:
echo        %BACKUP_DIR%
echo.
echo 下一步: 把这个脚本所在文件夹（连同 workbuddy-login-backup）
echo 复制到目标电脑，然后运行本脚本并选择“导入”。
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
rem 导入
rem ============================================================
:do_install
echo.
if not exist "%BACKUP_AUTH%" (
    echo [错误] 找不到备份文件:
    echo        %BACKUP_AUTH%
    echo        请先在源电脑上运行本脚本并选择“导出”。
    pause
    exit /b 1
)
if not defined TARGET_DIR (
    echo [错误] 未指定目标配置目录。
    pause
    exit /b 1
)

set "TARGET_AUTH=%TARGET_DIR%\auth\workbuddy-desktop.info"
set "TARGET_LOGOUT=%TARGET_DIR%\auth\workbuddy-desktop.info.logged-out"

echo 目标配置目录: %TARGET_DIR%
echo.

echo [1/5] 正在结束 WorkBuddy 进程...
for %%P in (WorkBuddy.exe WorkBuddy-app.exe WorkBuddyUpdateService.exe "WorkBuddy AI.exe" workbuddy-editor-sdk-supervisor.exe) do (
    taskkill /F /IM %%P >nul 2>&1
)
timeout /t 1 /nobreak >nul

echo [2/5] 正在备份目标原有登录文件...
if not exist "%TARGET_DIR%\auth" mkdir "%TARGET_DIR%\auth" >nul 2>&1
if exist "%TARGET_AUTH%" (
    copy /Y "%TARGET_AUTH%" "%TARGET_AUTH%.bak" >nul
    if errorlevel 1 (
        echo [错误] 无法备份目标文件，请检查权限:
        echo        %TARGET_AUTH%
        pause
        exit /b 1
    )
    echo        备份已保存为: %TARGET_AUTH%.bak
) else (
    echo        没有原有登录文件，跳过备份。
)

echo [3/5] 正在写入新的登录凭据...
copy /Y "%BACKUP_AUTH%" "%TARGET_AUTH%" >nul
if errorlevel 1 (
    echo [错误] 写入失败，请检查权限或确认 WorkBuddy 已关闭。
    pause
    exit /b 1
)

echo [4/5] 正在删除登出标记...
if exist "%TARGET_LOGOUT%" del /F /Q "%TARGET_LOGOUT%" >nul 2>&1

echo [5/5] 正在启动 WorkBuddy...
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
    echo        未自动找到程序入口，请手动启动目标 WorkBuddy。
)

echo.
echo [成功] 登录凭据已导入:
echo        %TARGET_AUTH%
echo.
echo 提示: 如果目标版本差异较大仍要求登录，
echo       请先在目标端正常登录一次再重试。
if not "%~1"=="" exit /b 0
pause
goto :menu
