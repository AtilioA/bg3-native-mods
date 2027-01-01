# Builds and packages a reproducible zip in dist\:
#   FasterKeyboardAndControllerUISwitching-<version>.zip  (user release for Native Mod Loader, no source code)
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

Get-Item $userZip | Select-Object Name, Length
