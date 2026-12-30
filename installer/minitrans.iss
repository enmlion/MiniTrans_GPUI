#define AppName "MiniTrans"
#define AppVersion "1.0.0"
#define AppExeName "minitrans-gpui.exe"
#define ProjectRoot AddBackslash(SourcePath) + ".."

[Setup]
AppId={{A8BC5C37-A53D-4A26-9B3D-F4A928E913A8}
AppName={#AppName}
AppVersion={#AppVersion}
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
