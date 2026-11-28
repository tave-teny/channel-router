# Installs Channel Router for the current user on Windows.
#
#   irm https://raw.githubusercontent.com/tave-teny/channel-router/main/install.ps1 | iex
#
# It downloads the latest release, unpacks it under %LOCALAPPDATA%\Programs, adds a
# Start menu shortcut and reports whether a virtual audio cable is installed. It does
# not need administrator rights and does not install any driver.
#
# To install from a zip you already have, save this script and run:
#   .\install.ps1 -ZipPath .\channel-router-windows-x64.zip
param(
    [string]$ZipPath,
    [switch]$NoLaunch
)

$ErrorActionPreference = 'Stop'
$repo = 'tave-teny/channel-router'
$asset = 'channel-router-windows-x64.zip'
$dest = Join-Path $env:LOCALAPPDATA 'Programs\ChannelRouter'
$exe = Join-Path $dest 'channel-router.exe'

$temp = $null
if (-not $ZipPath) {
    $temp = Join-Path ([IO.Path]::GetTempPath()) ("channel-router-" + [Guid]::NewGuid().ToString('N') + '.zip')
    $url = "https://github.com/$repo/releases/latest/download/$asset"
    Write-Host "Downloading $url"
    Invoke-WebRequest -Uri $url -OutFile $temp -UseBasicParsing
    $ZipPath = $temp
}

# A running copy keeps its files locked, so close it before replacing them.
Get-Process -Name 'channel-router' -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 300

New-Item -ItemType Directory -Force $dest | Out-Null
Expand-Archive -Path $ZipPath -DestinationPath $dest -Force
if ($temp) { Remove-Item $temp -Force }
if (-not (Test-Path $exe)) { throw "The archive did not contain channel-router.exe" }

$startMenu = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'
$shortcut = (New-Object -ComObject WScript.Shell).CreateShortcut((Join-Path $startMenu 'Channel Router.lnk'))
$shortcut.TargetPath = $exe
$shortcut.WorkingDirectory = $dest
$shortcut.Description = 'Routes audio interface channels to a virtual cable for browser apps'
$shortcut.Save()

Write-Host ""
Write-Host "Channel Router is installed in $dest"
Write-Host "Start it from the Start menu: Channel Router"

# Windows may show the playback end under a localized name such as "Speakers", so
# match on the driver name that every VB-CABLE endpoint carries.
$cable = @(Get-PnpDevice -Class AudioEndpoint -PresentOnly -ErrorAction SilentlyContinue |
    Where-Object { $_.FriendlyName -like '*VB-Audio Virtual Cable*' })
Write-Host ""
if ($cable.Count -gt 0) {
    Write-Host "Virtual cable found: VB-CABLE"
} else {
    Write-Host "No virtual audio cable was found. Channel Router needs one."
    Write-Host "Install VB-CABLE from https://vb-audio.com/Cable/ (www.vb-cable.com)."
    Write-Host "VB-CABLE is a donationware, all participations are welcome."
}
Write-Host "Setup guide: https://github.com/$repo/blob/main/docs/guide.md"

if (-not $NoLaunch) { Start-Process $exe -WorkingDirectory $dest }
