; Trailmix installer (Inno Setup 6). Per-user: no administrator prompt, no UAC.
; Build:  ISCC /DAppVersion=0.1.0 /DSourceDir=..\target\release installer\trailmix.iss

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\target\release"
#endif

[Setup]
AppId={{6F0B3D52-8E5C-4C7B-9A57-7A5F4C1D2E10}
AppName=Trailmix
AppVersion={#AppVersion}
AppPublisher=Trailmix
DefaultDirName={autopf}\Trailmix
DefaultGroupName=Trailmix
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=Trailmix-Setup-{#AppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\trailmix.exe
ChangesEnvironment=yes
ChangesAssociations=no
CloseApplications=yes

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; Flags: unchecked
Name: "addtopath"; Description: "Add the &tm command to PATH (open folders from a terminal)"
Name: "contextmenu"; Description: "Add ""Open with Trailmix"" to the folder right-click menu"

[Files]
Source: "{#SourceDir}\trailmix.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\tm.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\docs\cli.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Trailmix"; Filename: "{app}\trailmix.exe"; HotKey: "ctrl+alt+e"
Name: "{autodesktop}\Trailmix"; Filename: "{app}\trailmix.exe"; Tasks: desktopicon

[Registry]
; "Open with Trailmix" on a folder, and on the empty space inside one.
Root: HKCU; Subkey: "Software\Classes\Directory\shell\Trailmix"; ValueType: string; ValueData: "Open with Trailmix"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\shell\Trailmix"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\trailmix.exe"""; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\shell\Trailmix\command"; ValueType: string; ValueData: """{app}\trailmix.exe"" ""%1"""; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\Background\shell\Trailmix"; ValueType: string; ValueData: "Open with Trailmix"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\Background\shell\Trailmix"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\trailmix.exe"""; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\Background\shell\Trailmix\command"; ValueType: string; ValueData: """{app}\trailmix.exe"" ""%V"""; Tasks: contextmenu
; Remove optional auto-start entry on uninstall if the user enabled it in Settings.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "Trailmix"; Flags: uninsdeletevalue

[Run]
Filename: "{app}\trailmix.exe"; Description: "Start Trailmix"; Flags: nowait postinstall skipifsilent
; A silent install is an update from inside Trailmix: start it again once the files are in place.
Filename: "{app}\trailmix.exe"; Flags: nowait; Check: WizardSilent

[Code]
const
  EnvKey = 'Environment';

function PathHasApp(): Boolean;
var
  Path: string;
begin
  if not RegQueryStringValue(HKCU, EnvKey, 'Path', Path) then
    Path := '';
  Result := Pos(';' + Uppercase(ExpandConstant('{app}')) + ';', ';' + Uppercase(Path) + ';') > 0;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Path: string;
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('addtopath') and not PathHasApp() then
  begin
    if not RegQueryStringValue(HKCU, EnvKey, 'Path', Path) then
      Path := '';
    if (Path <> '') and (Path[Length(Path)] <> ';') then
      Path := Path + ';';
    RegWriteExpandStringValue(HKCU, EnvKey, 'Path', Path + ExpandConstant('{app}'));
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Path, App: string;
  P: Integer;
begin
  if CurUninstallStep = usPostUninstall then
  begin
    App := ExpandConstant('{app}');
    if RegQueryStringValue(HKCU, EnvKey, 'Path', Path) then
    begin
      P := Pos(';' + Uppercase(App) + ';', ';' + Uppercase(Path) + ';');
      if P > 0 then
      begin
        Delete(Path, P, Length(App) + 1);
        RegWriteExpandStringValue(HKCU, EnvKey, 'Path', Path);
      end;
    end;
  end;
end;
