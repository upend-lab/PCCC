#ifndef AppVersion
  #define AppVersion "1.1.2"
#endif
#ifndef SourceDir
  #define SourceDir "..\dist\pccv1.1.2"
#endif
#ifndef OutputDir
  #define OutputDir "..\dist"
#endif
#ifndef OutputBaseFilename
  #define OutputBaseFilename "pccv1.1.2-setup"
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
AppName=USB Mapper
AppVersion={#AppVersion}
AppVerName=USB Mapper {#AppVersion}
AppPublisher=upend-lab
AppPublisherURL=https://github.com/upend-lab/PCCC
DefaultDirName={autopf}\USB Mapper
DefaultGroupName=USB Mapper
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
UninstallDisplayIcon={app}\pccv1.exe

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Excludes: "user-data\*"; Flags: ignoreversion recursesubdirs createallsubdirs
#if IncludeUserData == "1"
Source: "{#SourceDir}\user-data\*"; DestDir: "{app}\user-data"; Flags: onlyifdoesntexist recursesubdirs createallsubdirs
#endif

[Icons]
Name: "{group}\USB Mapper"; Filename: "{app}\pccv1.exe"
Name: "{group}\Uninstall USB Mapper"; Filename: "{uninstallexe}"
Name: "{autodesktop}\USB Mapper"; Filename: "{app}\pccv1.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\pccv1.exe"; Description: "{cm:LaunchProgram,USB Mapper}"; Flags: nowait postinstall skipifsilent
