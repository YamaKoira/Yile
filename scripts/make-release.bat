@echo off
setlocal
cd /d "%~dp0\.."

cargo build --release
if errorlevel 1 goto failed

if exist release rmdir /s /q release
mkdir release
copy /Y target\release\yile.exe release\ >nul
for %%S in (install.bat uninstall.bat make-default.bat restore-default.bat) do copy /Y scripts\%%S release\ >nul
copy /Y README.md release\ >nul
if exist Templates xcopy /E /I /Y /Q Templates release\Templates >nul

echo.
echo Release folder ready: %CD%\release
echo Run release\install.bat to install it.
echo.
pause
exit /b 0

:failed
echo.
echo Build failed.
pause
exit /b 1
