[Setup]
AppId=com.github.ihsanbudiman.aether
AppName=Aether API Client
AppVersion={#AppVersion}
AppPublisher=Aether API Client
AppPublisherURL=https://github.com/ihsanbudiman/aether
DefaultDirName={localappdata}\Programs\Aether API Client
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
DisableProgramGroupPage=yes
WizardStyle=modern
SetupIconFile={#AppIcon}
UninstallDisplayIcon={app}\Aether.ico
Compression=lzma2
SolidCompression=yes

[Files]
Source: "{#Stage}\Aether API Client.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\rune-run.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\THIRD_PARTY_LICENSES.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#AppIcon}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\Aether API Client"; Filename: "{app}\Aether API Client.exe"; IconFilename: "{app}\Aether.ico"

[UninstallDelete]
Type: files; Name: "{app}\.aether-update.lock"
Type: files; Name: "{app}\.aether-update.exe"
