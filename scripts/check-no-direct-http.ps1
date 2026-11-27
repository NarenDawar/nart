# Fails if `reqwest::` is used outside src-tauri/src/net/. All network access
# must go through net::NetDoor so it is logged and visible to the user.
# The one exception is the engine client in src-tauri/src/engine/llama.rs,
# which can only reach the local llama-server on 127.0.0.1.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$src = Join-Path $root 'src-tauri/src'
$sep = [IO.Path]::DirectorySeparatorChar
$allowedDir = (Join-Path $src 'net') + $sep
$allowedFiles = @(
    (Join-Path $src "engine${sep}llama.rs")
)

$offenders = @()
Get-ChildItem -Path $src -Recurse -Filter *.rs | ForEach-Object {
    if ($_.FullName.StartsWith($allowedDir, [StringComparison]::OrdinalIgnoreCase)) { return }
    foreach ($f in $allowedFiles) {
        if ([string]::Equals($_.FullName, $f, [StringComparison]::OrdinalIgnoreCase)) { return }
    }
    $hits = Select-String -Path $_.FullName -Pattern 'reqwest::' -SimpleMatch
    foreach ($h in $hits) { $offenders += "$($_.FullName):$($h.LineNumber)" }
}

if ($offenders.Count -gt 0) {
    Write-Host 'Direct HTTP use found outside src-tauri/src/net/. Go through net::NetDoor instead:'
    $offenders | ForEach-Object { Write-Host "  $_" }
    exit 1
}
Write-Host 'OK: no reqwest:: use outside src-tauri/src/net/ and src-tauri/src/engine/llama.rs'
