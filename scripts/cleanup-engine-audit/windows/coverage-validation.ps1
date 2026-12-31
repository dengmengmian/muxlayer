param(
    [string]$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..\..")).Path,
    [string]$OutJson = ""
)
. (Join-Path $PSScriptRoot "_common.ps1")
$r = New-Result "coverage-validation"
Require-Cargo $r $OutJson
$tmp = New-OwnedTempDir
try {
    Push-Location $RepoRoot
    $out = & cargo test -p muxlayer-index --offline --no-fail-fast -- coverage 2>&1 | Out-String
    $excl = & cargo test -p muxlayer-index --offline --no-fail-fast -- excluded 2>&1 | Out-String
    Pop-Location
    Add-Check $r "coverage-record-and-errors" ($out -match "test result: ok") ($out.Substring(0, [Math]::Min(400, $out.Length)))
    Add-Check $r "exclusions-not-indexed" ($excl -match "test result: ok") ($excl.Substring(0, [Math]::Min(400, $excl.Length)))
} finally { Remove-OwnedTempDir $tmp }
Complete-Result $r $OutJson
