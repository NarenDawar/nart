# Release signing for the files Tauri does not sign itself.
#
#   sign-binaries.ps1               Signs every .exe and .dll in src-tauri/binaries
#                                   (llama-server and its DLLs) with Microsoft
#                                   Trusted Signing, before they are bundled.
#   sign-binaries.ps1 -Verify <dir> Checks every .exe and .dll under <dir> has a
#                                   valid Authenticode signature; fails otherwise.
#
# Signing needs trusted-signing-cli on PATH, signtool from the Windows SDK, and
# AZURE_CLIENT_ID, AZURE_CLIENT_SECRET, AZURE_TENANT_ID, AZURE_SIGNING_ENDPOINT,
# AZURE_SIGNING_ACCOUNT and AZURE_SIGNING_PROFILE in the environment.
param([string]$Verify)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot

if ($Verify) {
    $files = Get-ChildItem -Path $Verify -Recurse -File -Include *.exe, *.dll
    if ($files.Count -eq 0) { Write-Error "No .exe or .dll under $Verify"; exit 1 }
    $bad = @()
    foreach ($f in $files) {
        $sig = Get-AuthenticodeSignature -FilePath $f.FullName
        if ($sig.Status -ne 'Valid') { $bad += "$($sig.Status): $($f.FullName)" }
    }
    if ($bad.Count -gt 0) {
        Write-Error ("Not signed:`n  " + ($bad -join "`n  "))
        exit 1
    }
    Write-Host "OK: all $($files.Count) .exe and .dll files under $Verify are signed."
    exit 0
}

foreach ($name in 'AZURE_SIGNING_ENDPOINT', 'AZURE_SIGNING_ACCOUNT', 'AZURE_SIGNING_PROFILE') {
    if (-not [Environment]::GetEnvironmentVariable($name)) { Write-Error "$name is not set"; exit 1 }
}
$dir = Join-Path $root 'src-tauri/binaries'
$files = Get-ChildItem -Path $dir -File -Include *.exe, *.dll -Recurse |
    Where-Object { $_.FullName -notlike '*\.cache\*' }
if ($files.Count -eq 0) { Write-Error "Nothing to sign in $dir (run fetch-engine.ps1 first)"; exit 1 }
foreach ($f in $files) {
    & trusted-signing-cli -e $env:AZURE_SIGNING_ENDPOINT -a $env:AZURE_SIGNING_ACCOUNT `
        -c $env:AZURE_SIGNING_PROFILE -d Nart $f.FullName
    if ($LASTEXITCODE -ne 0) { Write-Error "Signing failed: $($f.FullName)"; exit 1 }
}
Write-Host "Signed $($files.Count) files in $dir."
exit 0
