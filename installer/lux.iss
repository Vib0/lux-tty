; The installer for Windows: Lux-Setup.exe, built with Inno Setup (https://jrsoftware.org/isinfo.php).
;
;   ISCC.exe /DVersion=0.1.0 /DSource=<folder with Lux.exe, LICENSE and THIRD-PARTY.md> installer\lux.iss
;
; It puts the same Lux.exe as the portable download into the user's own programs folder, without administrator
; rights. So Lux updates itself there as it does anywhere, with the same check of the signature.
; Hosts, settings and the password safe are in %APPDATA%\Lux, which neither installing nor removing touches.

#ifndef Version
  #error Say which version: /DVersion=...
#endif
#ifndef Source
  #error Say where Lux.exe is: /DSource=...
#endif
; Windows wants numbers only here, so 0.1.0-alpha.1 is 0.1.0.
#define Numbers Pos("-", Version) ? Copy(Version, 1, Pos("-", Version) - 1) : Version

[Setup]
; Never change it: this is how Windows, a later installer and Lux itself (crates/update/src/installed.rs) know
; that it is the same program.
AppId={{DA0928B8-B317-4DB8-BD54-CFDD50003356}
AppName=Lux
AppVersion={#Version}
; Shown in the list of installed apps, and in the properties of Lux-Setup.exe.
AppPublisher=Vib0
AppPublisherURL=https://lux.vibo.sh
AppSupportURL=https://github.com/Vib0/lux-tty/issues
AppUpdatesURL=https://github.com/Vib0/lux-tty/releases
AppCopyright=Copyright (c) 2026 Lux contributors
VersionInfoOriginalFileName=Lux-Setup.exe
; The name in the list of installed apps, without the version: Lux updates itself, and keeps the version there.
AppVerName=Lux
UninstallDisplayName=Lux
UninstallDisplayIcon={app}\Lux.exe
VersionInfoVersion={#Numbers}
; Per user, in %LOCALAPPDATA%\Programs\Lux. Never for all users: Lux could not update itself there.
PrivilegesRequired=lowest
DefaultDirName={autopf}\Lux
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
; Lux is never closed for the user, as that would end sessions and lose files that are not saved. See InUse.
CloseApplications=no
SetupIconFile=..\crates\app\assets\icon.ico
WizardStyle=modern
; So that virus scanners can read the Lux.exe inside. It is the same as the portable download.
Compression=none
OutputDir={#Source}
OutputBaseFilename=Lux-Setup

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
; ignoreversion: the alphas said 0.1.0 about themselves too, and would not be replaced otherwise.
Source: "{#Source}\Lux.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Source}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Source}\THIRD-PARTY.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Lux"; Filename: "{app}\Lux.exe"
Name: "{autodesktop}\Lux"; Filename: "{app}\Lux.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\Lux.exe"; Description: "{cm:LaunchProgram,Lux}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; What updates inside Lux leave beside the program.
Type: files; Name: "{app}\Lux.exe.*.old"
Type: files; Name: "{app}\Lux.exe.*.new"
; The X server that Lux unpacked from itself. It is made again when needed, also by a portable copy.
Type: filesandordirs; Name: "{localappdata}\Lux\cache"
Type: dirifempty; Name: "{localappdata}\Lux"

[Code]
// A program that runs can't be opened for writing. After an update without a restart, the one that runs is
// the old file that stepped aside.
function Held(Path: String): Boolean;
var
  Stream: TFileStream;
begin
  Result := False;
  if not FileExists(Path) then
    exit;
  try
    Stream := TFileStream.Create(Path, fmOpenReadWrite or fmShareDenyNone);
    Stream.Free;
  except
    Result := True;
  end;
end;

// Whether the installed Lux is running. A portable copy somewhere else does not count.
function InUse: Boolean;
var
  Found: TFindRec;
begin
  Result := Held(ExpandConstant('{app}\Lux.exe'));
  if FindFirst(ExpandConstant('{app}\Lux.exe.*.old'), Found) then
  try
    repeat
      Result := Result or Held(ExpandConstant('{app}\') + Found.Name);
    until not FindNext(Found);
  finally
    FindClose(Found);
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if InUse then
    Result := 'Lux is open. Close it, so that nothing you are working on is lost, then try again.';
end;

function InitializeUninstall: Boolean;
begin
  Result := not InUse;
  if not Result then
    SuppressibleMsgBox('Lux is open. Close it first, then remove it.', mbError, MB_OK, IDOK);
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  Kept: String;
begin
  Kept := ExpandConstant('{userappdata}\Lux');
  if (Step = usPostUninstall) and DirExists(Kept) then
    SuppressibleMsgBox('Your hosts, settings and password safe were not removed. They are in' + #13#10#13#10 +
      Kept + #13#10#13#10 + 'Delete that folder if you don''t want to keep them.', mbInformation, MB_OK, IDOK);
end;
