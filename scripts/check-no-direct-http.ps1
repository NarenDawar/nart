# Fails if `reqwest::` is used outside src-tauri/src/net/. All network access
# must go through net::NetDoor so it is logged and visible to the user.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$src = Join-Path $root 'src-tauri/src'
$allowed = (Join-Path $src 'net') + [IO.Path]::DirectorySeparatorChar

$offenders = @()
Get-ChildItem -Path $src -Recurse -Filter *.rs | ForEach-Object {
    if ($_.FullName.StartsWith($allowed, [StringComparison]::OrdinalIgnoreCase)) { return }
    $hits = Select-String -Path $_.FullName -Pattern 'reqwest::' -SimpleMatch
    foreach ($h in $hits) { $offenders += "$($_.FullName):$($h.LineNumber)" }
}

if ($offenders.Count -gt 0) {
    Write-Host 'Direct HTTP use found outside src-tauri/src/net/. Go through net::NetDoor instead:'
    $offenders | ForEach-Object { Write-Host "  $_" }
    exit 1
}
Write-Host 'OK: no reqwest:: use outside src-tauri/src/net/'
