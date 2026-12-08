@echo off
setlocal
title Make Yile the default file manager

set "INSTALL_DIR=%ProgramFiles%\Yile"
set "BACKUP=%INSTALL_DIR%\backup"

:: Request administrator privileges.
net session >nul 2>&1
if errorlevel 1 (
    powershell -NoProfile -Command "Start-Process -FilePath '%ComSpec%' -ArgumentList '/c """"%~f0""""' -Verb RunAs"
    exit /b
)

if not exist "%INSTALL_DIR%\yile.exe" (
    echo Yile is not installed. Run install.bat first.
    pause
    exit /b 1
)

if not exist "%BACKUP%" mkdir "%BACKUP%"

:: Remember what was there, once, so restore-default.bat can put it back exactly.
call :backup Directory
call :backup Drive

call :takeover Directory
call :takeover Drive

echo.
echo Yile now opens folders and drives that other programs open.
echo Run restore-default.bat to go back to Explorer.
if /I not "%~1"=="/silent" pause
exit /b 0

:backup
if exist "%BACKUP%\%~1-open.reg" exit /b 0
if exist "%BACKUP%\%~1-open.none" exit /b 0
reg query "HKLM\Software\Classes\%~1\shell\open" >nul 2>&1
if errorlevel 1 (
    echo none>"%BACKUP%\%~1-open.none"
) else (
    reg export "HKLM\Software\Classes\%~1\shell\open" "%BACKUP%\%~1-open.reg" /y >nul
)
exit /b 0

:takeover
reg add "HKLM\Software\Classes\%~1\shell\open\command" /ve /t REG_SZ /d "\"%INSTALL_DIR%\yile.exe\" \"%%1\"" /f >nul
reg delete "HKLM\Software\Classes\%~1\shell\open\command" /v DelegateExecute /f >nul 2>&1
exit /b 0
