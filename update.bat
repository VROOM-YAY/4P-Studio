@echo off
rem 4P Studio - one-click build + update.
rem   update.bat    builds the app and the installer into dist\ and updates the installed copy
setlocal
title 4P Studio - build
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0tools\package.ps1"
set "CODE=%ERRORLEVEL%"
echo.
if "%CODE%"=="0" (echo All good.) else (echo Finished with errors - see above.)
echo.
pause
exit /b %CODE%
