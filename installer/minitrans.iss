#define AppName "MiniTrans"
#define AppVersion "1.3.0"
#define AppExeName "minitrans-gpui.exe"
#define ProjectRoot AddBackslash(SourcePath) + ".."

[Setup]
AppId={{A8BC5C37-A53D-4A26-9B3D-F4A928E913A8}
AppName={#AppName}
AppVersion={#AppVersion}
VersionInfoVersion={#AppVersion}.0
VersionInfoTextVersion={#AppVersion}
AppPublisher=MiniTrans
DefaultDirName={autopf}\MiniTrans
DefaultGroupName=MiniTrans
DisableProgramGroupPage=yes
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=admin
SetupIconFile={#ProjectRoot}\assets\minitrans.ico
UninstallDisplayIcon={app}\minitrans.ico
OutputDir={#ProjectRoot}\dist
OutputBaseFilename=MiniTrans-Setup-{#AppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional shortcuts:"; Flags: unchecked

[Files]
Source: "{#ProjectRoot}\target\release\{#AppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#ProjectRoot}\assets\minitrans.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\MiniTrans"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"; IconFilename: "{app}\{#AppExeName}"
Name: "{autodesktop}\MiniTrans"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"; IconFilename: "{app}\{#AppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExeName}"; Description: "Launch MiniTrans"; Flags: nowait postinstall skipifsilent
Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"; Flags: nowait runasoriginaluser; Check: IsAppUpdate

[Code]
function IsAppUpdate: Boolean;
begin
  Result := WizardSilent and (ExpandConstant('{param:MINITRANSUPDATE|0}') = '1');
end;

function OpenProcess(Access: Cardinal; Inherit: Boolean; PID: Cardinal): THandle;
  external 'OpenProcess@kernel32.dll stdcall';
function OpenEvent(Access: Cardinal; Inherit: Boolean; Name: String): THandle;
  external 'OpenEventW@kernel32.dll stdcall';
function SetEvent(Event: THandle): Boolean;
  external 'SetEvent@kernel32.dll stdcall';
function WaitForSingleObject(Handle: THandle; Timeout: Cardinal): Cardinal;
  external 'WaitForSingleObject@kernel32.dll stdcall';
procedure CloseHandle(Handle: THandle);
  external 'CloseHandle@kernel32.dll stdcall';

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  PID: Integer;
  Token: String;
  OldProcess, ReadyEvent: THandle;
begin
  Result := '';
  if not IsAppUpdate then Exit;

  Result := 'Unable to confirm the MiniTrans update. Please retry.';
  PID := StrToIntDef(ExpandConstant('{param:MINITRANSPID|0}'), 0);
  Token := ExpandConstant('{param:MINITRANSEVENT|}');
  if (PID <= 0) or (Length(Token) <> 16) then Exit;

  { Acquire SYNCHRONIZE before signalling so the process cannot exit and reuse its PID. }
  OldProcess := OpenProcess($00100000, False, PID);
  if OldProcess = 0 then Exit;
  try
    ReadyEvent := OpenEvent($0002, False, 'Local\MiniTrans_UpdateReady_' + Token);
    if ReadyEvent = 0 then Exit;
    try
      if not SetEvent(ReadyEvent) then Exit;
    finally
      CloseHandle(ReadyEvent);
    end;
    Result := 'MiniTrans is still running. Please close it and retry.';
    if WaitForSingleObject(OldProcess, 30000) = 0 then
      Result := '';
  finally
    CloseHandle(OldProcess);
  end;
end;
