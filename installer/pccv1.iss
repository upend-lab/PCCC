#ifndef AppVersion
  #define AppVersion "1.2.4"
#endif
#ifndef SourceDir
  #define SourceDir "..\dist\pcc-1.2.4-windows-x86_64"
#endif
#ifndef OutputDir
  #define OutputDir "..\dist"
#endif
#ifndef OutputBaseFilename
  #define OutputBaseFilename "pcc-1.2.4-windows-x86_64-setup"
#endif
#ifndef IncludeUserData
  #ifexist "{#SourceDir}\user-data\*"
    #define IncludeUserData "1"
  #else
    #define IncludeUserData "0"
  #endif
#endif

[Setup]
AppId={{8F6D8E49-2E43-4F2C-9E3E-14E5C93E7A12}
AppName=PCC
AppVersion={#AppVersion}
AppVerName=PCC {#AppVersion}
AppPublisher=upend-lab
AppPublisherURL=https://github.com/upend-lab/PCC
DefaultDirName={autopf}\PCC
DefaultGroupName=PCC
SetupIconFile=..\assets\pcc-logo.ico
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputDir={#OutputDir}
OutputBaseFilename={#OutputBaseFilename}
Compression=lzma2/normal
SolidCompression=yes
WizardStyle=modern
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
UninstallDisplayIcon={app}\pcc-logo.ico

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "..\assets\pcc-logo.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\*"; DestDir: "{app}"; Excludes: "user-data\*"; Flags: ignoreversion recursesubdirs createallsubdirs
#if IncludeUserData == "1"
Source: "{#SourceDir}\user-data\*"; DestDir: "{app}\user-data"; Flags: onlyifdoesntexist recursesubdirs createallsubdirs
#endif

[Icons]
Name: "{group}\PCC"; Filename: "{app}\PCC.exe"; IconFilename: "{app}\pcc-logo.ico"
Name: "{group}\卸载 PCC"; Filename: "{uninstallexe}"
Name: "{autodesktop}\PCC"; Filename: "{app}\PCC.exe"; IconFilename: "{app}\pcc-logo.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\PCC.exe"; Description: "{cm:LaunchProgram,PCC}"; Flags: nowait postinstall skipifsilent
