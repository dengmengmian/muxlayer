#requires -RunAsAdministrator
<#
.SYNOPSIS
  Installs the MeshVia Windows VPN host service for the current (elevated) user.

.NOTES
  - Review native/windows/README.md and ADR-0004 before distributing wintun.dll.
  - The service binary and Wintun DLL are not signed in P0.
  - Run from the target user's elevated PowerShell so the user SID is correct.
#>
param(
    [Parameter(Mandatory = $true)][string]$BinaryPath,
    [Parameter(Mandatory = $true)][string]$WintunDllPath,
    [string]$InstallDir = "$env:ProgramFiles\MeshVia",
    [string]$ServiceName = "MeshViaVpnHost",
    [string]$AllowedUserSid = ""
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path $BinaryPath)) { throw "Binary not found: $BinaryPath" }
if (-not (Test-Path $WintunDllPath)) { throw "Wintun DLL not found: $WintunDllPath" }

$identity = [System.Security.Principal.WindowsIdentity]::GetCurrent()
$sid = if ([string]::IsNullOrWhiteSpace($AllowedUserSid)) {
    $identity.User.Value
} else {
    $AllowedUserSid
}
if ($sid -notmatch '^S-1-[0-9-]+$') { throw "Invalid allowed user SID: $sid" }

New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
Copy-Item -Force $BinaryPath (Join-Path $InstallDir "meshvia-vpn-host.exe")
Copy-Item -Force $WintunDllPath (Join-Path $InstallDir "wintun.dll")

$configDir = Join-Path $env:ProgramData "MeshVia"
New-Item -ItemType Directory -Force -Path $configDir | Out-Null
$configPath = Join-Path $configDir "service.json"
$json = @{ allowed_sid = $sid } | ConvertTo-Json
[System.IO.File]::WriteAllText(
    $configPath,
    $json,
    (New-Object System.Text.UTF8Encoding($false))
)

# Only SYSTEM and Administrators may modify the service allowlist. Use SIDs so
# localized group names cannot break the ACL.
& icacls $configDir /inheritance:r /grant:r "*S-1-5-18:(OI)(CI)F" "*S-1-5-32-544:(OI)(CI)F" | Out-Null
if ($LASTEXITCODE -ne 0) { throw "Failed to secure $configDir" }

$binary = Join-Path $InstallDir "meshvia-vpn-host.exe"
$existing = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
if ($existing) {
    & sc.exe config $ServiceName binPath= "`"$binary`"" start= auto | Out-Null
} else {
    & sc.exe create $ServiceName binPath= "`"$binary`"" start= auto DisplayName= "MeshVia VPN Host" | Out-Null
}
if ($LASTEXITCODE -ne 0) { throw "Failed to create/configure the service" }

& sc.exe start $ServiceName | Out-Null
if ($LASTEXITCODE -ne 0) { throw "Failed to start the service. Check Event Viewer and $configDir\service.log" }

Write-Host "MeshVia VPN host service installed for SID $sid."
Write-Host "Control pipe: \\.\pipe\meshvia-control (ACL: SYSTEM, Administrators, installing user)."
Write-Host "Uninstall: sc.exe stop $ServiceName; sc.exe delete $ServiceName; remove $InstallDir and $configDir."
