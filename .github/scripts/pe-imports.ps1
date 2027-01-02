# SPDX-License-Identifier: GPL-3.0-or-later
# Read the actual x64 binaries, not the features enabled on a Rust binding.
$ErrorActionPreference = 'Stop'
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs = & $vswhere -latest -property installationPath
$dump = Get-ChildItem "$vs\VC\Tools\MSVC\*\bin\Hostx64\x64\dumpbin.exe" |
    Sort-Object FullName -Descending | Select-Object -First 1
if (!$dump) { throw 'dumpbin.exe not found' }
$rows = @('| EXE | 直接导入（加载期必需） |', '|---|---|')
$blocked = @()
foreach ($name in 'Shell','Explorer','TaskMgr','Settings','Panels','Archive') {
    $dir = if ($name -eq 'Shell') { 'staging' } else { 'target/release' }
    $exe = "MICPE-$name.exe"
    $out = & $dump.FullName /nologo /dependents "$dir/$exe"
    if ($LASTEXITCODE) { throw "dumpbin failed: $exe" }
    $dlls = @($out | ForEach-Object {
        if ($_ -match '^\s*([\w.-]+\.dll)\s*$') { $Matches[1].ToLowerInvariant() }
    } | Sort-Object -Unique)
    if ('kernel32.dll' -notin $dlls) { throw "Missing import data: $exe" }
    $rows += "| $exe | $($dlls -join ', ') |"
    Write-Host $rows[-1]
    if ($dlls -contains 'dwmapi.dll') { $blocked += $exe }
}
$rows | Add-Content -Encoding utf8 $env:GITHUB_STEP_SUMMARY
$rows | Set-Content -Encoding utf8 'staging/imports.md'
if ($blocked.Count) { throw "Static DWM dependency on stripped PE: $($blocked -join ', ')" }
