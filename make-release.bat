@echo off
setlocal
cd /d "%~dp0"

:: Never let a test build (yarn-dev.bat) leak into a release.
set "YARN_EXT_ID="

cargo build --release
set "BUILD_EXIT=%ERRORLEVEL%"

if "%BUILD_EXIT%"=="0" (
    echo.
    echo Build completed successfully: target\release\yile.exe and target\release\yarn-host.exe
    call :pack_yarn
) else (
    echo.
    echo Build failed with exit code %BUILD_EXIT%.
)

echo.
pause
exit /b %BUILD_EXIT%

:: The Yarn add-on as a zip, to load in Firefox or sign on addons.mozilla.org (unlisted).
:pack_yarn
set "VER="
for /f "delims=" %%V in ('powershell -NoProfile -Command "(Get-Content -Raw -LiteralPath yarn\extension\manifest.json | ConvertFrom-Json).version"') do set "VER=%%V"
if not defined VER exit /b 0
del /q "target\release\Yarn-extension-*.zip" 2>nul
tar.exe -a -c -f "target\release\Yarn-extension-%VER%.zip" -C yarn\extension --exclude make-icons.py .
if errorlevel 1 (echo Packing the Yarn add-on failed.) else (echo Yarn add-on: target\release\Yarn-extension-%VER%.zip)
exit /b 0
