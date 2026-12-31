; Dipanggil oleh scripts/buat-installer.sh, yang mengisi Version dan folder Stage.
#define App "RefTune"

[Setup]
AppId={{78E47D89-2E5B-4810-9DAE-053262A0D063}
AppName={#App}
AppVersion={#Version}
AppVerName={#App} {#Version}
AppPublisher=RefTune Contributors
AppPublisherURL=https://github.com/fetra28/RefTune
AppMutex=RefTune.Running
DefaultDirName={autopf}\{#App}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
SetupIconFile=..\assets\logo.ico
UninstallDisplayIcon={app}\reftune.exe
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
OutputDir={#Out}
OutputBaseFilename=RefTune-{#Version}-windows-x64-setup

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "{#Stage}\reftune.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\reftune-login.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\libmpv-2.dll"; DestDir: "{app}"; Flags: ignoreversion
; libmpv tidak dapat dimuat tanpa loader Vulkan. Loader dari driver kartu grafis didahulukan bila ada.
Source: "{#Stage}\vulkan-1.dll"; DestDir: "{app}"; Flags: ignoreversion; Check: not FileExists(ExpandConstant('{sys}\vulkan-1.dll'))
Source: "{#Stage}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#App}"; Filename: "{app}\reftune.exe"
Name: "{autodesktop}\{#App}"; Filename: "{app}\reftune.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\reftune.exe"; Description: "{cm:LaunchProgram,{#App}}"; Flags: nowait postinstall skipifsilent
; Setelah update dari dalam aplikasi, lihat `update.rs`.
Filename: "{app}\reftune.exe"; Parameters: "{code:DataArgs}"; Flags: nowait; Check: IsUpdate

[Code]
function IsUpdate: Boolean;
begin
  Result := ExpandConstant('{param:RELAUNCH|0}') = '1';
end;

function DataArgs(Param: String): String;
begin
  Result := ExpandConstant('{param:DATADIR|}');
  if Result <> '' then
    Result := '--data-dir "' + RemoveBackslashUnlessRoot(Result) + '"';
end;

{ Aplikasi yang memulai update masih menyimpan waktu dengar dan menutup dirinya. }
function InitializeSetup: Boolean;
var
  Waited: Integer;
begin
  Waited := 0;
  while IsUpdate and CheckForMutexes('RefTune.Running') and (Waited < 30000) do
  begin
    Sleep(200);
    Waited := Waited + 200;
  end;
  Result := True;
end;
