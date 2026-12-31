# Builds and packages reproducible zips in dist\:
#   1. FasterStartupAndLoading-<version>.zip      (user release for Native Mod Loader, no source code)
#   2. FasterStartupAndLoading-<version>-src.zip  (source and all that build.ps1 and verify.ps1 need, no internal docs/tools)
$ErrorActionPreference = 'Stop'
& "$PSScriptRoot\build.ps1"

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

function Write-ThirdPartyLicenses {
    param([string]$To)
    Push-Location $PSScriptRoot
    try {
        $meta = cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json
        if ($LASTEXITCODE -ne 0) { throw "cargo metadata failed ($LASTEXITCODE)" }
    }
    finally { Pop-Location }

    $out = [System.Collections.Generic.List[string]]::new()
    $packages = $meta.packages | Where-Object { $_.source } | Sort-Object name, version
    foreach ($pkg in $packages) {
        $folder = Split-Path $pkg.manifest_path
        $licenseFiles = Get-ChildItem $folder -File |
            Where-Object { $_.Name -match '^(LICENSE|COPYING|NOTICE)([-_.].*)?$' } |
            Sort-Object Name
        $out.Add("===== $($pkg.name) $($pkg.version) ($($pkg.license)) =====")
        foreach ($lf in $licenseFiles) {
            if ($licenseFiles.Count -gt 1) {
                $out.Add("--- $($lf.Name) ---")
            }
            $text = [System.IO.File]::ReadAllText($lf.FullName).Replace("`r`n", "`n").TrimEnd()
            $out.Add($text)
        }
        $out.Add('')
    }
    [System.IO.File]::WriteAllText($To, ($out -join "`n") + "`n", [System.Text.UTF8Encoding]::new($false))
}

$version = (Select-String "$PSScriptRoot\Cargo.toml" -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$dist = "$PSScriptRoot\dist"

# --- 1. User release archive (DLL + config + README/LICENSE/THIRD-PARTY-LICENSES, no source) ---
$stage = "$dist\stage-user"
$mods = "$stage\bin\NativeMods"
$texts = "$mods\FasterStartupAndLoading"
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item $texts -ItemType Directory -Force | Out-Null
Copy-Item "$dist\FasterStartupAndLoading.dll" $mods
$defaultConfig = "$PSScriptRoot\FasterStartupAndLoading.toml"
if (Test-Path $defaultConfig) {
    Copy-Item $defaultConfig $mods
}
Copy-Item "$PSScriptRoot\LICENSE" $texts
Write-CleanReadme "$PSScriptRoot\README.md" "$texts\README.md"
Write-ThirdPartyLicenses "$texts\THIRD-PARTY-LICENSES.txt"
$userZip = "$dist\FasterStartupAndLoading-$version.zip"
Write-ReproducibleZip -SourceDir $stage -DestinationZip $userZip
Remove-Item $stage -Recurse -Force

# --- 2. Clean core source archive (explicit allowlist only; excludes docs/, internal tools and notes) ---
$srcRootName = "FasterStartupAndLoading-$version"
$srcStage = "$dist\stage-src"
if (Test-Path $srcStage) { Remove-Item $srcStage -Recurse -Force }
New-Item "$srcStage\.cargo", "$srcStage\src" -ItemType Directory -Force | Out-Null

$topFiles = @(
    'Cargo.toml',
    'Cargo.lock',
    'clippy.toml',
    'rustfmt.toml',
    '.gitignore',
    'rust-toolchain.toml',
    'build.ps1',
    'reload.ps1',
    'release.ps1',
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
Copy-Item "$PSScriptRoot\src\*.rs" "$srcStage\src\"
if (Test-Path "$PSScriptRoot\tests\*.rs") {
    New-Item "$srcStage\tests" -ItemType Directory -Force | Out-Null
    Copy-Item "$PSScriptRoot\tests\*.rs" "$srcStage\tests\"
}

foreach ($folder in 'core\src', 'core\tests', 'tools', 'verification\loom') {
    New-Item "$srcStage\$folder" -ItemType Directory -Force | Out-Null
}
Copy-Item "$PSScriptRoot\core\Cargo.toml" "$srcStage\core\"
Copy-Item "$PSScriptRoot\core\src\*.rs" "$srcStage\core\src\"
Copy-Item "$PSScriptRoot\core\tests\*.rs" "$srcStage\core\tests\"
Copy-Item "$PSScriptRoot\tools\check_architecture.py", "$PSScriptRoot\tools\check_coverage.py", "$PSScriptRoot\tools\add_core.py" "$srcStage\tools\"
Copy-Item "$PSScriptRoot\verification\loom\*" "$srcStage\verification\loom\" -Include '*.rs', '*.toml', '*.lock'
Copy-Item "$PSScriptRoot\verification\*" "$srcStage\verification\" -Include '*.tla', '*.cfg', '*.py', '*.md'

$srcZip = "$dist\FasterStartupAndLoading-$version-src.zip"
Write-ReproducibleZip -SourceDir $srcStage -DestinationZip $srcZip -RootPrefix $srcRootName
Remove-Item $srcStage -Recurse -Force

Get-FileHash "$dist\FasterStartupAndLoading.dll" | Select-Object Algorithm, Hash
Get-Item $userZip, $srcZip | Select-Object Name, Length
