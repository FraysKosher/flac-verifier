; FLAC VERIFIER v4.2.3 - Per-User Windows Installer (Inno Setup 6)
; Zero administrator privileges required: installs into {localappdata}\Programs\FLAC Verifier
; Packages the single native Rust + Tauri v2 executable (FLAC_Verifier.exe) with LZMA2 compression.
; Preserves %APPDATA%\FLAC Verifier\library.db across upgrades and silent 1-click auto-updates.

#ifndef MyAppVersion
  #define MyAppVersion "4.2.3"
#endif

#ifndef MyAppBinary
  #define MyAppBinary "..\dist\FLAC_Verifier\FLAC_Verifier.exe"
#endif

#define MyAppName "FLAC Verifier"
#define MyAppPublisher "FLAC VERIFIER Contributors"
#define MyAppURL "https://github.com/FraysKosher/flac-verifier"
#define MyAppExeName "FLAC_Verifier.exe"

[Setup]
AppId={{8F9E7A2B-4C5D-4E6F-9A1B-3C2D1E0F4A5B}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}/issues
AppUpdatesURL={#MyAppURL}/releases
DefaultDirName={localappdata}\Programs\{#MyAppName}
DefaultGroupName={#MyAppName}
AllowNoIcons=yes
LicenseFile=..\LICENSE
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=FLAC_Verifier_Setup_{#MyAppVersion}-win64
SetupIconFile=..\crates\flac-verifier-desktop\icons\icon.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
ChangesAssociations=yes
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[InstallDelete]
; Clean up obsolete v3.0.x PyInstaller runtime artifacts during in-place upgrades to v4.0.0+.
; User data under %APPDATA%\FLAC Verifier\ (library.db, covers, settings) is never touched.
Type: filesandordirs; Name: "{app}\_internal"
Type: files; Name: "{app}\flac_motor.exe"
Type: files; Name: "{app}\FLAC_Verifier.exe.config"

[Files]
Source: "{#MyAppBinary}"; DestDir: "{app}"; DestName: "{#MyAppExeName}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{group}\{cm:UninstallProgram,{#MyAppName}}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
; Interactive install: offer to launch the app on finish
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent
; Silent 1-click auto-update: only relaunch when explicitly requested via /AUTORELAUNCH
Filename: "{app}\{#MyAppExeName}"; Flags: nowait skipifnotsilent; Check: ShouldAutoRelaunch

[Code]
function ShouldAutoRelaunch: Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
  begin
    if CompareText(ParamStr(I), '/AUTORELAUNCH') = 0 then
    begin
      Result := True;
      Exit;
    end;
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  ResultCode: Integer;
  Ie4uinitPath: string;
begin
  if CurStep = ssPostInstall then
  begin
    // Flush Windows 10/11 Shell icon cache (Desktop, Start Menu, Search, Taskbar)
    // so in-place upgrades immediately pick up updated executable icons.
    Ie4uinitPath := ExpandConstant('{sys}\ie4uinit.exe');
    if FileExists(Ie4uinitPath) then
    begin
      Exec(Ie4uinitPath, '-show', '', SW_HIDE, ewNoWait, ResultCode);
    end;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  DataDir: string;
begin
  if (CurUninstallStep = usPostUninstall) and (not UninstallSilent) then
  begin
    DataDir := ExpandConstant('{userappdata}\FLAC Verifier');
    if DirExists(DataDir) then
    begin
      if MsgBox(
        'Do you also want to remove your FLAC Verifier library database, cached album covers, and settings?' + #13#10 + #13#10 +
        'Click No to keep your indexed library (' + DataDir + ') for future installations.',
        mbConfirmation, MB_YESNO or MB_DEFBUTTON2
      ) = IDYES then
      begin
        DelTree(DataDir, True, True, True);
      end;
    end;
  end;
end;
