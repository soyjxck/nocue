; SPDX-License-Identifier: GPL-3.0-or-later
#ifndef Stage
  #define Stage "..\target\x86_64-pc-windows-msvc\release"
#endif
#ifndef Licenses
  #define Licenses "..\artifacts\package\licenses.txt"
#endif
#ifndef ProductVersion
  #define ProductVersion "0.7.0"
#endif
#define PawnHash "1f519a22e47187f70a1379a48ca604981c4fcf694f4e65b734aaa74a9fba3032"
#define ServiceHash GetSHA256OfFile(Stage + "\nocue-service.exe")

[Setup]
AppId={{2581D9D9-62EF-4A8E-A8C0-4BC33A3A079E}
AppName=noCUE
AppVersion={#ProductVersion}
VersionInfoVersion={#ProductVersion}
VersionInfoProductVersion={#ProductVersion}
AppPublisher=noCUE contributors
DefaultDirName={commonpf64}\noCUE
UsePreviousAppDir=no
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.19041
WizardStyle=modern
Compression=lzma2
SolidCompression=yes
CloseApplications=yes
RestartApplications=yes
UninstallDisplayIcon={app}\noCUE.exe
SetupIconFile=..\crates\app\assets\noCUE.ico
OutputDir=..\artifacts\package
OutputBaseFilename=noCUE-{#ProductVersion}-x64
SetupLogging=yes

[Messages]
FinishedLabel=noCUE is installed. Close iCUE so noCUE can control the cooler. You can keep iCUE installed.

[Tasks]
Name: "pawnio"; Description: "Install PawnIO for memory lighting and CPU temperature (requires internet)"
Name: "icue"; Description: "Don't start iCUE with Windows, or it takes the cooler back at every sign-in"; Check: IcueStartsWithWindows

[Files]
Source: "{#Stage}\nocue-service.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\noCUE.exe"; DestDir: "{app}"; Flags: ignoreversion uninsrestartdelete
Source: "{#Stage}\nocuectl.exe"; DestDir: "{app}"; Flags: ignoreversion uninsrestartdelete
Source: "{#Stage}\nocue-eq.exe"; DestDir: "{app}"; Flags: ignoreversion uninsrestartdelete
Source: "{#Stage}\nocue-audio.exe"; DestDir: "{app}"; Flags: ignoreversion uninsrestartdelete
#ifdef PackageFiles
; tools/package.ps1 uses the same list with links to the tagged sources in the guides.
#include PackageFiles
#else
Source: "..\tools\firmware_report.py"; DestDir: "{app}\tools"; Flags: ignoreversion
Source: "..\crates\known\devices.csv"; DestDir: "{app}\crates\known"; Flags: ignoreversion
Source: "..\crates\board\modules\COPYING"; DestDir: "{app}\crates\board\modules"; Flags: ignoreversion
Source: "..\crates\app\ui\fonts\OFL-HostGrotesk.txt"; DestDir: "{app}\crates\app\ui\fonts"; Flags: ignoreversion
Source: "..\crates\psu\README.md"; DestDir: "{app}\crates\psu"; Flags: ignoreversion
Source: "..\crates\board\README.md"; DestDir: "{app}\crates\board"; Flags: ignoreversion
Source: "..\crates\ctl\README.md"; DestDir: "{app}\crates\ctl"; Flags: ignoreversion
Source: "..\docs\DEVELOPMENT.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\docs\LINUX.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\docs\RELEASING.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\docs\releases\0.6.0.md"; DestDir: "{app}\docs\releases"; Flags: ignoreversion
Source: "..\docs\releases\0.7.0.md"; DestDir: "{app}\docs\releases"; Flags: ignoreversion
Source: "..\docs\BLOCKERS.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\docs\images\key-assignments.png"; DestDir: "{app}\docs\images"; Flags: ignoreversion
Source: "..\docs\CONTROL.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\docs\INTEGRATIONS.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\docs\COMPATIBILITY.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\docs\FIRMWARE.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\docs\USB.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\docs\OPENLINKHUB.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\docs\COMMANDER-CORE.md"; DestDir: "{app}\docs"; Flags: ignoreversion
#include "integrations.iss"
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\THIRD-PARTY.md"; DestDir: "{app}"; Flags: ignoreversion
#endif
#ifdef FanPlugin
Source: "{#FanPlugin}"; DestDir: "{app}\integrations\fan-control"; Flags: ignoreversion
#endif
Source: "{#Licenses}"; DestDir: "{app}"; Flags: ignoreversion

[UninstallDelete]
; Deleted right after use, unless the PC lost its power just then.
Type: files; Name: "{app}\nocue-setup.exe"
Type: files; Name: "{app}\PawnIO_setup.exe"

[Icons]
; The first id lets Windows show notifications of a program that did not come from the Store. The second one starts noCUE when somebody
; clicks one of them, also hours later. Both are in crates/app/src/toasts.rs as well.
Name: "{commonprograms}\noCUE"; Filename: "{app}\noCUE.exe"; WorkingDir: "{app}"; AppUserModelID: "noCUE.App"; AppUserModelToastActivatorCLSID: "09D7778D-4F9C-4C80-9C5E-F13E59EC9C25"
Name: "{commonprograms}\noCUE Audio"; Filename: "{app}\nocue-audio.exe"; WorkingDir: "{app}"

[Run]
; Restart Manager restores the tray. A second launch shows that instance's window.
Filename: "{app}\noCUE.exe"; Description: "Open noCUE"; Flags: postinstall nowait skipifsilent runasoriginaluser

[Code]
const
  PawnUrl = 'https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe';
  IcueEntry = 'Corsair iCUE5 Software';
  RunKey = 'SOFTWARE\Microsoft\Windows\CurrentVersion\Run';
  StartupKey = 'SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run';
  { The service keeps something there as well: crates/store/src/allowed.rs. }
  OwnKey = 'SOFTWARE\noCUE';
  IcueTurnedOff = 'IcueStartupTurnedOff';

var
  DriverRestart, DownloadDriver, IsStopped, IsDone: Boolean;
  { What the user has accepted once is not asked again. }
  Anyway: String;

#ifdef Smoke
function InitializeSetup(): Boolean;
begin
  Result := False;
end;
#endif

{ The same switch as Startup apps in the Task Manager: the first byte is odd for an app that is turned off. }
function IcueStartupIsOff(): Boolean;
var
  State: AnsiString;
begin
  Result := RegQueryBinaryValue(HKLM64, StartupKey, IcueEntry, State) and (Length(State) > 0) and (Ord(State[1]) mod 2 = 1);
end;

function IcueStartsWithWindows(): Boolean;
begin
  Result := RegValueExists(HKLM64, RunKey, IcueEntry) and not IcueStartupIsOff();
end;

procedure TurnIcueStartupOff();
begin
  if RegWriteDWordValue(HKLM64, OwnKey, IcueTurnedOff, 1) then
    if not RegWriteBinaryValue(HKLM64, StartupKey, IcueEntry, #3 + StringOfChar(#0, 11)) then
      RegDeleteValue(HKLM64, OwnKey, IcueTurnedOff);
end;

{ Only what noCUE turned off, and only if the user has not changed it since. }
procedure RestoreIcueStartup();
begin
  if RegValueExists(HKLM64, OwnKey, IcueTurnedOff) and RegValueExists(HKLM64, RunKey, IcueEntry) and IcueStartupIsOff() then
    RegWriteBinaryValue(HKLM64, StartupKey, IcueEntry, #2 + StringOfChar(#0, 11));
  RegDeleteValue(HKLM64, OwnKey, IcueTurnedOff);
  RegDeleteKeyIfEmpty(HKLM64, OwnKey);
end;

function ServicePath(): String;
begin
  Result := ExpandConstant('{app}\nocue-service.exe');
end;

function Run(Path, Args: String): Integer;
begin
  if not Exec(Path, Args, ExtractFileDir(Path), SW_HIDE, ewWaitUntilTerminated, Result) then
    Result := -1;
  Log(Format('%s %s exited with %d', [ExtractFileName(Path), Args, Result]));
end;

function Command(Args: String): Integer;
begin
  Result := Run(ServicePath(), Args);
end;

{ Moves a program out of the folder for temporary files before it runs as administrator. That folder lies in one that belongs to the user, so
  any other program could put its own folder in its place, with libraries in it that would be loaded. In Program Files nobody can do that, and
  there the content is checked. Empty if something is wrong with it. }
function Stage(Source, Name, Hash: String): String;
begin
  Result := ExpandConstant('{app}\') + Name;
#if Ver >= EncodeVer(6, 4, 0)
  if CopyFile(ExpandConstant('{tmp}\') + Source, Result, False) then
#else
  if FileCopy(ExpandConstant('{tmp}\') + Source, Result, False) then
#endif
    if CompareText(GetSHA256OfFile(Result), Hash) = 0 then
      Exit;
  DeleteFile(Result);
  Result := '';
end;

{ Code 3: the cooler did not confirm that it looks after itself, so noCUE is running again. }
function StopService(Path: String): Boolean;
var
  Code: Integer;
begin
  Code := Run(Path, 'stop');
  if Code = 3 then
    if SuppressibleMsgBox('Could not confirm onboard cooling. Continue only if the cooler is disconnected or you have verified that it controls itself. Continue?',
      mbCriticalError, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES then
    begin
      Anyway := ' --anyway';
      Code := Run(Path, 'stop' + Anyway);
    end;
  Result := Code = 0;
end;

{ The new program knows best how to stop an old one safely. }
function StopOldService(): Boolean;
var
  Path: String;
begin
  ExtractTemporaryFile('nocue-service.exe');
  Path := Stage('nocue-service.exe', 'nocue-setup.exe', '{#ServiceHash}');
  Result := (Path <> '') and StopService(Path);
  DeleteFile(Path);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if CompareText(ExpandConstant('{app}'), ExpandConstant('{commonpf64}\noCUE')) <> 0 then
  begin
    Result := 'Install noCUE in its default Program Files folder.';
    Exit;
  end;
  DownloadDriver := WizardIsTaskSelected('pawnio') and
    not RegKeyExists(HKLM64, 'SYSTEM\CurrentControlSet\Services\PawnIO');
  if DownloadDriver then
    try
      DownloadTemporaryFile(PawnUrl, 'PawnIO_setup.exe', '{#PawnHash}', nil);
    except
      Result := 'Could not download or verify PawnIO. Retry or clear the PawnIO option.';
      Exit;
    end;
  if FileExists(ServicePath()) then
  begin
    IsStopped := StopOldService();
    if not IsStopped then
      Result := 'Could not safely stop noCUE. Check that the cooler is in onboard mode and retry.';
  end;
end;

{ Setup did not come to its end after it had stopped noCUE. Then whatever is there goes on. }
procedure DeinitializeSetup();
begin
  if IsStopped and not IsDone then
    if Command('install') = 0 then
      Command('start');
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
  DriverPath: String;
begin
  if CurStep <> ssPostInstall then Exit;
  if DownloadDriver then
  begin
    DriverPath := Stage('PawnIO_setup.exe', 'PawnIO_setup.exe', '{#PawnHash}');
    Code := -1;
    if DriverPath <> '' then
      Code := Run(DriverPath, '-install -silent');
    DeleteFile(DriverPath);
    DriverRestart := Code = 3010;
    if (Code <> 0) and not DriverRestart then
      SuppressibleMsgBox('PawnIO installation failed. Memory lighting and CPU temperature are unavailable.', mbError, MB_OK, IDOK);
  end;
  if Command('install') <> 0 then
    RaiseException('Could not install the noCUE service. If the folder ' + ExpandConstant('{commonappdata}\noCUE') +
      ' was not made by noCUE, delete it and retry.');
  if Command('start') <> 0 then
    RaiseException('The noCUE service could not start. Check Windows Services.');
  IsDone := True;
  if WizardIsTaskSelected('icue') then
    TurnIcueStartupOff();
end;

function NeedRestart(): Boolean;
begin
  Result := DriverRestart;
end;

{ An error after the files are in place does not end Setup, and it would say that all went well. }
procedure CurPageChanged(CurPageID: Integer);
begin
  if (CurPageID = wpFinished) and not IsDone then
    WizardForm.FinishedLabel.Caption := 'The noCUE service could not be installed or started, so the cooler looks after itself. Restart the PC and run Setup again.';
end;

function GetCustomSetupExitCode(): Integer;
begin
  Result := Ord(not IsDone);
end;

{ Only uninstall needs this. AppMutex would block upgrades started by the tray itself. }
function TrayRunning(): Boolean;
begin
  { Another account can own the session's mutex when elevation used different credentials. }
  Result := CheckForMutexes('Local\noCUE.App') or (FindWindowByClassName('noCUE.App') <> 0);
end;

procedure CloseTray();
var
  Window: HWND;
  Attempt: Integer;
begin
  while TrayRunning() do
  begin
    Window := FindWindowByClassName('noCUE.App');
    { The hidden window handles WM_ENDSESSION with ENDSESSION_CLOSEAPP. }
    if Window <> 0 then
      PostMessage(Window, $0016, 1, 1);
    for Attempt := 1 to 100 do
    begin
      if not TrayRunning() then Exit;
      Sleep(100);
    end;
    if UninstallSilent then Abort;
    if SuppressibleMsgBox('Choose Quit from the noCUE tray icon, then retry. Cancel leaves noCUE installed.',
      mbError, MB_RETRYCANCEL, IDCANCEL) <> IDRETRY then Abort;
  end;
end;

procedure RemoveSettings();
var
  Roaming, Local: String;
  Failed: Boolean;
begin
  { An elevated uninstall can be running under a different Windows account. }
  Roaming := ExpandConstant('{userappdata}\noCUE');
  Local := ExpandConstant('{localappdata}\noCUE');
  if SuppressibleMsgBox('Keep noCUE settings and pictures for a future installation?' + #13#10#13#10 +
    'Choose No to delete shared settings and pictures and both folders shown below. These include key assignments, ' +
    'recording preferences and downloaded installers.' + #13#10 + Roaming + #13#10 + Local + #13#10#13#10 +
    'Other Windows accounts keep their own files and sign-in settings.', mbConfirmation, MB_YESNO, IDYES) <> IDNO then Exit;
  Failed := Command('purge') <> 0;
  if DirExists(Roaming) and not DelTree(Roaming, True, True, True) then Failed := True;
  if DirExists(Local) and not DelTree(Local, True, True, True) then Failed := True;
  if Failed then
    SuppressibleMsgBox('Some files could not be removed. Check the noCUE folders in ProgramData and AppData.',
      mbError, MB_OK, IDOK);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep <> usUninstall then Exit;
  CloseTray();
  if not StopService(ServicePath()) then
    RaiseException('Could not confirm safe cooling. Check the cooler and retry.');
  if Command('uninstall' + Anyway) <> 0 then
    RaiseException('Could not remove the noCUE service. Check Windows Services.');
  RestoreIcueStartup();
  RegDeleteValue(HKCU, RunKey, 'noCUE');
  RegDeleteValue(HKCU, StartupKey, 'noCUE');
  RemoveSettings();
  RegDeleteKeyIfEmpty(HKLM64, OwnKey);
end;
