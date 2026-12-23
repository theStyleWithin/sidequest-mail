; Inno Setup script: builds SidequestMail-<version>-setup.exe
; Run from client/:  iscc /DAppVersion=0.1.0 packaging\windows\sidequest-mail.iss
; Expects target\release\sidequest-mail.exe to exist.
#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif

[Setup]
AppId={{6C1B1E52-5E0A-4B53-9A57-5D1E0C0DE001}
AppName=Sidequest Mail
AppVersion={#AppVersion}
AppPublisher=Sidequest Mail
AppPublisherURL=https://github.com/theStyleWithin/sidequest-mail
DefaultDirName={autopf}\Sidequest Mail
DefaultGroupName=Sidequest Mail
DisableProgramGroupPage=yes
LicenseFile=..\..\..\LICENSE
OutputDir=..\..\dist
OutputBaseFilename=SidequestMail-{#AppVersion}-setup
SetupIconFile=..\assets\sidequest-mail.ico
UninstallDisplayIcon={app}\sidequest-mail.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked

[Files]
Source: "..\..\target\release\sidequest-mail.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Sidequest Mail"; Filename: "{app}\sidequest-mail.exe"
Name: "{autodesktop}\Sidequest Mail"; Filename: "{app}\sidequest-mail.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\sidequest-mail.exe"; Description: "Start Sidequest Mail"; Flags: nowait postinstall skipifsilent

; Uninstalling removes the program only. Your mailbox is never deleted by the uninstaller.
