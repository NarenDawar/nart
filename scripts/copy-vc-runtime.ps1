# Copies the Visual C++ runtime DLLs that Nart and its engine load into
# src-tauri/binaries, so the installer puts them beside the app and a PC
# without the runtime can still run it. They come from the redistributable
# folder of the Visual Studio build tools, never from System32. Run by
# fetch-engine.ps1.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$binDir = Join-Path $root 'src-tauri/binaries'
$needed = 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll'

$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
if (-not (Test-Path $vswhere)) { throw 'vswhere.exe not found. Install the Visual Studio C++ build tools.' }
$crt = & $vswhere -all -products * -property installationPath |
    ForEach-Object { Get-ChildItem -Path "$_\VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT" -Directory -ErrorAction SilentlyContinue } |
    Where-Object { $_.Parent.Parent.Name -match '^\d+\.\d+\.\d+$' } |
    Sort-Object { [version]$_.Parent.Parent.Name } |
    Select-Object -Last 1
if (-not $crt) { throw 'No Visual C++ redistributable files found. Install the Visual Studio C++ build tools.' }

foreach ($name in $needed) {
    $source = Join-Path $crt.FullName $name
    if (-not (Test-Path $source)) { throw "$name is missing from $($crt.FullName)" }
    $sig = Get-AuthenticodeSignature -FilePath $source
    if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation') {
        throw "$source does not have a valid Microsoft signature ($($sig.Status))"
    }
    Copy-Item -Path $source -Destination (Join-Path $binDir $name) -Force
}
Write-Host "Visual C++ runtime $($crt.Parent.Parent.Name) copied to $binDir"
