@echo off
setlocal EnableExtensions DisableDelayedExpansion
set "TARGET=x86_64-pc-windows-msvc"
set "RUN_BOOTSTRAP=1"
set "RUN_CHECK=1"
set "CLEAN=0"
set "INSTALL_OPTION="

:parse_args
if "%~1"=="" goto args_done
if /i "%~1"=="--skip-bootstrap" (set "RUN_BOOTSTRAP=0" & goto next_arg)
if /i "%~1"=="--no-install" (set "INSTALL_OPTION=--no-install" & goto next_arg)
if /i "%~1"=="--skip-check" (set "RUN_CHECK=0" & goto next_arg)
if /i "%~1"=="--no-check" (set "RUN_CHECK=0" & goto next_arg)
if /i "%~1"=="--clean" (set "CLEAN=1" & goto next_arg)
if /i "%~1"=="--nsis" goto next_arg
if /i "%~1"=="--help" goto help
if /i "%~1"=="-h" goto help
echo Unknown argument: %~1 1>&2
exit /b 2
:next_arg
shift
goto parse_args

:help
echo Build SmartEQPresetSwitcher for Windows x64 into dist\nsis.
echo Usage: scripts\build-windows.bat [--clean] [--no-install] [--skip-bootstrap] [--skip-check] [--nsis]
echo   --clean            Clean Windows release artifacts and previous installers.
echo   --no-install       Verify prerequisites without installing tools or Rust targets.
echo   --skip-bootstrap   Use the existing Windows build environment.
echo   --skip-check       Skip cargo check before the release build.
exit /b 0

:args_done
if /i not "%PROCESSOR_ARCHITECTURE%"=="AMD64" if /i not "%PROCESSOR_ARCHITEW6432%"=="AMD64" (
  echo ERROR: Only Windows x64 builds are supported. 1>&2
  exit /b 1
)
pushd "%~dp0.." || exit /b 1
call :build
set "RESULT=%errorlevel%"
popd
exit /b %RESULT%

:build
if "%RUN_BOOTSTRAP%"=="1" (
  call scripts\bootstrap-windows.bat --skip-check %INSTALL_OPTION% || exit /b 1
)
if not defined CARGO_HOME set "CARGO_HOME=%USERPROFILE%\.cargo"
set "PATH=%CARGO_HOME%\bin;%PATH%;%ProgramFiles(x86)%\NSIS;%ProgramFiles%\NSIS"
where makensis.exe >nul 2>nul || (
  echo ERROR: NSIS 3 is required. Run scripts\bootstrap-windows.bat. 1>&2
  exit /b 1
)
if "%CLEAN%"=="1" (
  cargo clean --release --target %TARGET% --target-dir target || exit /b 1
  if exist "dist\nsis\SmartEQPresetSwitcher-*-x64-setup.exe" del /q "dist\nsis\SmartEQPresetSwitcher-*-x64-setup.exe"
)
if "%RUN_CHECK%"=="1" (
  cargo check --locked --target %TARGET% --target-dir target || exit /b 1
)
cargo build --locked --release --target %TARGET% --target-dir target --bin smart_eq_preset_switcher || exit /b 1
if not exist "dist\nsis\" mkdir "dist\nsis" || exit /b 1
makensis.exe /NOCD scripts\installer.nsi || exit /b 1
exit /b 0
