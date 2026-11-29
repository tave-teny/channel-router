; Inno Setup script for the Windows installer.
;
; Build:  iscc /DAppVersion=0.1.0 packaging\windows\channel-router.iss
; It expects the release binaries in target\release and writes
; channel-router-windows-x64-setup.exe to the repository root.
;
; The installer needs no administrator rights: it installs for the current user.
; Installing VB-CABLE is an optional task. Only that step asks for elevation, and
; the driver is downloaded from VB-Audio at install time, unmodified.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

#define AppName "Channel Router"
#define AppExe "channel-router.exe"
#define RepoUrl "https://github.com/tave-teny/channel-router"
; The official VB-CABLE driver pack and the SHA-256 of that exact file.
#define VbCableUrl "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack46.zip"
#define VbCableSha256 "bc44e8974191a5a2427d6c979e2dab08dbb09925f3f435dfa2f0ba3e45b6eb90"
#define VbCablePage "https://vb-audio.com/Cable/"

[Setup]
AppId={{6B0C3C5E-5B1E-4E7B-9C0B-6A6C1F0E7D21}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=Channel Router contributors
AppPublisherURL={#RepoUrl}
AppSupportURL={#RepoUrl}/blob/main/docs/guide.md
DefaultDirName={localappdata}\Programs\ChannelRouter
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
DisableDirPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\..
OutputBaseFilename=channel-router-windows-x64-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
; Offered only when VB-CABLE is not installed yet. The wording VB-Audio asks for is
; part of the group title, so it is on screen wherever the choice is.
Name: "vbcable"; Description: "Download and install VB-CABLE now (needs administrator approval)"; GroupDescription: "Channel Router needs a virtual audio cable. VB-CABLE by VB-Audio (www.vb-cable.com) is a donationware, all participations are welcome."; Check: not VbCableInstalled

[Files]
Source: "..\..\target\release\channel-router.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\target\release\channel-router-cli.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"; WorkingDir: "{app}"

[Registry]
; The app adds this value itself when "Open at sign-in" is ticked, so a fresh install
; writes nothing. If the value is already there, from a copy run out of another folder
; or an earlier install, it is pointed at this install, or signing in would keep
; starting the old copy. Uninstalling removes the value so no dead entry stays behind.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "ChannelRouter"; Flags: uninsdeletevalue dontcreatekey
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "ChannelRouter"; ValueData: """{app}\{#AppExe}"" --minimized"; Flags: uninsdeletevalue; Check: SignInEntryExists

[Run]
Filename: "{app}\{#AppExe}"; Description: "Open {#AppName}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: dirifempty; Name: "{app}"

[Code]
function VbCableInstalled: Boolean;
begin
  // VB-CABLE registers this driver service.
  Result := RegKeyExists(HKLM, 'SYSTEM\CurrentControlSet\Services\VBAudioVACMME');
end;

function SignInEntryExists: Boolean;
begin
  Result := RegValueExists(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'ChannelRouter');
end;

// The app keeps running in the notification area, which would lock its files.
procedure CloseRunningApp;
var
  ResultCode: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/IM {#AppExe} /F', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  CloseRunningApp;
  Result := '';
end;

function InitializeUninstall: Boolean;
begin
  CloseRunningApp;
  Result := True;
end;

procedure OfferVbCablePage(const Reason: String);
var
  ErrorCode: Integer;
begin
  if MsgBox(Reason + #13#10#13#10 + 'Open the VB-CABLE download page so you can install it yourself?',
            mbConfirmation, MB_YESNO) = IDYES then
    ShellExec('open', '{#VbCablePage}', '', '', SW_SHOW, ewNoWait, ErrorCode);
end;

// Downloads the official driver pack, checks it is the expected file, unpacks it
// and runs VB-Audio's own setup program with elevation.
procedure InstallVbCable;
var
  ZipPath, UnpackDir, SetupPath, Command: String;
  ResultCode: Integer;
begin
  try
    DownloadTemporaryFile('{#VbCableUrl}', 'vbcable.zip', '{#VbCableSha256}', nil);
  except
    OfferVbCablePage('VB-CABLE could not be downloaded: ' + GetExceptionMessage);
    Exit;
  end;

  ZipPath := ExpandConstant('{tmp}\vbcable.zip');
  UnpackDir := ExpandConstant('{tmp}\vbcable');
  Command := '-NoProfile -ExecutionPolicy Bypass -Command "Expand-Archive -LiteralPath ''' + ZipPath +
             ''' -DestinationPath ''' + UnpackDir + ''' -Force"';
  if (not Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'), Command, '', SW_HIDE,
               ewWaitUntilTerminated, ResultCode)) or (ResultCode <> 0) then
  begin
    OfferVbCablePage('The VB-CABLE download could not be unpacked.');
    Exit;
  end;

  SetupPath := UnpackDir + '\VBCABLE_Setup_x64.exe';
  // "-i -h" installs the driver without showing VB-Audio's own window. Windows
  // still asks for administrator approval.
  if not ShellExec('runas', SetupPath, '-i -h', UnpackDir, SW_SHOW, ewWaitUntilTerminated, ResultCode) then
    OfferVbCablePage('VB-CABLE was not installed. Administrator approval may have been declined.')
  else if not VbCableInstalled then
    MsgBox('VB-CABLE was installed. If Channel Router does not find it, restart the computer.', mbInformation, MB_OK);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('vbcable') then
    InstallVbCable;
end;
