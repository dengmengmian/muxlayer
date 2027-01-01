# Shared helpers for the R9 Batch A.1 Windows acceptance scripts.
# Only ever creates/removes the uniquely named directory it owns under %TEMP%.

function New-OwnedTempDir {
    param([string]$Prefix = "muxlayer-r9-a1")
    $id = [Guid]::NewGuid().ToString("N")
    $base = [System.IO.Path]::GetFullPath($env:TEMP)
    $dir = Join-Path $base ("{0}-{1}" -f $Prefix, $id)
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    return $dir
}

function Remove-OwnedTempDir {
    param([string]$Dir)
    if ([string]::IsNullOrWhiteSpace($Dir)) { return }
    $base = [System.IO.Path]::GetFullPath($env:TEMP).TrimEnd('\') + '\'
    $full = [System.IO.Path]::GetFullPath($Dir).TrimEnd('\')
    if (-not $full.StartsWith($base, [System.StringComparison]::OrdinalIgnoreCase)) {
        Write-Warning "refusing to delete path outside TEMP: $full"
        return
    }
    if (Test-Path $full) { Remove-Item -Recurse -Force $full }
}

function New-Result {
    param([string]$Name)
    return [ordered]@{
        script    = $Name
        timestamp = (Get-Date).ToString("o")
        isAdmin   = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
        status    = "NOT_EXECUTED"
        checks    = @()
        metrics   = [ordered]@{}
    }
}

function Add-Check {
    param($Result, [string]$Name, [bool]$Pass, [string]$Detail)
    $Result.checks += [ordered]@{ name = $Name; pass = $Pass; detail = $Detail }
}

function Complete-Result {
    param($Result, [string]$OutJson)
    $failed = @($Result.checks | Where-Object { -not $_.pass })
    $Result.status = if ($failed.Count -eq 0 -and $Result.checks.Count -gt 0) { "PASS" } else { "FAIL" }
    $json = $Result | ConvertTo-Json -Depth 8
    if ($OutJson) { $json | Set-Content -Encoding UTF8 $OutJson }
    Write-Host $json
    if ($Result.status -ne "PASS") { exit 1 }
}

function Require-Cargo {
    param($Result, [string]$OutJson)
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        $Result.status = "BLOCKED"
        $Result | Add-Member -NotePropertyName reason -NotePropertyValue "cargo not found on PATH" -Force
        $json = $Result | ConvertTo-Json -Depth 8
        if ($OutJson) { $json | Set-Content -Encoding UTF8 $OutJson }
        Write-Host $json
        exit 2
    }
}
