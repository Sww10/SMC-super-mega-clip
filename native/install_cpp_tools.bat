@echo off
REM Installs the C++ compiler + Windows SDK + CMake (Microsoft Build Tools 2022). Log: native\install_cpp_tools.log
setlocal enableextensions
set "HERE=%~dp0"
set "LOG=%HERE%install_cpp_tools.log"
echo === install_cpp_tools %DATE% %TIME% === > "%LOG%"
set "COMPS=--add Microsoft.VisualStudio.Component.VC.Tools.x86.x64 --add Microsoft.VisualStudio.Component.Windows11SDK.22621 --add Microsoft.VisualStudio.Component.VC.CMake.Project"
set "INSTALLER=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer"
set "VSPATH="
set "HASCPP="
if not exist "%INSTALLER%\vswhere.exe" goto :nobase
for /f "usebackq tokens=*" %%i in (`"%INSTALLER%\vswhere.exe" -latest -products * -property installationPath`) do set "VSPATH=%%i"
for /f "usebackq tokens=*" %%i in (`"%INSTALLER%\vswhere.exe" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "HASCPP=%%i"
:nobase
if defined HASCPP goto :already
if defined VSPATH goto :modify
goto :fresh

:already
echo C++ tools are ALREADY installed. Next step: run native\build_native.bat
echo C++ tools already installed >> "%LOG%"
goto :end

:modify
echo Visual Studio found, adding C++ components. A UAC prompt will appear: click Yes.
echo modify %VSPATH% >> "%LOG%"
"%INSTALLER%\setup.exe" modify --installPath "%VSPATH%" %COMPS% --passive --norestart --wait >> "%LOG%" 2>&1
echo setup exit code %ERRORLEVEL% >> "%LOG%"
echo Finished with code %ERRORLEVEL%.
goto :end

:fresh
echo No Visual Studio product found. Downloading Build Tools 2022...
set "BT=%TEMP%\vs_BuildTools.exe"
curl -L -o "%BT%" https://aka.ms/vs/17/release/vs_BuildTools.exe >> "%LOG%" 2>&1
if errorlevel 1 goto :dlfail
echo Installing. A UAC prompt will appear: click Yes.
"%BT%" %COMPS% --passive --norestart --wait >> "%LOG%" 2>&1
echo setup exit code %ERRORLEVEL% >> "%LOG%"
echo Finished with code %ERRORLEVEL%. (0 or 3010 = success)
goto :end

:dlfail
echo Download failed. Check your internet connection.
echo download failed >> "%LOG%"

:end
echo.
echo Log: %LOG%
pause
