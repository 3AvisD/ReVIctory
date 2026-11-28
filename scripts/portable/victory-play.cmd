@echo off
rem Starts the game through VIctory with the settings of scripts\play.ps1 -Fast -Stream.
rem Put victory.exe and the victory-*.cmd files in the game's folder (next to
rem game_scarlett_master.exe) and run this. A log is written to victory-logs\.
rem   victory-play.cmd raytracing    also turns the title's ray tracing on (slower)
setlocal
if not exist "%~dp0victory.exe" (
    echo victory.exe is not in this folder.
    pause
    exit /b 1
)
if not exist "%~dp0game_scarlett_master.exe" (
    echo game_scarlett_master.exe is not in this folder: put these files in the game's folder.
    pause
    exit /b 1
)
call "%~dp0victory-settings.cmd"
if /i "%~1"=="raytracing" set VICTORY_BVH_BUILDER=1

for /f %%i in ('powershell -NoProfile -Command "Get-Date -Format yyyyMMdd-HHmmss"') do set "STAMP=%%i"
if not exist "%~dp0victory-logs" mkdir "%~dp0victory-logs"
set "VICTORY_LOG_FILE=%~dp0victory-logs\play-%STAMP%.log"
echo Log: %VICTORY_LOG_FILE%

pushd "%~dp0"
"%~dp0victory.exe" run "%~dp0game_scarlett_master.exe" --execute
set "CODE=%ERRORLEVEL%"
popd
echo victory.exe ended with code %CODE% (0 is normal).
>>"%VICTORY_LOG_FILE%" echo victory-play.cmd: victory.exe exited with %CODE%
pause
endlocal
