; Made by release.py, which passes: Version, Number, Stage, Out, Icon, and Beta for a beta.
; A beta lives beside the normal SMC. The normal one uses the same AppId and folder as the Python
; version, so it replaces that one.
#ifdef Beta
  #define Id "SMC-v3-beta"
  #define Title "SMC Beta"
  #define Other "SMC"
#else
  #define Id "SMC"
  #define Title "SMC"
  #define Other "SMC Beta"
#endif
; To try the installer without touching an installed SMC: /DTry gives it its own name and data.
#ifdef Try
  #undef Id
  #undef Title
  #undef Other
  #define Id "SMC-try"
  #define Title "SMC Try"
  #define Other "SMC Try Beta"
  #define Data "{localappdata}\SMC Try"
#else
  #define Data "{localappdata}\SMC"
#endif

[Setup]
AppId={#Id}
AppName={#Title}
AppVersion={#Version}
AppPublisher=SMC - Super Mega Clip
AppPublisherURL=https://github.com/Sww10/SMC-super-mega-clip
VersionInfoVersion={#Number}
DefaultDirName={localappdata}\Programs\{#Title}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.19041
OutputDir={#Out}
OutputBaseFilename=SMC_Setup
SetupIconFile={#Icon}
UninstallDisplayIcon={app}\SMC.exe
UninstallDisplayName={#Title}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ShowLanguageDialog=auto
CloseApplications=force

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "ar"; MessagesFile: "compiler:Languages\Arabic.isl"

[CustomMessages]
en.Start=Start SMC now
ar.Start=تشغيل SMC الآن
en.Clean=Also delete the settings and statistics of SMC?%n%nYour clips stay where they are.
ar.Clean=هل تريد أيضًا حذف إعدادات SMC وإحصاءاته؟%n%nمقاطعك تبقى في مكانها.

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"

[InstallDelete]
; What the Python version and older releases left. {app}\data goes when SMC starts: it first reads
; there where the clips are (python.rs).
Type: filesandordirs; Name: "{app}\_engine"; Check: WasPython
Type: files; Name: "{autoprograms}\{#Title}\{#Title}.lnk"
Type: dirifempty; Name: "{autoprograms}\{#Title}"
Type: filesandordirs; Name: "{app}\_internal"
Type: filesandordirs; Name: "{app}\native_payload"
Type: filesandordirs; Name: "{app}\_engine\mpc"
Type: filesandordirs; Name: "{app}\_engine\obs\core"
Type: filesandordirs; Name: "{app}\_engine\obs\data"
Type: filesandordirs; Name: "{app}\_engine\obs\bin"
Type: filesandordirs; Name: "{app}\ffmpeg"

[Files]
Source: "{#Stage}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\{#Title}"; Filename: "{app}\SMC.exe"
Name: "{autodesktop}\{#Title}"; Filename: "{app}\SMC.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\SMC.exe"; Description: "{cm:Start}"; Flags: nowait postinstall skipifsilent
; SMC updated itself and wants to come back. The Python version does not ask for it.
Filename: "{app}\SMC.exe"; Flags: nowait; Check: Relaunch

[UninstallRun]
Filename: "{app}\SMC.exe"; Parameters: "--quit"; RunOnceId: "quit"; Flags: runhidden
Filename: "{app}\SMC.exe"; Parameters: "--unregister"; RunOnceId: "unregister"; Flags: runhidden

[UninstallDelete]
; OBS writes its own settings there.
Type: filesandordirs; Name: "{app}\_engine"

[Code]
var
  Python, Clean: Boolean;

function WasPython: Boolean;
begin
  Result := Python;
end;

function Relaunch: Boolean;
begin
  Result := (ExpandConstant('{param:RELAUNCH|0}') = '1') or (Python and WizardSilent);
end;

// Version 3 or newer.
function IsNew(Exe: String): Boolean;
var
  High, Low: Cardinal;
begin
  Result := GetVersionNumbers(Exe, High, Low) and (High shr 16 >= 3);
end;

// A running SMC finishes its recording and ends OBS, instead of being cut off.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Old: String;
  Code: Integer;
begin
  Result := '';
  Old := ExpandConstant('{app}\SMC.exe');
  Python := DirExists(ExpandConstant('{app}\_internal'));
  // The Python version does not know --quit; Windows closes that one.
  if IsNew(Old) then
    Exec(Old, '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

#ifndef Beta
// The finished version takes the place of a beta, which used the same settings.
procedure CurStepChanged(Step: TSetupStep);
var
  Dir: String;
  Code: Integer;
begin
  Dir := ExpandConstant('{localappdata}\Programs\{#Other}');
  if (Step = ssPostInstall) and (CompareText(Dir, ExpandConstant('{app}')) <> 0) and IsNew(Dir + '\SMC.exe') then
  begin
    Exec(Dir + '\SMC.exe', '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
    Exec(Dir + '\unins000.exe', '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART', '', SW_HIDE, ewWaitUntilTerminated, Code);
  end;
end;
#endif

// Settings and statistics: SMC itself says /CLEAN=1, in Windows' list of programs the user is asked.
// A beta and the finished version share them, so they stay while the other one is there.
function InitializeUninstall: Boolean;
begin
  Result := True;
  if IsNew(ExpandConstant('{localappdata}\Programs\{#Other}\SMC.exe')) then
    Clean := False
  else if UninstallSilent then
    Clean := ExpandConstant('{param:CLEAN|0}') = '1'
  else
    Clean := MsgBox(CustomMessage('Clean'), mbConfirmation, MB_YESNO) = IDYES;
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
begin
  if (Step = usPostUninstall) and Clean then
  begin
    // One by one: "Clips" may be beside them, and is never deleted.
    DelTree(ExpandConstant('{#Data}\v3'), True, True, True);
    DelTree(ExpandConstant('{#Data}\data'), True, True, True);
    DelTree(ExpandConstant('{#Data}\.cache'), True, True, True);
    RemoveDir(ExpandConstant('{#Data}'));
  end;
end;
