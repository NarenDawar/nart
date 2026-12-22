# Fails when an .exe or .dll in a folder loads a C++ or OpenMP runtime DLL that
# is not in that folder. Windows does not come with these, so such an install
# only starts on PCs where another program happened to add them. The release
# workflow runs it on the installed app.
param([Parameter(Mandatory = $true)][string]$Dir)

$ErrorActionPreference = 'Stop'
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$dumpbin = & $vswhere -all -products * -property installationPath |
    ForEach-Object { Get-ChildItem -Path "$_\VC\Tools\MSVC\*\bin\Hostx64\x64\dumpbin.exe" -ErrorAction SilentlyContinue } |
    Select-Object -Last 1
if (-not $dumpbin) { throw 'dumpbin.exe not found. Install the Visual Studio C++ build tools.' }

$files = @(Get-ChildItem -Path $Dir -File | Where-Object { $_.Extension -in '.exe', '.dll' })
if ($files.Count -eq 0) { throw "No .exe or .dll in $Dir" }
$bad = @()
foreach ($f in $files) {
    $out = & $dumpbin.FullName /nologo /dependents $f.FullName
    if ($LASTEXITCODE -ne 0) { throw "dumpbin could not read $($f.FullName)" }
    foreach ($line in $out) {
        $dll = $line.Trim()
        if ($dll -match '^(msvcp|vcruntime|vcomp|concrt|libomp)\w*\.dll$' -and
            -not (Test-Path (Join-Path $Dir $dll))) {
            $bad += "$($f.Name) needs $dll"
        }
    }
}
if ($bad.Count -gt 0) {
    Write-Host ("Runtime DLLs missing from ${Dir}:`n  " + ($bad -join "`n  "))
    exit 1
}
Write-Host "OK: the $($files.Count) .exe and .dll files in $Dir have the runtime DLLs they need."
exit 0
