# Builds and packages reproducible zips in dist\:
#   1. FasterKeyboardAndControllerUISwitching-<version>.zip      (user release for Native Mod Loader, no source code)
#   2. FasterKeyboardAndControllerUISwitching-<version>-src.zip  (source and checks, no internal docs/research/tools)
$ErrorActionPreference = 'Stop'
& "$PSScriptRoot\build.ps1" -RequireExe

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

function Write-ReproducibleZip {
    param(
        [Parameter(Mandatory)][string]$SourceDir,
        [Parameter(Mandatory)][string]$DestinationZip,
        [string]$RootPrefix = ''
    )
    $resolvedRoot = (Resolve-Path $SourceDir).Path.TrimEnd('\', '/')
    $fixedTime = [DateTimeOffset]::new(2026, 1, 1, 0, 0, 0, [TimeSpan]::Zero)
    if (Test-Path $DestinationZip) { Remove-Item $DestinationZip -Force }

    $files = Get-ChildItem $resolvedRoot -Recurse -File | Sort-Object {
        $_.FullName.Substring($resolvedRoot.Length + 1).Replace('\', '/')
    }
    $stream = [System.IO.File]::Open($DestinationZip, [System.IO.FileMode]::Create)
    try {
        $archive = [System.IO.Compression.ZipArchive]::new($stream, [System.IO.Compression.ZipArchiveMode]::Create)
        try {
            foreach ($file in $files) {
                $rel = $file.FullName.Substring($resolvedRoot.Length + 1).Replace('\', '/')
                $entryName = if ($RootPrefix) { "$RootPrefix/$rel" } else { $rel }
                $entry = $archive.CreateEntry($entryName, [System.IO.Compression.CompressionLevel]::Optimal)
                $entry.LastWriteTime = $fixedTime
                $inStream = [System.IO.File]::OpenRead($file.FullName)
                try {
                    $outStream = $entry.Open()
                    try { $inStream.CopyTo($outStream) } finally { $outStream.Dispose() }
                }
                finally { $inStream.Dispose() }
            }
        }
        finally { $archive.Dispose() }
    }
    finally { $stream.Dispose() }
}

function Write-CleanReadme {
    param([string]$From, [string]$To)
    # The picture is on the mod page and docs/ is excluded from both archives.
    $lines = (Get-Content $From) -notmatch '^!\['
    [System.IO.File]::WriteAllText($To, ($lines -join "`n") + "`n", [System.Text.UTF8Encoding]::new($false))
}

$version = (Select-String "$PSScriptRoot\Cargo.toml" -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$dist = "$PSScriptRoot\dist"

# --- 1. User release archive (DLL + optional prefilled config + README/LICENSE, no source) ---
$stage = "$dist\stage-user"
$mods = "$stage\bin\NativeMods"
$texts = "$mods\FasterKeyboardAndControllerUISwitching"
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item $texts -ItemType Directory -Force | Out-Null
Copy-Item "$dist\FasterKeyboardAndControllerUISwitching.dll" $mods
$defaultConfig = "$PSScriptRoot\FasterKeyboardAndControllerUISwitching.toml"
if (Test-Path $defaultConfig) {
    Copy-Item $defaultConfig $mods
}
Copy-Item "$PSScriptRoot\LICENSE" $texts
Write-CleanReadme "$PSScriptRoot\README.md" "$texts\README.md"
$userZip = "$dist\FasterKeyboardAndControllerUISwitching-$version.zip"
Write-ReproducibleZip -SourceDir $stage -DestinationZip $userZip
Remove-Item $stage -Recurse -Force

# --- 2. Clean core source archive (explicit allowlist only; excludes docs/, prototype/, research/, the game tools and AI notes) ---
$srcRootName = "FasterKeyboardAndControllerUISwitching-$version"
$srcStage = "$dist\stage-src"
if (Test-Path $srcStage) { Remove-Item $srcStage -Recurse -Force }
New-Item "$srcStage\.cargo", "$srcStage\src", "$srcStage\tests", "$srcStage\examples", "$srcStage\core\src", "$srcStage\tools", "$srcStage\verification\loom" -ItemType Directory -Force | Out-Null

$topFiles = @(
    'Cargo.toml',
    'Cargo.lock',
    'clippy.toml',
    'rustfmt.toml',
    'rust-toolchain.toml',
    '.gitignore',
    'build.ps1',
    'release.ps1',
    'reload.ps1',
    'verify.ps1',
    'LICENSE'
)
foreach ($f in $topFiles) {
    $p = Join-Path $PSScriptRoot $f
    if (Test-Path $p) { Copy-Item $p $srcStage }
}
if (Test-Path $defaultConfig) {
    Copy-Item $defaultConfig $srcStage
}
if (Test-Path "$PSScriptRoot\.cargo\config.toml") {
    Copy-Item "$PSScriptRoot\.cargo\config.toml" "$srcStage\.cargo\"
}
Write-CleanReadme "$PSScriptRoot\README.md" "$srcStage\README.md"
Copy-Item "$PSScriptRoot\src\*" "$srcStage\src\" -Recurse
Copy-Item "$PSScriptRoot\tests\*.rs" "$srcStage\tests\"
if (Test-Path "$PSScriptRoot\examples\*.rs") {
    Copy-Item "$PSScriptRoot\examples\*.rs" "$srcStage\examples\"
}
Copy-Item "$PSScriptRoot\core\Cargo.toml" "$srcStage\core\"
Copy-Item "$PSScriptRoot\core\src\*.rs" "$srcStage\core\src\"
Copy-Item "$PSScriptRoot\tools\check_architecture.py", "$PSScriptRoot\tools\check_coverage.py", "$PSScriptRoot\tools\add_core.py" "$srcStage\tools\"
foreach ($f in 'Cargo.toml', 'Cargo.lock', 'checks.rs') {
    Copy-Item "$PSScriptRoot\verification\loom\$f" "$srcStage\verification\loom\"
}

# The package must build on its own. A separate target folder keeps the DLL that was checked.
$previousTarget = $env:CARGO_TARGET_DIR
$env:CARGO_TARGET_DIR = "$dist\stage-target"
Push-Location $srcStage
try {
    python -B tools\check_architecture.py
    if ($LASTEXITCODE -ne 0) { throw 'The source package fails the architecture check' }
    cargo build --release --locked --all-targets
    if ($LASTEXITCODE -ne 0) { throw 'The source package does not build' }
}
finally {
    Pop-Location
    $env:CARGO_TARGET_DIR = $previousTarget
    Remove-Item "$dist\stage-target" -Recurse -Force -ErrorAction Ignore
}

$srcZip = "$dist\FasterKeyboardAndControllerUISwitching-$version-src.zip"
Write-ReproducibleZip -SourceDir $srcStage -DestinationZip $srcZip -RootPrefix $srcRootName
Remove-Item $srcStage -Recurse -Force

Get-Item $userZip, $srcZip | Select-Object Name, Length
