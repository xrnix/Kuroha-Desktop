; Inno Setup script for Kuroha Desktop (kuroha.xrnix.app)
#ifndef AppVersion
  #define AppVersion "0.8.2"
#endif
#ifndef StageDir
  #define StageDir "..\..\dist\windows-stage"
#endif

[Setup]
AppId={{7E4B2F9A-6C18-4D2E-9A5B-81D2C3F0E914}
AppName=Kuroha
AppVerName=Kuroha {#AppVersion}
AppVersion={#AppVersion}
AppPublisher=xrnix
AppPublisherURL=https://github.com/xrnix/Kuroha-desktop
AppSupportURL=https://github.com/xrnix/Kuroha-desktop/issues
DefaultDirName={autopf}\Kuroha
DefaultGroupName=Kuroha
UninstallDisplayName=Kuroha
UninstallDisplayIcon={app}\kuroha-reader.exe
SetupIconFile=..\icons\kuroha.ico
OutputDir=..\..\dist
OutputBaseFilename=Kuroha-Setup-{#AppVersion}-windows-x86_64
Compression=lzma2/ultra64
SolidCompression=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
WizardStyle=modern
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#StageDir}\kuroha-reader.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\host\*"; DestDir: "{app}\host"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\Kuroha"; Filename: "{app}\kuroha-reader.exe"; Comment: "Manga Reader"
Name: "{group}\Uninstall Kuroha"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Kuroha"; Filename: "{app}\kuroha-reader.exe"; Comment: "Manga Reader"; Tasks: desktopicon

[Run]
Filename: "{app}\kuroha-reader.exe"; Description: "{cm:LaunchProgram,Kuroha}"; Flags: nowait postinstall skipifsilent
