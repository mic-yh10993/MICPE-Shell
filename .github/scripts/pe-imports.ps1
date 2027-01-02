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
    $imports = & $dump.FullName /nologo /imports:shell32.dll "$dir/$exe"
    if ($LASTEXITCODE) { throw "dumpbin imports failed: $exe" }
    if ($imports -match '\sSHGetImageList\s*$') { throw "Static SHGetImageList import in $exe" }
    $xaml = @($dlls -match '^(?:windows\.ui\.xaml|microsoft\.ui\.|microsoft\.windowsappruntime|windowsappruntime|coremessagingxp|wincorlib)')
    if ($xaml) { throw "PE1 requires native Win32: $exe imports $xaml" }
    $runtime = @($dlls -match '^(?:mscoree|coreclr|clr|hostfxr|hostpolicy|vcruntime\d+\w*|msvc[pr]\d+\w*|vcomp\d+\w*|concrt\d+\w*)\.dll$')
    if ($runtime) { throw "PE1 cannot depend on CLR or VC redistributable: $exe imports $runtime" }
    # Sharing the blob only saves space if it is not ALSO embedded.
    $bytes = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes((Resolve-Path "$dir/$exe").Path))
    $blob = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes((Resolve-Path 'common/src/fluent_data.bin').Path))
    if ($bytes.Contains($blob)) { throw "Duplicated mask file in $exe" }
}
$rows | Add-Content -Encoding utf8 $env:GITHUB_STEP_SUMMARY
$rows | Set-Content -Encoding utf8 'staging/imports.md'
if ($blocked.Count) { throw "Static DWM dependency on stripped PE: $($blocked -join ', ')" }
