@echo off
REM Creates obs.lib (import library) from the obs.dll in your bundled engine.
REM Run from "x64 Native Tools Command Prompt for VS 2022".
REM   make_obs_lib.bat "C:\path\to\smc\_engine\obs\bin\64bit\obs.dll" "C:\src\obs-lib"
setlocal
set DLL=%~1
set OUT=%~2
if "%DLL%"=="" ( echo usage: make_obs_lib.bat obs.dll outdir & exit /b 1 )
if "%OUT%"=="" set OUT=.
if not exist "%OUT%" mkdir "%OUT%"
echo LIBRARY obs> "%OUT%\obs.def"
echo EXPORTS>> "%OUT%\obs.def"
for /f "skip=19 tokens=4" %%A in ('dumpbin /exports "%DLL%"') do (
  if not "%%A"=="" echo %%A>> "%OUT%\obs.def"
)
lib /nologo /def:"%OUT%\obs.def" /machine:x64 /out:"%OUT%\obs.lib"
echo.
echo Created %OUT%\obs.lib  (if the export list looks wrong, open obs.def and remove header junk lines)
endlocal
