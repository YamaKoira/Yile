@echo off
setlocal
title Yile Installer

:: Per-user install: no administrator prompt. Everything goes under your own profile and HKCU.
set "INSTALL_DIR=%LOCALAPPDATA%\Programs\Yile"
set "SOURCE_DIR=%~dp0"
set "SOURCE_EXE=%SOURCE_DIR%yile.exe"

if not exist "%SOURCE_EXE%" (
    echo ERROR: yile.exe must be beside install.bat.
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

if not exist "%INSTALL_DIR%" (
    mkdir "%INSTALL_DIR%"
    if errorlevel 1 goto failed
)

copy /Y "%SOURCE_EXE%" "%INSTALL_DIR%\yile.exe" >nul
if errorlevel 1 goto failed

:: Keep the helper scripts next to the program so they can be run from there later.
for %%S in (install.bat uninstall.bat make-default.bat restore-default.bat) do (
    if exist "%SOURCE_DIR%%%S" copy /Y "%SOURCE_DIR%%%S" "%INSTALL_DIR%\%%S" >nul
)

:: Yarn's helper (the Firefox add-on talks to it): copied beside yile.exe and registered with Firefox.
if not exist "%SOURCE_DIR%yarn-host.exe" goto no_yarn
copy /Y "%SOURCE_DIR%yarn-host.exe" "%INSTALL_DIR%\yarn-host.exe" >nul
if errorlevel 1 (
    echo WARNING: couldn't copy yarn-host.exe ^(is Firefox using it right now? try again in a moment^).
    goto no_yarn
)
powershell -NoProfile -Command "$m = [ordered]@{ name='yarn_host'; description='Yarn (Firefox downloads to Yile)'; path=(Join-Path $env:INSTALL_DIR 'yarn-host.exe'); type='stdio'; allowed_extensions=@('yarn@yile-yamakoira') }; [IO.File]::WriteAllText((Join-Path $env:INSTALL_DIR 'yarn_host.json'), ($m | ConvertTo-Json), (New-Object Text.UTF8Encoding $false))"
reg add "HKCU\Software\Mozilla\NativeMessagingHosts\yarn_host" /ve /t REG_SZ /d "%INSTALL_DIR%\yarn_host.json" /f >nul
echo Yarn's helper is registered with Firefox.
:no_yarn

:: Optional extras shipped beside the installer.
if exist "%SOURCE_DIR%ffmpeg.exe" copy /Y "%SOURCE_DIR%ffmpeg.exe" "%INSTALL_DIR%\ffmpeg.exe" >nul
if exist "%SOURCE_DIR%Templates" xcopy /E /I /Y /Q "%SOURCE_DIR%Templates" "%INSTALL_DIR%\Templates" >nul
:: Yile tints its own icons to a folder's colour now: the coloured copies older versions installed go.
if exist "%INSTALL_DIR%\Icons\Yile" for %%K in (red orange yellow green teal blue purple pink white) do del /S /Q "%INSTALL_DIR%\Icons\Yile\*.%%K.png" >nul 2>&1
if exist "%SOURCE_DIR%Icons" xcopy /E /I /Y /Q "%SOURCE_DIR%Icons" "%INSTALL_DIR%\Icons" >nul

:: Let Win+R and the shell find "yile".
reg add "HKCU\Software\Microsoft\Windows\CurrentVersion\App Paths\yile.exe" /ve /t REG_SZ /d "%INSTALL_DIR%\yile.exe" /f >nul
reg add "HKCU\Software\Microsoft\Windows\CurrentVersion\App Paths\yile.exe" /v Path /t REG_SZ /d "%INSTALL_DIR%" /f >nul

:: "Open in Yile" in the right-click menu of folders, folder backgrounds and drives.
call :verb "Directory\shell\Yile"
reg add "HKCU\Software\Classes\Directory\shell\Yile\command" /ve /t REG_SZ /d "\"%INSTALL_DIR%\yile.exe\" \"%%1\"" /f >nul
call :verb "Directory\Background\shell\Yile"
reg add "HKCU\Software\Classes\Directory\Background\shell\Yile\command" /ve /t REG_SZ /d "\"%INSTALL_DIR%\yile.exe\" \"%%V\"" /f >nul
call :verb "Drive\shell\Yile"
reg add "HKCU\Software\Classes\Drive\shell\Yile\command" /ve /t REG_SZ /d "\"%INSTALL_DIR%\yile.exe\" \"%%1\"" /f >nul
:: (%%1 / %%V are written directly here on purpose: passing them through "call" expands them to nothing.)

:: Start Menu shortcut.
powershell -NoProfile -ExecutionPolicy Bypass -Command ^
 "$s=(New-Object -ComObject WScript.Shell).CreateShortcut((Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Yile.lnk')); $s.TargetPath='%INSTALL_DIR%\yile.exe'; $s.WorkingDirectory='%INSTALL_DIR%'; $s.Description='Yile file manager'; $s.IconLocation='%INSTALL_DIR%\yile.exe,0'; $s.Save()"
if errorlevel 1 goto failed

echo.
echo Yile was installed to %INSTALL_DIR%.
echo.
echo Making Yile the default file manager means folders opened from other programs
echo (and double-clicked in places that use the system default) open in Yile.
echo Windows itself (Win+E, the taskbar) keeps using Explorer. You can undo this any
echo time with restore-default.bat.
echo.
choice /C YN /M "Make Yile the default file manager now"
if errorlevel 2 goto done
call "%INSTALL_DIR%\make-default.bat" /silent

:done
echo.
echo Done. Open Start and search for Yile.
if exist "%ProgramFiles%\Yile\yile.exe" (
    echo.
    echo An older Yile is still in %ProgramFiles%\Yile. Its uninstall.bat there
    echo ^(the old one, it asks for administrator rights^) removes it.
)
echo.
pause
exit /b 0

:verb
reg add "HKCU\Software\Classes\%~1" /ve /t REG_SZ /d "Open in Yile" /f >nul
reg add "HKCU\Software\Classes\%~1" /v Icon /t REG_SZ /d "%INSTALL_DIR%\yile.exe,0" /f >nul
exit /b 0

:failed
echo.
echo ERROR: Installation did not complete successfully.
echo Check permissions and try again.
pause
exit /b 1
