# Builds Release and packages distribution zips into dist\.
# - IGMMDisabler-<version>-bin.zip  : DLL + README + LICENSE
# - IGMMDisabler-<version>-src.zip  : minimal buildable source (main.cpp, CMake, build script, LICENSE)
param(
    [string]$Version = '1.0.0',
    # Skip the build step and repackage from the existing DLL.
    [switch]$NoBuild
)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$dist = Join-Path $root 'dist'

if (-not $NoBuild) {
    # Pin production config: the cache may still hold IGMM_RE_LOGGER=ON from RE sessions.
    cmake -B (Join-Path $root 'build') -S $root -DIGMM_RE_LOGGER=OFF
    cmake --build (Join-Path $root 'build') --config Release
    if ($LASTEXITCODE -ne 0) {
        throw "Build failed (exit $LASTEXITCODE). If the error is a copy failure to the game directory, close the game first."
    }
}

$dll = Join-Path $root 'build\Release\IGMMDisabler.dll'
if (-not (Test-Path $dll)) { throw "DLL not found: $dll (build the project first)" }

Remove-Item $dist -Recurse -Force -ErrorAction SilentlyContinue

function New-Package([string]$name, [hashtable]$files) {
    $stage = Join-Path $dist "stage\$name"
    foreach ($entry in $files.GetEnumerator()) {
        $destDir = Join-Path $stage $entry.Value
        New-Item $destDir -ItemType Directory -Force | Out-Null
        Copy-Item $entry.Key $destDir
    }
    Compress-Archive -Path $stage -DestinationPath (Join-Path $dist "$name.zip")
}

New-Package "IGMMDisabler-$Version-bin" @{
    $dll                        = 'IGMMDisabler'
    "$root\README.md"           = 'IGMMDisabler'
    "$root\LICENSE"             = 'IGMMDisabler'
}

New-Package "IGMMDisabler-$Version-src" @{
    "$root\CMakeLists.txt"      = 'IGMMDisabler'
    "$root\build.ps1"           = 'IGMMDisabler'
    "$root\README.md"           = 'IGMMDisabler'
    "$root\LICENSE"             = 'IGMMDisabler'
    "$root\src\main.cpp"        = 'IGMMDisabler\src'
}

Remove-Item (Join-Path $dist 'stage') -Recurse -Force
Write-Output "Packaged:"
Get-ChildItem $dist -Filter *.zip | ForEach-Object { Write-Output "  $($_.FullName)" }
