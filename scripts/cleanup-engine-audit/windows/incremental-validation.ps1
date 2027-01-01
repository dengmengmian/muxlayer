param(
    [string]$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..\..")).Path,
    [string]$OutJson = ""
)
. (Join-Path $PSScriptRoot "_common.ps1")
$r = New-Result "incremental-validation"
Require-Cargo $r $OutJson
$tmp = New-OwnedTempDir
try {
    Push-Location $RepoRoot
    # Exercises the 24 incremental index scenarios and watcher unit tests
    # (EventQueue folding/overflow + pure USN cursor state machine). Real
    # ReadDirectoryChangesW / USN runtime validation requires a Windows host
    # and is tracked separately (WINDOWS_NATIVE_RUNTIME).
    $out = & cargo test -p muxlayer-index --offline --no-fail-fast --test incremental_test 2>&1 | Out-String
    $watcher = & cargo test -p muxlayer-index --offline --no-fail-fast --lib -- watcher 2>&1 | Out-String
    Pop-Location
    Add-Check $r "incremental-24-scenarios" ($out -match "test result: ok") ($out.Substring(0, [Math]::Min(400, $out.Length)))
    Add-Check $r "watcher-unit-tests" ($watcher -match "test result: ok") ($watcher.Substring(0, [Math]::Min(400, $watcher.Length)))
    $r.metrics.adminUsnCapability = if ($r.isAdmin) { "usn_available" } else { "notify_fallback_expected" }
} finally { Remove-OwnedTempDir $tmp }
Complete-Result $r $OutJson
