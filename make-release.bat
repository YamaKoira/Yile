@echo off
setlocal
cd /d "%~dp0"

rem =====================================================================
rem  Builds a ready-to-install release\ folder:
rem    yile.exe, yarn-host.exe          the programs
rem    install.bat, uninstall.bat,
rem    make-default.bat, restore-default.bat
rem    Yarn-extension-VERSION.zip       the Firefox add-on (sign it on addons.mozilla.org)
rem    README.md, Templates\ and Icons\ (if there are)
rem  Run release\install.bat to install.
rem =====================================================================

:: Never let a test build (yarn-dev.bat) leak into a release.
set "YARN_EXT_ID="

cargo build --release
if errorlevel 1 goto failed

if exist release rmdir /s /q release
mkdir release
copy /Y target\release\yile.exe release\ >nul
if errorlevel 1 goto failed
copy /Y target\release\yarn-host.exe release\ >nul
if errorlevel 1 goto failed
for %%S in (install.bat uninstall.bat make-default.bat restore-default.bat) do copy /Y scripts\%%S release\ >nul
copy /Y README.md release\ >nul
if exist Templates xcopy /E /I /Y /Q Templates release\Templates >nul
if exist Icons xcopy /E /I /Y /Q Icons release\Icons >nul

:: The Yarn add-on as a zip, to load in Firefox or sign on addons.mozilla.org (unlisted).
set "VER="
for /f "delims=" %%V in ('powershell -NoProfile -Command "(Get-Content -Raw -LiteralPath yarn\extension\manifest.json | ConvertFrom-Json).version"') do set "VER=%%V"
if defined VER (
    tar.exe -a -c -f "release\Yarn-extension-%VER%.zip" -C yarn\extension --exclude make-icons.py .
    if errorlevel 1 echo Packing the Yarn add-on failed.
)

echo.
echo Release folder ready: %CD%\release
dir /b release
echo.
echo Run release\install.bat to install it.
echo.
pause
exit /b 0

:failed
echo.
echo Build failed.
pause
exit /b 1
