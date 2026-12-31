; The Windows installer. Build it with Inno Setup 7, after a release build:
;
;   iscc --define=AppVersion=<version> resources\windows\watch-tower.iss
#ifndef AppVersion
  #error Pass the version with --define=AppVersion=<version>
#endif

[Setup]
; Identifies the app to its updates and uninstaller, so it must never change.
AppId=io.github.christisdale.WatchTower
AppName=Watch Tower
AppVersion={#AppVersion}
AppPublisher=Chris Tisdale
AppPublisherURL=https://github.com/ChrisTisdale/watch-tower
SetupArchitecture=x64
MinVersion=10.0
PrivilegesRequired=lowest
DefaultDirName={autopf}\Watch Tower
DisableProgramGroupPage=yes
ChangesEnvironment=yes
WizardStyle=modern dynamic
SetupIconFile=..\icons\watch-tower.ico
UninstallDisplayIcon={app}\watch-tower.exe
OutputDir=..\..\target\release
OutputBaseFilename=watch-tower_{#AppVersion}_x64-setup

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\..\target\release\watch-tower.exe"; DestDir: "{app}"; Flags: ignoreversion
; The command is a batch file because a terminal doesn't wait for a graphical
; program, and in a folder of its own to keep the uninstaller off PATH.
Source: "watch-tower.cmd"; DestDir: "{app}\bin"
; Git Bash doesn't find batch files by name.
Source: "watch-tower.sh"; DestDir: "{app}\bin"; DestName: "watch-tower"

[Icons]
Name: "{autoprograms}\Watch Tower"; Filename: "{app}\watch-tower.exe"
Name: "{autodesktop}\Watch Tower"; Filename: "{app}\watch-tower.exe"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Environment"; ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}\bin"; Flags: preservestringtype; Check: NeedsPathEntry

[Run]
Filename: "{app}\watch-tower.exe"; Description: "{cm:LaunchProgram,Watch Tower}"; Flags: nowait postinstall skipifsilent

[Code]
function PathEntryPosition(const Path: String): Integer;
begin
  Result := Pos(';' + Lowercase(ExpandConstant('{app}\bin')) + ';', ';' + Lowercase(Path) + ';');
end;

function NeedsPathEntry: Boolean;
var
  Path: String;
begin
  if RegQueryStringValue(HKCU, 'Environment', 'Path', Path) then
    Result := PathEntryPosition(Path) = 0
  else
    { Setup would replace a PATH that it can't read. }
    Result := not RegValueExists(HKCU, 'Environment', 'Path');
end;

procedure RemovePathEntry;
var
  Path: String;
  Position: Integer;
begin
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', Path) then
    Exit;

  Position := PathEntryPosition(Path);
  if Position = 0 then
    Exit;

  { Includes the separator before the entry, or after it if it comes first. }
  if Position > 1 then
    Position := Position - 1;

  Delete(Path, Position, Length(ExpandConstant('{app}\bin')) + 1);
  RegWriteExpandStringValue(HKCU, 'Environment', 'Path', Path);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    RemovePathEntry;
end;
