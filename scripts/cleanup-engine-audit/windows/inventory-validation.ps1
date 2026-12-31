param(
    [string]$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..\..")).Path,
    [string]$OutJson = ""
)
. (Join-Path $PSScriptRoot "_common.ps1")
$r = New-Result "inventory-validation"
Require-Cargo $r $OutJson
$tmp = New-OwnedTempDir
try {
    # Controlled fixture: files, hardlink, sparse file, directory, reparse attempt.
    $dir = Join-Path $tmp "fixture"
    New-Item -ItemType Directory -Force -Path (Join-Path $dir "sub") | Out-Null
    [System.IO.File]::WriteAllBytes((Join-Path $dir "a.bin"), (New-Object byte[] 65536))
    [System.IO.File]::WriteAllBytes((Join-Path $dir "sub\b.bin"), (New-Object byte[] 4096))
    try { New-Item -ItemType HardLink -Path (Join-Path $dir "a-hard.bin") -Target (Join-Path $dir "a.bin") -ErrorAction Stop | Out-Null } catch { Add-Check $r "hardlink-fixture" $false $_.Exception.Message }
    $sparse = Join-Path $dir "sparse.bin"
    $fs = [System.IO.File]::Create($sparse); $fs.SetLength(16MB); $fs.Close()
    try { & fsutil sparse setflag $sparse | Out-Null } catch {}
    $out = & cargo test -p muxlayer-cleanup --offline --no-fail-fast -- inventory 2>&1 | Out-String
    $passed = ($out -match "test result: ok")
    Add-Check $r "cleanup-inventory-tests" $passed ($out.Substring(0, [Math]::Min(400, $out.Length)))
    $r.metrics.fixture = $dir
    $r.metrics.adminUsnCapability = if ($r.isAdmin) { "may_query" } else { "standard_user_fallback_expected" }
} finally { Remove-OwnedTempDir $tmp }
Complete-Result $r $OutJson
