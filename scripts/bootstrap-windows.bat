@echo off
setlocal EnableExtensions DisableDelayedExpansion
set "TARGET=x86_64-pc-windows-msvc"
set "NO_INSTALL=0"
set "RUN_CHECK=1"

:parse_args
if "%~1"=="" goto args_done
if /i "%~1"=="--no-install" (set "NO_INSTALL=1" & goto next_arg)
if /i "%~1"=="--skip-check" (set "RUN_CHECK=0" & goto next_arg)
if /i "%~1"=="--no-check" (set "RUN_CHECK=0" & goto next_arg)
if /i "%~1"=="--help" goto help
if /i "%~1"=="-h" goto help
echo Unknown argument: %~1 1>&2
exit /b 2
:next_arg
shift
goto parse_args

:help
echo Usage: scripts\bootstrap-windows.bat [--no-install] [--skip-check]
echo Installs missing Visual Studio C++ tools, Rustup and NSIS with winget.
echo   --no-install   Verify tools without installing packages or Rust targets.
echo   --skip-check   Skip cargo check for Windows x64.
exit /b 0

:args_done
if /i not "%PROCESSOR_ARCHITECTURE%"=="AMD64" if /i not "%PROCESSOR_ARCHITEW6432%"=="AMD64" (
  echo ERROR: Only Windows x64 is supported. 1>&2
  exit /b 1
)
pushd "%~dp0.." || exit /b 1
call :bootstrap
set "RESULT=%errorlevel%"
popd
exit /b %RESULT%

:bootstrap
if not defined CARGO_HOME set "CARGO_HOME=%USERPROFILE%\.cargo"
set "PATH=%CARGO_HOME%\bin;%PATH%;%ProgramFiles(x86)%\NSIS;%ProgramFiles%\NSIS"
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
if "%NO_INSTALL%"=="0" (
  where winget.exe >nul 2>nul
  if not errorlevel 1 (
    call :has_msvc
    if errorlevel 1 (
      winget install --exact --id Microsoft.VisualStudio.2022.BuildTools --accept-source-agreements --accept-package-agreements --override "--quiet --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
    )
    where rustup.exe >nul 2>nul || winget install --exact --id Rustlang.Rustup --accept-source-agreements --accept-package-agreements
    where makensis.exe >nul 2>nul || winget install --exact --id NSIS.NSIS --accept-source-agreements --accept-package-agreements
  ) else (
    echo winget unavailable. Install missing prerequisites manually.
  )
)

call :has_msvc
if errorlevel 1 (
  echo ERROR: Install Desktop development with C++ and a Windows SDK in Visual Studio Installer. 1>&2
  exit /b 1
)
for %%T in (rustup rustc cargo makensis) do (
  where %%T.exe >nul 2>nul || (
    echo ERROR: %%T.exe not found. Install Rustup and NSIS 3, then reopen the terminal. 1>&2
    exit /b 1
  )
)
rustup target list --installed | findstr /x /c:"%TARGET%" >nul
if errorlevel 1 (
  if "%NO_INSTALL%"=="1" (
    echo ERROR: Missing Rust target. Run rustup target add %TARGET%. 1>&2
    exit /b 1
  )
  rustup target add %TARGET% || exit /b 1
)
rustc --version || exit /b 1
cargo --version || exit /b 1
makensis.exe /VERSION || exit /b 1
if "%RUN_CHECK%"=="1" (
  cargo check --locked --target %TARGET% --target-dir target || exit /b 1
)
echo Windows bootstrap complete.
exit /b 0

:has_msvc
rem Cargo can discover MSVC even outside a Developer Command Prompt.
where cl.exe >nul 2>nul && exit /b 0
if not exist "%VSWHERE%" exit /b 1
"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath | findstr . >nul
exit /b %errorlevel%
