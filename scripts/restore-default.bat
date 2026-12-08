@echo off
setlocal
title Give folders back to Explorer

set "INSTALL_DIR=%ProgramFiles%\Yile"
set "BACKUP=%INSTALL_DIR%\backup"

:: Request administrator privileges.
net session >nul 2>&1
if errorlevel 1 (
    powershell -NoProfile -Command "Start-Process -FilePath '%ComSpec%' -ArgumentList '/c """"%~f0""""' -Verb RunAs"
    exit /b
)

call :restore Directory
call :restore Drive

echo.
echo Folders and drives open in Explorer again.
if /I not "%~1"=="/silent" pause
exit /b 0

:restore
if exist "%BACKUP%\%~1-open.reg" (
    reg delete "HKLM\Software\Classes\%~1\shell\open" /f >nul 2>&1
    reg import "%BACKUP%\%~1-open.reg" >nul 2>&1
    del /f /q "%BACKUP%\%~1-open.reg" >nul 2>&1
) else if exist "%BACKUP%\%~1-open.none" (
    reg delete "HKLM\Software\Classes\%~1\shell\open" /f >nul 2>&1
    del /f /q "%BACKUP%\%~1-open.none" >nul 2>&1
)
exit /b 0
