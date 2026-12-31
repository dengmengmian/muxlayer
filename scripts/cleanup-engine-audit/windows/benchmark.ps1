param(
    [string]$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..\..")).Path,
    [string]$RootPath = "",
    [long]$Scale = 100000,
    [string]$OutJson = ""
)
. (Join-Path $PSScriptRoot "_common.ps1")
$r = New-Result "benchmark"
Require-Cargo $r $OutJson
$tmp = New-OwnedTempDir
try {
    Push-Location $RepoRoot
    $benchOut = & cargo run --release -p muxlayer-index --bin muxlayer-index-bench -- --scales $Scale --work-dir $tmp 2>&1 | Out-String
    Pop-Location
    $jsonStart = $benchOut.IndexOf("{")
    if ($jsonStart -ge 0) {
        $m = ($benchOut.Substring($jsonStart) | ConvertFrom-Json)
        $r.metrics.synthetic = $m.results
        $row = $m.results[0]
        Add-Check $r "synthetic-index" ($row.files -ge $Scale) "files=$($row.files)"
    } else { Add-Check $r "synthetic-index" $false "no JSON output" }
    if ($RootPath -ne "") {
        if (-not (Test-Path $RootPath)) { Add-Check $r "real-root-exists" $false $RootPath }
        else {
            $db = Join-Path $tmp "real.sqlite"
            $realOut = & cargo run --release -p muxlayer-index --bin muxlayer-index-real -- $RootPath $db 2>&1 | Out-String
            $s = $realOut.IndexOf("{")
            if ($s -ge 0) {
                $real = ($realOut.Substring($s) | ConvertFrom-Json)
                $r.metrics.realReadOnly = $real
                Add-Check $r "real-readonly-index" ($real.files -gt 0) "files=$($real.files) wallMs=$($real.wallMs)"
            } else { Add-Check $r "real-readonly-index" $false "no JSON output" }
        }
    }
} finally { Remove-OwnedTempDir $tmp }
Complete-Result $r $OutJson
