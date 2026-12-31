param(
    [string]$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..\..")).Path,
    [long]$Scale = 100000,
    [string]$OutJson = ""
)
. (Join-Path $PSScriptRoot "_common.ps1")
$r = New-Result "index-validation"
Require-Cargo $r $OutJson
$tmp = New-OwnedTempDir
try {
    Push-Location $RepoRoot
    $testOut = & cargo test -p muxlayer-index --offline --no-fail-fast 2>&1 | Out-String
    Add-Check $r "index-crate-tests" ($testOut -match "test result: ok") ($testOut.Substring(0, [Math]::Min(400, $testOut.Length)))
    $benchOut = & cargo run --release -p muxlayer-index --bin muxlayer-index-bench -- --scales $Scale --work-dir $tmp 2>&1 | Out-String
    Pop-Location
    $jsonStart = $benchOut.IndexOf("{")
    if ($jsonStart -ge 0) {
        $measure = ($benchOut.Substring($jsonStart) | ConvertFrom-Json)
        $row = $measure.results[0]
        $r.metrics = [ordered]@{
            scale = $row.scale; writeTotalMs = $row.writeTotalMs; dbBytes = $row.dbBytes
            walPeakBytes = $row.walPeakBytes; crashRecoveryMs = $row.crashRecoveryMs; peakRssKb = $row.peakRssKb
        }
        Add-Check $r "full-index-built" ($row.files -ge $Scale) "files=$($row.files)"
        Add-Check $r "crash-recovery-under-5s" ($row.crashRecoveryMs -le 5000) "crashRecoveryMs=$($row.crashRecoveryMs)"
    } else {
        Add-Check $r "benchmark-output" $false $benchOut.Substring(0, [Math]::Min(400, $benchOut.Length))
    }
} finally { Remove-OwnedTempDir $tmp }
Complete-Result $r $OutJson
