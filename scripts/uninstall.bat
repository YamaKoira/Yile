@echo off
setlocal
title Yile Uninstaller

set "INSTALL_DIR=%ProgramFiles%\Yile"

:: Request administrator privileges.
net session >nul 2>&1
if errorlevel 1 (
    powershell -NoProfile -Command "Start-Process -FilePath '%ComSpec%' -ArgumentList '/c """"%~f0""""' -Verb RunAs"
    exit /b
)

if not exist "%INSTALL_DIR%\yile.exe" (
    echo Yile installation was not found.
    pause
    exit /b 1
)

set "YILE_RUNNING="
for /f "tokens=1 delims=," %%A in ('tasklist /FI "IMAGENAME eq yile.exe" /FO CSV /NH') do (
    if /I "%%~A"=="yile.exe" set "YILE_RUNNING=1"
)
if not defined YILE_RUNNING goto yile_closed
:: Ask Yile to close normally first (like clicking X), so the open tabs are saved; force it only if it won't.
echo Closing Yile...
taskkill /IM yile.exe >nul 2>&1
set /a YILE_WAIT=0
:wait_yile
tasklist /FI "IMAGENAME eq yile.exe" /NH 2>nul | find /I "yile.exe" >nul
if errorlevel 1 goto yile_closed
set /a YILE_WAIT+=1
if %YILE_WAIT% GEQ 10 goto force_yile
ping -n 2 127.0.0.1 >nul
goto wait_yile
:force_yile
echo Yile didn't close by itself; closing it forcefully.
taskkill /F /IM yile.exe >nul 2>&1
ping -n 2 127.0.0.1 >nul
:yile_closed

echo.
echo This will remove Yile from:
echo %INSTALL_DIR%
echo.
choice /C YN /M "Uninstall Yile"
if errorlevel 2 exit /b 0

:: Give folders back to Explorer first if Yile was the default.
if exist "%INSTALL_DIR%\restore-default.bat" call "%INSTALL_DIR%\restore-default.bat" /silent

reg delete "HKLM\Software\Microsoft\Windows\CurrentVersion\App Paths\yile.exe" /f >nul 2>&1
reg delete "HKLM\Software\Mozilla\NativeMessagingHosts\yarn_host" /f >nul 2>&1
reg delete "HKLM\Software\Classes\Directory\shell\Yile" /f >nul 2>&1
reg delete "HKLM\Software\Classes\Directory\Background\shell\Yile" /f >nul 2>&1
reg delete "HKLM\Software\Classes\Drive\shell\Yile" /f >nul 2>&1
del /f /q "%ProgramData%\Microsoft\Windows\Start Menu\Programs\Yile.lnk" >nul 2>&1

echo.
choice /C YN /M "Also delete your Yile settings, session and bookmarks"
if not errorlevel 2 rmdir /s /q "%APPDATA%\Yama\Yile" >nul 2>&1

:: A separate process removes the installation directory, including this running script.
set "CLEANUP=%TEMP%\YileCleanup-%RANDOM%.bat"
(
    echo @echo off
    echo timeout /t 2 /nobreak ^>nul
    echo rmdir /s /q "%INSTALL_DIR%"
    echo del /f /q "%%~f0"
) > "%CLEANUP%"

start "" /b "%ComSpec%" /c ""%CLEANUP%""

echo.
echo Yile has been unregistered and removal has started.
echo (Thumbnail caches in .yuva folders on your drives are left alone.)
echo.
exit /b 0
