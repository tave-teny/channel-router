# Tests the Windows installer from a clean state, the way a new user meets it.
#
#   pwsh packaging\windows\test-install.ps1 -Version 0.2.0          a release, published or still a draft
#   pwsh packaging\windows\test-install.ps1 -Setup .\channel-router-windows-x64-setup.exe
#
# It removes Channel Router and VB-CABLE, runs the installer with the VB-CABLE option
# ticked, and reports what is on the machine afterwards. Windows asks for administrator
# approval twice: to remove VB-CABLE and to install it again. Pass -KeepVbCable to
# leave VB-CABLE alone and test only the app's own install.
#
# This is a tool for developers. It changes the machine it runs on.
param(
    [string]$Version,
    [string]$Setup,
    [switch]$KeepVbCable
)
$ErrorActionPreference = 'Stop'
$appDir = "$env:LOCALAPPDATA\Programs\ChannelRouter"
$vbSetup = 'C:\Program Files\VB\CABLE\VBCABLE_Setup_x64.exe'
$work = Join-Path ([IO.Path]::GetTempPath()) 'channel-router-install-test'
New-Item -ItemType Directory -Force $work | Out-Null

function Get-VbCableDevices {
    @(Get-PnpDevice -PresentOnly -Class AudioEndpoint -ErrorAction Ignore |
        Where-Object FriendlyName -Match 'VB-Audio Virtual Cable')
}
function Step($text) { Write-Host "`n== $text" -ForegroundColor Cyan }

if (-not $Setup) {
    if (-not $Version) { throw 'Give -Version (for example 0.2.0-rc2) or -Setup (a path).' }
    $Setup = Join-Path $work "setup-$Version.exe"
    $url = "https://github.com/tave-teny/channel-router/releases/download/v$Version/channel-router-windows-x64-setup.exe"
    Step "Downloading the installer of v$Version"
    # A release that is still a draft has no public address. The GitHub
    # command-line tool can fetch them for someone with access to the repository.
    try {
        Invoke-WebRequest $url -OutFile $Setup
    } catch {
        'not public; asking gh for the draft'
        gh release download "v$Version" --repo tave-teny/channel-router --pattern channel-router-windows-x64-setup.exe --output $Setup --clobber
        if ($LASTEXITCODE -ne 0) { throw 'Could not download the installer.' }
    }
}
$Setup = (Resolve-Path $Setup).Path
"Installer: $Setup  ($([Math]::Round((Get-Item $Setup).Length / 1MB, 1)) MB)"

Step 'Removing Channel Router'
Get-Process channel-router -ErrorAction Ignore | Stop-Process -Force
if (Test-Path "$appDir\unins000.exe") {
    $p = Start-Process "$appDir\unins000.exe" -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART' -PassThru -Wait
    "uninstaller exit code: $($p.ExitCode)"
    # The uninstaller hands over to a copy of itself and returns before that is done.
    for ($i = 0; $i -lt 20 -and (Test-Path $appDir); $i++) { Start-Sleep -Milliseconds 500 }
} else {
    'not installed'
}

if (-not $KeepVbCable) {
    Step 'Removing VB-CABLE (approve the administrator prompt)'
    if (Test-Path $vbSetup) {
        $p = Start-Process $vbSetup -ArgumentList '-u', '-h' -Verb RunAs -PassThru -Wait
        "VB-CABLE uninstaller exit code: $($p.ExitCode)"
        for ($i = 0; $i -lt 20 -and (Get-VbCableDevices).Count -gt 0; $i++) { Start-Sleep -Milliseconds 500 }
    } else {
        'not installed'
    }
}

Step 'Before the install'
"Channel Router folder: $(Test-Path $appDir)"
"VB-CABLE devices: $((Get-VbCableDevices).Count)"

Step 'Running the installer (approve the administrator prompt for VB-CABLE)'
$log = Join-Path $work 'setup.log'
$tasks = if ($KeepVbCable) { '/TASKS=""' } else { '/TASKS="vbcable"' }
$p = Start-Process $Setup -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', $tasks, "/LOG=`"$log`"" -PassThru -Wait
"installer exit code: $($p.ExitCode)"
for ($i = 0; $i -lt 20 -and -not $KeepVbCable -and (Get-VbCableDevices).Count -eq 0; $i++) { Start-Sleep -Milliseconds 500 }

Step 'After the install'
$exe = "$appDir\channel-router.exe"
"program installed: $(Test-Path $exe)"
if (Test-Path $exe) { "version: $((Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{6B0C3C5E-5B1E-4E7B-9C0B-6A6C1F0E7D21}_is1' -ErrorAction Ignore).DisplayVersion)" }
"Start menu shortcut: $(Test-Path "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Channel Router.lnk")"
$devices = Get-VbCableDevices
"VB-CABLE devices: $($devices.Count)"
$devices | ForEach-Object { "  $($_.FriendlyName)  [$($_.Status)]" }

Step 'What the installer said about VB-CABLE'
# Message boxes are suppressed in a silent install; the log still records them.
$lines = Select-String -Path $log -Pattern 'Downloading temporary file|Verification|Message box|VB-CABLE|Exception' -ErrorAction Ignore
if ($lines) { $lines | ForEach-Object { '  ' + ($_.Line -replace '^\S+ \S+\s+', '') } } else { '  nothing' }

if (Test-Path "$appDir\channel-router-cli.exe") {
    Step 'Devices the app sees'
    & "$appDir\channel-router-cli.exe" list 2>&1 | Select-String -Pattern 'virtual cable|CABLE' | ForEach-Object { '  ' + $_.Line.Trim() }
}

$ok = (Test-Path $exe) -and ($KeepVbCable -or $devices.Count -gt 0)
Step ($ok ? 'RESULT: installed' : 'RESULT: something is missing, see above')
"Full installer log: $log"
exit ($ok ? 0 : 1)
