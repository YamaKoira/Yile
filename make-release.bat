@echo off
setlocal
cd /d "%~dp0"

cargo build --release
set "BUILD_EXIT=%ERRORLEVEL%"

if "%BUILD_EXIT%"=="0" (
    echo.
    echo Build completed successfully.
) else (
    echo.
    echo Build failed with exit code %BUILD_EXIT%.
)

echo.
pause
exit /b %BUILD_EXIT%
