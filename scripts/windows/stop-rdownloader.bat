@echo off
rem Portable test stopper. Usage: stop-rdownloader.bat [all^|server^|capture]
rem The server is first asked to stop over its API ("rdownloader.exe stop", RD-180-02), which waits
rem until its queue is saved; a process that is still there afterwards gets a normal termination
rem and is killed after 10 more seconds.
setlocal
rem Seconds for that stop. The service ends by itself within STOP_DEADLINE
rem (crates/rdownloader/src/serve_stop.rs); scripts/tests/stop-wait.sh holds this number above it.
set "SERVICE_WAIT=70"
cd /d "%~dp0"
rem The PID files of an installed copy live with its data, as in start-rdownloader.bat.
set "RD_HOME=%~dp0"
if exist "%~dp0install-kind" set "RD_HOME=%LOCALAPPDATA%\rDownloader\"
set "MODE=%~1"
if not defined MODE set "MODE=all"
if /I not "%MODE%"=="all" if /I not "%MODE%"=="server" if /I not "%MODE%"=="capture" (
    echo Usage: %~nx0 [all^|server^|capture]
    exit /b 2
)

if /I "%MODE%"=="all" call :stop_process rdownloader-capture.exe
if /I "%MODE%"=="capture" call :stop_process rdownloader-capture.exe
if /I "%MODE%"=="all" call :stop_process rdownloader.exe
if /I "%MODE%"=="server" call :stop_process rdownloader.exe
exit /b 0

:stop_process
if /I "%~1"=="rdownloader.exe" if exist "%~dp0rdownloader.exe" (
    echo Asking rdownloader.exe to save its queue and stop, waiting %SERVICE_WAIT% seconds at most ...
    "%~dp0rdownloader.exe" stop --wait %SERVICE_WAIT%
)
set "RD_STOP_EXE=%~dp0%~1"
set "RD_STOP_NAME=%~n1"
set "RD_STOP_PID=%RD_HOME%run\%~n1.pid"
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command ^
  "$ErrorActionPreference = 'SilentlyContinue'; $exe = [IO.Path]::GetFullPath($env:RD_STOP_EXE); function Test-ExactProcess($candidate) { if ($null -eq $candidate) { return $false }; try { return [IO.Path]::GetFullPath($candidate.Path) -ieq $exe } catch { return $false } }; $process = $null; if (Test-Path -LiteralPath $env:RD_STOP_PID) { $stored = 0; if ([int]::TryParse(([IO.File]::ReadAllText($env:RD_STOP_PID).Trim()), [ref]$stored)) { $candidate = Get-Process -Id $stored -ErrorAction SilentlyContinue; if (Test-ExactProcess $candidate) { $process = $candidate } } }; if ($null -eq $process) { $process = Get-Process -Name $env:RD_STOP_NAME -ErrorAction SilentlyContinue | Where-Object { Test-ExactProcess $_ } | Select-Object -First 1 }; if ($null -eq $process) { Remove-Item -LiteralPath $env:RD_STOP_PID -Force -ErrorAction SilentlyContinue; Write-Output ($env:RD_STOP_NAME + '.exe is not running.'); exit 0 }; $processId = $process.Id; Write-Output ('Waiting for ' + $env:RD_STOP_NAME + '.exe to end, 10 seconds at most ...'); Start-Process -FilePath taskkill.exe -ArgumentList @('/PID', [string]$processId) -WindowStyle Hidden -Wait | Out-Null; for ($attempt = 0; $attempt -lt 10; $attempt++) { Start-Sleep -Seconds 1; $candidate = Get-Process -Id $processId -ErrorAction SilentlyContinue; if (-not (Test-ExactProcess $candidate)) { Remove-Item -LiteralPath $env:RD_STOP_PID -Force -ErrorAction SilentlyContinue; Write-Output ($env:RD_STOP_NAME + '.exe stopped.'); exit 0 } }; Write-Output ($env:RD_STOP_NAME + '.exe did not stop; ending it now.'); Start-Process -FilePath taskkill.exe -ArgumentList @('/F', '/PID', [string]$processId) -WindowStyle Hidden -Wait | Out-Null; Remove-Item -LiteralPath $env:RD_STOP_PID -Force -ErrorAction SilentlyContinue; Write-Output ($env:RD_STOP_NAME + '.exe terminated forcefully.')"
exit /b 0
