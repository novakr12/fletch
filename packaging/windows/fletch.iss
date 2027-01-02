#ifndef AppVersion
  #define AppVersion "0.1.21"
#endif
#ifndef SourceDir
  #define SourceDir "..\..\dist\windows\fletch"
#endif
#ifndef OutputDir
  #define OutputDir "..\..\dist\windows"
#endif

[Setup]
AppId={{D6F4B812-3A9E-4C71-9E5A-2B1F8D6C3E40}
AppName=Fletch
AppVersion={#AppVersion}
AppPublisher=novakr12
AppPublisherURL=https://github.com/novakr12/fletch
DefaultDirName={autopf}\Fletch
DefaultGroupName=Fletch
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplications=force
AppMutex=Local\io.github.novakr12.Fletch
SetupIconFile=..\..\assets\fletch.ico
UninstallDisplayIcon={app}\fletch.exe
OutputDir={#OutputDir}
OutputBaseFilename=fletch-{#AppVersion}-x86_64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked
Name: "startup"; Description: "Start Fletch in the background when signing in"; Flags: checkedonce

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\Fletch"; Filename: "{app}\fletch.exe"; Parameters: "--toggle"; AppUserModelID: "io.github.novakr12.Fletch"
Name: "{autodesktop}\Fletch"; Filename: "{app}\fletch.exe"; Parameters: "--toggle"; Tasks: desktopicon; AppUserModelID: "io.github.novakr12.Fletch"
Name: "{userstartup}\Fletch"; Filename: "{app}\fletch.exe"; Parameters: "--daemon"; Tasks: startup; AppUserModelID: "io.github.novakr12.Fletch"

[Run]
Filename: "{app}\fletch.exe"; Parameters: "--daemon"; Description: "Start Fletch in the background"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\fletch.exe"; Parameters: "--quit"; Flags: runhidden waituntilterminated; RunOnceId: "QuitFletch"

[Code]
function InitializeSetup(): Boolean;
var
  InstallDir, ExePath: String;
  ResultCode: Integer;
begin
  if CheckForMutexes('Local\io.github.novakr12.Fletch') then
  begin
    if RegQueryStringValue(
         HKCU,
         'Software\Microsoft\Windows\CurrentVersion\Uninstall\{D6F4B812-3A9E-4C71-9E5A-2B1F8D6C3E40}_is1',
         'InstallLocation',
         InstallDir
       ) then
    begin
      ExePath := AddBackslash(InstallDir) + 'fletch.exe';
      if FileExists(ExePath) then
        Exec(ExePath, '--quit', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
    end;
  end;
  Result := True;
end;

function InitializeUninstall(): Boolean;
var
  ExePath: String;
  ResultCode: Integer;
begin
  ExePath := ExpandConstant('{app}\fletch.exe');
  if FileExists(ExePath) then
    Exec(ExePath, '--quit', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Result := True;
end;
