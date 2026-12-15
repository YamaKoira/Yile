@echo off
setlocal
title Give folders back to Explorer

:: make-default.bat only added keys under your own account (HKCU); deleting them lets
:: Windows' own machine-wide entries take over again.
call :restore Directory
call :restore Drive

echo.
echo Folders and drives open in Explorer again.
if /I not "%~1"=="/silent" pause
exit /b 0

:restore
reg delete "HKCU\Software\Classes\%~1\shell\open" /f >nul 2>&1
reg delete "HKCU\Software\Classes\%~1\shell" /ve /f >nul 2>&1
exit /b 0
