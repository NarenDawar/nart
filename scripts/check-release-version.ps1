# Fails unless a release tag (v1.2.3 or v1.2.3-beta.1) matches the version in
# tauri.conf.json, package.json and src-tauri/Cargo.toml, and the updater
# public key is set. Run by the release workflow before anything is built.
param([Parameter(Mandatory = $true)][string]$Tag)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot

if ($Tag -notmatch '^v(\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?)$') {
    Write-Error "Tag '$Tag' is not v<major>.<minor>.<patch>[-pre]."
    exit 1
}
$want = $Matches[1]

$tauri = (Get-Content -Raw (Join-Path $root 'src-tauri/tauri.conf.json') | ConvertFrom-Json).version
$node = (Get-Content -Raw (Join-Path $root 'package.json') | ConvertFrom-Json).version
$cargoText = Get-Content -Raw (Join-Path $root 'src-tauri/Cargo.toml')
$cargo = [regex]::Match($cargoText, '(?ms)^\[package\].*?^version\s*=\s*"([^"]+)"').Groups[1].Value

$bad = @()
if ($tauri -ne $want) { $bad += "tauri.conf.json has $tauri" }
if ($node -ne $want) { $bad += "package.json has $node" }
if ($cargo -ne $want) { $bad += "src-tauri/Cargo.toml has $cargo" }

$key = Get-Content -Raw (Join-Path $root 'src-tauri/src/updater/key.rs')
if ($key -match 'UPDATE_PUBKEY:\s*&str\s*=\s*""') {
    $bad += 'src-tauri/src/updater/key.rs: UPDATE_PUBKEY is empty, so no update could ever be installed'
}

if ($bad.Count -gt 0) {
    Write-Error ("Tag $Tag does not match:`n  " + ($bad -join "`n  "))
    exit 1
}
Write-Host "OK: $Tag matches all three versions and the updater key is set."
exit 0
