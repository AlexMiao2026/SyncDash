@echo off
chcp 65001 >nul
setlocal EnableExtensions DisableDelayedExpansion

for %%I in ("%~dp0.") do set "PROJECT_ROOT=%%~fI"

if defined BUILDER_HOME (
    for %%I in ("%BUILDER_HOME%\.") do set "BUILDER_ROOT=%%~fI"
) else (
    set "SEARCH_ROOT=%PROJECT_ROOT%"
    call :find_builder
)

if not defined BUILDER_ROOT (
    echo Builder General not found. Move the project under the Code root or set BUILDER_HOME.
    if "%~1"=="" pause
    exit /b 1
)
if not exist "%BUILDER_ROOT%\builder_general.bat" (
    echo Invalid BUILDER_HOME: "%BUILDER_ROOT%"
    if "%~1"=="" pause
    exit /b 1
)
"%BUILDER_ROOT%\builder_general.bat" --project-root-hint "%PROJECT_ROOT%" syncdash %*
exit /b %errorlevel%

:find_builder
if exist "%SEARCH_ROOT%\Rust_Tauri\builder_app\engine\builder_general.bat" (
    set "BUILDER_ROOT=%SEARCH_ROOT%\Rust_Tauri\builder_app\engine"
    exit /b 0
)
for %%I in ("%SEARCH_ROOT%\..") do set "PARENT_ROOT=%%~fI"
if /I "%PARENT_ROOT%"=="%SEARCH_ROOT%" exit /b 0
set "SEARCH_ROOT=%PARENT_ROOT%"
goto find_builder
