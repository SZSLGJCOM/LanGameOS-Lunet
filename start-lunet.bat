@echo off
setlocal EnableExtensions DisableDelayedExpansion
rem cmd.exe inherits PowerShell 7's module path; Windows PowerShell needs its own core modules first.
set "PSModulePath=%SystemRoot%\System32\WindowsPowerShell\v1.0\Modules;%PSModulePath%"
if not "%~2"=="" goto :usage
if "%~1"=="" goto :run
if /I "%~1"=="--dry-run" goto :dry_run

:usage
echo Usage: %~nx0 [--dry-run]
exit /b 2

:run
powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\start-lunet-development.ps1"
set "LUNET_EXIT=%ERRORLEVEL%"
if "%LUNET_EXIT%"=="0" exit /b 0
echo Lunet startup failed. Review the error above.
pause
exit /b %LUNET_EXIT%

:dry_run
powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%~dp0scripts\start-lunet-development.ps1" -DryRun
exit /b %ERRORLEVEL%
