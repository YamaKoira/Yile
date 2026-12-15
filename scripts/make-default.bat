@echo off
setlocal
title Make Yile the default file manager

set "INSTALL_DIR=%LOCALAPPDATA%\Programs\Yile"

if not exist "%INSTALL_DIR%\yile.exe" (
    echo Yile is not installed. Run install.bat first.
    pause
    exit /b 1
)

:: Only your own account (HKCU), no administrator prompt. HKCU wins over the machine-wide
:: Explorer entries, so nothing of Windows' own is changed or needs a backup:
:: restore-default.bat just deletes these keys again. Classes\Folder is left alone on purpose
:: (it also covers virtual folders like the Control Panel, which stay with Explorer).
call :takeover Directory
call :takeover Drive

echo.
echo Yile now opens folders and drives that other programs open.
echo Run restore-default.bat to go back to Explorer.
if /I not "%~1"=="/silent" pause
exit /b 0

:takeover
reg add "HKCU\Software\Classes\%~1\shell" /ve /t REG_SZ /d "open" /f >nul
reg add "HKCU\Software\Classes\%~1\shell\open\command" /ve /t REG_SZ /d "\"%INSTALL_DIR%\yile.exe\" \"%%1\"" /f >nul
exit /b 0
