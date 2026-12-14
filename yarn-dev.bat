@echo off
setlocal
title Yarn test copy (dist-dev)
cd /d "%~dp0"

rem =====================================================================
rem  Builds a TEST copy of Yarn into dist-dev\ (next to this script):
rem    dist-dev\yarn-host.exe   the helper, answering only to the test add-on
rem    dist-dev\yile.exe        this Yile, for dragging downloads out
rem                             (yile --drag); the helper uses the Yile
rem                             next to it, not an older installed one
rem    dist-dev\extension\      "Yarn (dev)", to load in about:debugging
rem  and registers dist-dev\yarn-host.exe with Firefox as "yarn_host_dev"
rem  (one HKCU registry key, no admin rights). The installed Yarn is left alone.
rem
rem  The test add-on uses Reynard's and Niffler's test copies (their own
rem  setup.bat) whenever those are set up, and then ignores the everyday
rem  Reynard and Niffler entirely; without them it uses the everyday ones.
rem
rem  yarn-dev.bat remove   takes the test copy away again.
rem =====================================================================

set "DEV_EXT_ID=yarn-dev@yile-yamakoira"
set "DEV_HOST=yarn_host_dev"

if /I "%~1"=="remove" goto :remove

echo == Building the test yarn-host and Yile ==
set "YARN_EXT_ID=%DEV_EXT_ID%"
cargo build --bin yarn-host --bin yile
if errorlevel 1 goto :fail
set "YARN_EXT_ID="

if not exist dist-dev mkdir dist-dev
copy /y target\debug\yarn-host.exe dist-dev\yarn-host.exe >nul
if errorlevel 1 goto :busy
copy /y target\debug\yile.exe dist-dev\yile.exe >nul
if errorlevel 1 goto :busy

echo == Making the test add-on ==
if exist dist-dev\extension rmdir /s /q dist-dev\extension
xcopy /E /I /Q /Y yarn\extension dist-dev\extension >nul
if errorlevel 1 goto :fail
del /q dist-dev\extension\icons\make-icons.py 2>nul
powershell -NoProfile -Command "$p = (Resolve-Path 'dist-dev\extension\manifest.json').Path; $m = Get-Content -Raw -LiteralPath $p | ConvertFrom-Json; $m.name = 'Yarn (dev)'; $m.browser_action.default_title = 'Yarn (dev)'; $m.browser_specific_settings.gecko.id = $env:DEV_EXT_ID; [IO.File]::WriteAllText($p, ($m | ConvertTo-Json -Depth 10), (New-Object Text.UTF8Encoding $false))"
if errorlevel 1 goto :fail

echo == Registering the test helper with Firefox ==
powershell -NoProfile -Command "$exe = (Resolve-Path 'dist-dev\yarn-host.exe').Path; $m = [ordered]@{ name=$env:DEV_HOST; description='Yarn helper (test copy)'; path=$exe; type='stdio'; allowed_extensions=@($env:DEV_EXT_ID) }; [IO.File]::WriteAllText((Join-Path $PWD ('dist-dev\' + $env:DEV_HOST + '.json')), ($m | ConvertTo-Json), (New-Object Text.UTF8Encoding $false))"
if errorlevel 1 goto :fail
reg add "HKCU\Software\Mozilla\NativeMessagingHosts\%DEV_HOST%" /ve /t REG_SZ /d "%~dp0dist-dev\%DEV_HOST%.json" /f >nul
if errorlevel 1 goto :fail

echo.
for /f "delims=" %%L in ('dist-dev\yarn-host.exe version') do echo %%L
echo.
echo Test copy ready. In Firefox open about:debugging#/runtime/this-firefox,
echo choose "Load Temporary Add-on" and pick dist-dev\extension\manifest.json
echo It shows up as "Yarn (dev)". After changes: run this again, then press Reload there.
echo For Reynard / Niffler test lists, run their setup.bat (0.8.10 / 0.5.8 or newer) too.
pause
exit /b 0

:remove
reg delete "HKCU\Software\Mozilla\NativeMessagingHosts\%DEV_HOST%" /f >nul 2>nul
if exist dist-dev rmdir /s /q dist-dev
echo The Yarn test copy is gone (remove "Yarn (dev)" in about:debugging too, if it's still loaded).
pause
exit /b 0

:busy
echo.
echo Couldn't replace dist-dev\yarn-host.exe: Firefox is probably talking to it right now.
echo Close the Yarn popup (and a Yile drag window) and run this again in a moment.
pause
exit /b 1

:fail
echo.
echo Something went wrong (see above).
pause
exit /b 1
