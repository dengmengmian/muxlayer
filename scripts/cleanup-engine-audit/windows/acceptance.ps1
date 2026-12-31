<#
MuxLayer R9 Windows 原生日志验收脚本（只读）。

用途：在 Windows 10/11 真机上验证 windows-native-scanner PoC 与本轮审计结论。
要求：
  - 先在 Windows 上执行 `cargo build --release`（本目录上一级 windows-native-scanner）。
  - 脚本只在 `$env:TEMP\muxlayer-r9-win-fixture` 创建受控夹具，不触碰用户目录、
    不删除真实文件；可选整盘扫描只读。
  - 普通用户即可运行 scan 子命令；usn 子命令需要管理员且仅 NTFS。

用法：
  powershell -ExecutionPolicy Bypass -File acceptance.ps1 `
      -PocPath .\windows-native-scanner\target\release\windows-native-scanner-poc.exe `
      -OutputDir .\r9-win-results
#>
param(
    [Parameter(Mandatory = $true)][string]$PocPath,
    [string]$OutputDir = ".\r9-win-results",
    [string]$FullVolumeRoot = "",
    [switch]$SkipUsn
)

$ErrorActionPreference = "Stop"
$result = [ordered]@{
    timestamp        = (Get-Date).ToString("o")
    os               = (Get-CimInstance Win32_OperatingSystem | Select-Object Caption, Version, BuildNumber | ConvertTo-Json -Compress)
    cpu              = (Get-CimInstance Win32_Processor | Select-Object -First 1 Name, NumberOfCores, NumberOfLogicalProcessors | ConvertTo-Json -Compress)
    memoryBytes      = (Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory
    powershell       = $PSVersionTable.PSVersion.ToString()
    isAdmin          = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    pocPath          = (Resolve-Path $PocPath).Path
    checks           = @()
    status           = "NOT_EXECUTED"
}

New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$fixture = Join-Path $env:TEMP "muxlayer-r9-win-fixture"
if (Test-Path $fixture) { Remove-Item -Recurse -Force $fixture }
New-Item -ItemType Directory -Force -Path $fixture | Out-Null

function Add-Check($name, $pass, $detail) {
    $script:result.checks += [ordered]@{ name = $name; pass = [bool]$pass; detail = $detail }
}

# ---- Fixture: 20 dirs x 50 files, 1 hardlink, 1 sparse file, 1 symlink attempt ----
$fileCount = 0
for ($d = 0; $d -lt 20; $d++) {
    $dir = Join-Path $fixture ("d{0:D2}" -f $d)
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    for ($f = 0; $f -lt 50; $f++) {
        $p = Join-Path $dir ("f{0:D2}.bin" -f $f)
        [System.IO.File]::WriteAllBytes($p, (New-Object byte[] (1024 + ($f * 7))))
        $fileCount++
    }
}
$hardSrc = Join-Path $fixture "d00\f00.bin"
$hardDst = Join-Path $fixture "d01\f00-hardlink.bin"
try { New-Item -ItemType HardLink -Path $hardDst -Target $hardSrc -ErrorAction Stop | Out-Null } catch {
    Add-Check "hardlink-created" $false $_.Exception.Message
}
$sparse = Join-Path $fixture "sparse-64mb.bin"
$fs = [System.IO.File]::Create($sparse)
$fs.SetLength(64MB); $fs.Close()
try { & fsutil sparse setflag $sparse | Out-Null; & fsutil sparse setrange $sparse 0 67108864 | Out-Null } catch {}
try { New-Item -ItemType SymbolicLink -Path (Join-Path $fixture "d00\link-to-f01") -Target (Join-Path $fixture "d00\f01.bin") -ErrorAction Stop | Out-Null } catch {}

# ---- Scan fixture ----
$scanOut = Join-Path $OutputDir "win-scan-fixture.json"
$scanText = & $PocPath scan $fixture 4 2> (Join-Path $OutputDir "win-scan-fixture.stderr")
$scanText | Set-Content -Encoding UTF8 $scanOut
try {
    $scan = $scanText | ConvertFrom-Json
    Add-Check "fixture-files" ($scan.files -ge $fileCount) "expected>=$fileCount got=$($scan.files)"
    Add-Check "fixture-allocated-gt-0" ($scan.allocatedBytes -gt 0) "allocatedBytes=$($scan.allocatedBytes)"
    Add-Check "fixture-logical-gt-0" ($scan.logicalBytes -gt 0) "logicalBytes=$($scan.logicalBytes)"
    Add-Check "fixture-walls-positive" ($scan.wallMs -ge 0) "wallMs=$($scan.wallMs)"
    Add-Check "fixture-errors" ($scan.errors -le 5) "errors=$($scan.errors)"
} catch {
    Add-Check "fixture-json-parse" $false $_.Exception.Message
}

# ---- Optional USN enumeration (admin + NTFS only) ----
if (-not $SkipUsn) {
    $drive = ($fixture.Substring(0, 1))
    $usnOut = Join-Path $OutputDir "win-usn.json"
    $usnText = & $PocPath usn $drive 2> (Join-Path $OutputDir "win-usn.stderr")
    $usnText | Set-Content -Encoding UTF8 $usnOut
    try {
        $usn = $usnText | ConvertFrom-Json
        if ($result.isAdmin) {
            Add-Check "usn-admin-run" ($usn.ok -eq $true) ($usn | ConvertTo-Json -Compress)
        } else {
            Add-Check "usn-nonadmin-expected-failure" ($usn.ok -eq $false) "non-admin must not assume volume handle access"
        }
    } catch { Add-Check "usn-json-parse" $false $_.Exception.Message }
}

# ---- Optional read-only volume root scan benchmark ----
if ($FullVolumeRoot -ne "") {
    $fullOut = Join-Path $OutputDir "win-scan-volume.json"
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $fullText = & $PocPath scan $FullVolumeRoot 4 2> (Join-Path $OutputDir "win-scan-volume.stderr")
    $sw.Stop()
    $fullText | Set-Content -Encoding UTF8 $fullOut
    try {
        $full = $fullText | ConvertFrom-Json
        Add-Check "volume-scan-completed" ($full.dirs -gt 0) "dirs=$($full.dirs) files=$($full.files) wallMs=$($full.wallMs)"
    } catch { Add-Check "volume-json-parse" $false $_.Exception.Message }
}

$failed = @($result.checks | Where-Object { -not $_.pass })
$result.status = if ($failed.Count -eq 0) { "PASS" } else { "FAIL" }
$result | ConvertTo-Json -Depth 6 | Set-Content -Encoding UTF8 (Join-Path $OutputDir "acceptance-result.json")
Write-Host ("R9 Windows acceptance: {0} ({1} checks, {2} failed)" -f $result.status, $result.checks.Count, $failed.Count)
if ($failed.Count -gt 0) { exit 1 }
