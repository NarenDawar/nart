# Downloads the pinned llama.cpp build named in src-tauri/engine.lock from the
# official ggml-org/llama.cpp GitHub release, verifies its sha256, and puts
# llama-server (renamed to Tauri's sidecar name) and its DLLs in src-tauri/binaries/.
# The zip is cached in src-tauri/binaries/.cache so reruns do not download again.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$lockPath = Join-Path $root 'src-tauri/engine.lock'
$binDir = Join-Path $root 'src-tauri/binaries'
$cacheDir = Join-Path $binDir '.cache'

function Read-LockValue([string]$text, [string]$key) {
    $m = [regex]::Match($text, "(?m)^\s*$key\s*=\s*`"([^`"]+)`"")
    if (-not $m.Success) { throw "engine.lock is missing '$key'" }
    return $m.Groups[1].Value
}

function Get-Sha256([string]$path) {
    return (Get-FileHash -Algorithm SHA256 -Path $path).Hash.ToLowerInvariant()
}

$lock = Get-Content -Raw -Path $lockPath
$lock = ($lock -split '(?m)^\[cuda\]\s*$')[0]
$build = Read-LockValue $lock 'build'
$asset = Read-LockValue $lock 'asset'
$expected = (Read-LockValue $lock 'sha256').ToLowerInvariant()

New-Item -ItemType Directory -Force -Path $cacheDir | Out-Null
$zip = Join-Path $cacheDir $asset
$url = "https://github.com/ggml-org/llama.cpp/releases/download/$build/$asset"

if ((Test-Path $zip) -and ((Get-Sha256 $zip) -ne $expected)) {
    Write-Host "Cached $asset does not match engine.lock; downloading again."
    Remove-Item -Force $zip
}
if (-not (Test-Path $zip)) {
    Write-Host "Downloading $url"
    $ProgressPreference = 'SilentlyContinue'
    Invoke-WebRequest -Uri $url -OutFile $zip -UseBasicParsing
}
$actual = Get-Sha256 $zip
if ($actual -ne $expected) {
    Remove-Item -Force $zip
    throw "sha256 mismatch for ${asset}: expected $expected, got $actual"
}
Write-Host "sha256 OK ($expected)"

$extract = Join-Path $cacheDir "extract-$build"
if (Test-Path $extract) { Remove-Item -Recurse -Force $extract }
Expand-Archive -Path $zip -DestinationPath $extract

$server = Get-ChildItem -Path $extract -Recurse -Filter 'llama-server.exe' | Select-Object -First 1
if (-not $server) { throw "llama-server.exe not found in $asset" }

# Replace previous sidecar files so DLLs from an older build never linger.
Get-ChildItem -Path $binDir -File |
    Where-Object { $_.Name -like '*.dll' -or $_.Name -like 'llama-server*' } |
    Remove-Item -Force
Copy-Item -Path $server.FullName -Destination (Join-Path $binDir 'llama-server-x86_64-pc-windows-msvc.exe')
# llama-server.exe is a small launcher for llama-server-impl.dll; the other
# tools' *-impl.dll files are not needed.
Get-ChildItem -Path $server.DirectoryName -Filter '*.dll' |
    Where-Object { $_.Name -notlike 'llama-*-impl.dll' -or $_.Name -eq 'llama-server-impl.dll' } |
    Copy-Item -Destination $binDir
Remove-Item -Recurse -Force $extract

# The launcher is useless without its implementation DLL; fail loudly if it is missing.
foreach ($needed in @('llama-server-x86_64-pc-windows-msvc.exe', 'llama-server-impl.dll', 'llama.dll', 'ggml.dll')) {
    if (-not (Test-Path (Join-Path $binDir $needed))) { throw "$needed was not installed in $binDir" }
}

# The engine and the app load the Visual C++ runtime; ship it with them.
& (Join-Path $PSScriptRoot 'copy-vc-runtime.ps1')

Write-Host "llama.cpp $build installed in $binDir"
