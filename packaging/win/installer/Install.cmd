@echo off
rem BOUNCE setup: per-user install, no admin needed. Double-click from the unzipped folder.
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1" %*
set RC=%ERRORLEVEL%
if not "%RC%"=="0" pause
exit /b %RC%
