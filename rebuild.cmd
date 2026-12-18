@echo off
:: Rebuild and relaunch BDO Optimizer. Double-click after any code change.
:: Self-elevates: the app runs as admin (PresentMon needs it), so killing and
:: relaunching it needs an elevated shell too.
::
:: Every external command below is called by absolute path. cmd.exe searches the
:: current directory before PATH, and this script runs with the repository root
:: as the current directory -- so a bare `cargo` would run a `cargo.com` or
:: `cargo.cmd` planted in the checkout, with whatever token this shell holds.
:: The app applies the same rule to its own elevated children (see the System32
:: paths in crates/app/src/update.rs).
set "SYSTEM32=%SystemRoot%\System32"
set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
if not exist "%CARGO%" (
  echo Could not find cargo at "%CARGO%".
  echo Install via rustup, or edit CARGO in this script to your toolchain path.
  pause
  exit /b 1
)

"%SYSTEM32%\net.exe" session >nul 2>&1 || (
  :: %~f0 is passed through the environment rather than substituted into the
  :: PowerShell literal: a checkout path containing an apostrophe would
  :: otherwise close the quote early -- a correctness bug and an injection
  :: point. -NoProfile keeps the developer's PowerShell profile off the
  :: elevation path.
  set "SELF=%~f0"
  "%SYSTEM32%\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -Command "Start-Process -FilePath $env:SELF -Verb RunAs"
  exit /b
)
cd /d "%~dp0"
"%SYSTEM32%\taskkill.exe" /IM bdo-optimizer.exe /F >nul 2>&1
"%CARGO%" build --release
if errorlevel 1 (
  echo.
  echo Build FAILED - fix the errors above.
  pause
  exit /b 1
)
copy /y "vendor\presentmon\PresentMon.exe" "target\release\PresentMon.exe" >nul
copy /y "vendor\nvidiaProfileInspector\nvidiaProfileInspector.exe" "target\release\nvidiaProfileInspector.exe" >nul
start "" "target\release\bdo-optimizer.exe"
