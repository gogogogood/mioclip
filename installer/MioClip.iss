#ifndef MyAppVersion
  #define MyAppVersion "0.2.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\dist\MioClip"
#endif
#ifndef OutputDir
  #define OutputDir "..\release"
#endif

[Setup]
AppId=com.unifan.mioclip
AppName=MioClip
AppVersion={#MyAppVersion}
AppVerName=MioClip {#MyAppVersion}
AppPublisher=MioClip Team
AppPublisherURL=https://mioclip.github.io/
AppSupportURL=https://github.com/mioclip/mioclip/issues
AppUpdatesURL=https://github.com/mioclip/mioclip/releases
DefaultDirName={autopf}\MioClip
DefaultGroupName=MioClip
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputDir={#OutputDir}
OutputBaseFilename=MioClip-{#MyAppVersion}-windows-x86_64-setup
SetupIconFile=..\assets\mioclip_icon.ico
UninstallDisplayIcon={app}\MioClip.exe
UninstallDisplayName=MioClip
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=force
CloseApplicationsFilter=*.exe
RestartApplications=no
ChangesAssociations=yes

[Languages]
Name: "chinesesimp"; MessagesFile: "ChineseSimplified.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[InstallDelete]
Type: filesandordirs; Name: "{app}\nsh"
Type: files; Name: "{app}\dxcompiler.dll"
Type: files; Name: "{app}\dxcompiler.LICENSE-*.txt"

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\MioClip"; Filename: "{app}\MioClip.exe"; AppUserModelID: "com.unifan.mioclip"
Name: "{autodesktop}\MioClip"; Filename: "{app}\MioClip.exe"; AppUserModelID: "com.unifan.mioclip"; Tasks: desktopicon

[Registry]
; .mioclipextz extension package association
Root: HKA; Subkey: "Software\Classes\.mioclipextz"; ValueType: string; ValueName: ""; ValueData: "MioClip.Extension"; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\MioClip.Extension"; ValueType: string; ValueName: ""; ValueData: "MioClip Extension Package"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\MioClip.Extension\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\MioClip.exe,0"
Root: HKA; Subkey: "Software\Classes\MioClip.Extension\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\MioClip.exe"" ""%1"""

; .miocliprules rules file association
Root: HKA; Subkey: "Software\Classes\.miocliprules"; ValueType: string; ValueName: ""; ValueData: "MioClip.Rules"; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\MioClip.Rules"; ValueType: string; ValueName: ""; ValueData: "MioClip Rules File"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\MioClip.Rules\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\MioClip.exe,0"
Root: HKA; Subkey: "Software\Classes\MioClip.Rules\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\MioClip.exe"" ""%1"""

; mioclip:// URL scheme
Root: HKA; Subkey: "Software\Classes\mioclip"; ValueType: string; ValueName: ""; ValueData: "URL:MioClip Protocol"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\mioclip"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\mioclip\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\MioClip.exe,0"
Root: HKA; Subkey: "Software\Classes\mioclip\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\MioClip.exe"" ""%1"""

[Run]
Filename: "{app}\MioClip.exe"; Description: "{cm:LaunchProgram,MioClip}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: filesandordirs; Name: "{app}\.nsh-updater-*"
Type: filesandordirs; Name: "{app}\nsh"
