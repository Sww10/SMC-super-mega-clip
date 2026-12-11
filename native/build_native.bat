@echo off
REM One-click build + install of the SMC native audio plugin.
REM Log: build_native.log (next to the project root). Safe to re-run.
setlocal enableextensions
set PYTHONIOENCODING=utf-8
set PYTHONUTF8=1
cd /d "%~dp0.."
set "ROOT=%CD%"
set "LOG=%ROOT%\build_native.log"
call :main > "%LOG%" 2>&1
set RC=%ERRORLEVEL%
type "%LOG%"
echo.
echo ===== finished with code %RC% (log: %LOG%) =====
exit /b %RC%

:main
echo === SMC native audio build ===  %DATE% %TIME%
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
if not exist "%VSWHERE%" (
  echo [FAIL] Visual Studio / Build Tools not found. Install "Build Tools for Visual Studio 2022" with the "Desktop development with C++" workload.
  exit /b 10
)
set "VSPATH="
for /f "usebackq tokens=*" %%i in (`"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "VSPATH=%%i"
if "%VSPATH%"=="" (
  echo [FAIL] Visual Studio is installed but the C++ x64 tools component is missing.
  exit /b 11
)
echo VS: %VSPATH%
call "%VSPATH%\VC\Auxiliary\Build\vcvars64.bat"
if errorlevel 1 ( echo [FAIL] vcvars64 & exit /b 12 )
set "PATH=%VSPATH%\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin;%VSPATH%\Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja;%PATH%"

where git >nul 2>&1 || ( echo [FAIL] git not found in PATH & exit /b 13 )
where cmake >nul 2>&1 || ( echo [FAIL] cmake not found & exit /b 14 )
where python >nul 2>&1
if errorlevel 1 (
  where py >nul 2>&1 || ( echo [FAIL] python not found & exit /b 15 )
  set "PY=py -3"
) else ( set "PY=python" )

set "BR=C:\smc_build"
if not exist "%BR%" mkdir "%BR%"
set "DEPS=%BR%\deps"
set "OBSSRC=%DEPS%\obs-studio"
set "OBSLIB=%DEPS%\obs-lib"
if not exist "%OBSSRC%\libobs\obs.h" (
  echo --- fetching OBS 33.0.1 headers (libobs only)
  if exist "%OBSSRC%" rmdir /s /q "%OBSSRC%"
  git clone --depth 1 --branch 33.0.1 --filter=blob:none --sparse https://github.com/obsproject/obs-studio "%OBSSRC%"
  if errorlevel 1 ( echo [FAIL] git clone & exit /b 20 )
  git -C "%OBSSRC%" sparse-checkout set libobs
  if errorlevel 1 ( echo [FAIL] sparse-checkout & exit /b 21 )
)
if not exist "%OBSSRC%\libobs\obs.h" ( echo [FAIL] libobs headers missing & exit /b 22 )

set "OBSDLL=%ROOT%\_engine\obs\bin\64bit\obs.dll"
if not exist "%OBSDLL%" ( echo [FAIL] %OBSDLL% not found & exit /b 23 )
echo --- creating obs.lib
%PY% "%ROOT%\native\make_obs_lib.py" "%OBSDLL%" "%OBSLIB%"
if errorlevel 1 ( echo [FAIL] obs.lib & exit /b 24 )

echo --- configuring (ASCII build dir %BR%)
if exist "%BR%\plugin" rmdir /s /q "%BR%\plugin"
robocopy "%ROOT%\native\plugin" "%BR%\plugin" /E /XD build /NFL /NDL /NJH /NJS >nul
if errorlevel 8 ( echo [FAIL] robocopy & exit /b 25 )
cmake -S "%BR%\plugin" -B "%BR%\plugin\build" -G "NMake Makefiles" -DCMAKE_BUILD_TYPE=Release -DOBS_SOURCE_DIR="%OBSSRC:\=/%" -DOBS_LIB="%OBSLIB:\=/%/obs.lib"
if errorlevel 1 ( echo [FAIL] cmake configure & exit /b 30 )
echo --- compiling
cmake --build "%BR%\plugin\build"
if errorlevel 1 ( echo [FAIL] compile errors above & exit /b 31 )

set "DLL=%BR%\plugin\build\smc-audio-sources.dll"
if not exist "%DLL%" ( echo [FAIL] dll not produced & exit /b 32 )
tasklist /fi "imagename eq obs64.exe" | find /i "obs64.exe" >nul && ( echo [WARN] obs64.exe is running - close SMC first, it keeps files in use )
set "DEST=%ROOT%\_engine\obs\obs-plugins\64bit"
if not exist "%ROOT%\native\bin" mkdir "%ROOT%\native\bin"
copy /y "%DLL%" "%ROOT%\native\bin\" >nul
if not exist "%DEST%" mkdir "%DEST%"
copy /y "%DLL%" "%DEST%\" 
if errorlevel 1 ( echo [FAIL] copy to engine & exit /b 33 )
echo [OK] installed %DEST%\smc-audio-sources.dll
exit /b 0
