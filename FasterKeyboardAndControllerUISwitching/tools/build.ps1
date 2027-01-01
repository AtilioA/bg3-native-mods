# Checks the mod, then builds the player DLL and the debug DLL (<name>_debug.dll, with reloads) in dist\.
param(
    # Copy the player DLL to the game for Native Mod Loader. Close the game first.
    [switch]$Install,
    [string]$GameBin = 'C:\Program Files (x86)\Steam\steamapps\common\Baldurs Gate 3\bin',
    # Fail instead of warn when the executables for the offline tests are missing.
    [switch]$RequireExe
)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$name = 'FasterKeyboardAndControllerUISwitching'

function Invoke-Cargo {
    cargo @args
    if ($LASTEXITCODE -ne 0) { throw "cargo $args failed ($LASTEXITCODE)" }
}

# Only the debug DLL may contain the reload code of src\hot.rs.
function Assert-Markers([string]$Dll, [bool]$Expected) {
    $text = [System.Text.Encoding]::Latin1.GetString([System.IO.File]::ReadAllBytes($Dll))
    foreach ($marker in 'hot_start', 'debug-tools enabled') {
        if ($text.Contains($marker) -ne $Expected) { throw "$Dll`: '$marker' present: $(-not $Expected)" }
    }
}

$previousBin, $previousExe = $env:BG3_BIN, $env:GAME_EXE
Push-Location $root
try {
    python -B tools\check_architecture.py
    if ($LASTEXITCODE -ne 0) { throw 'Architecture check failed' }
    Invoke-Cargo fmt --all --check
    $features = @(), @('--features', 'debug-tools')
    foreach ($feature in $features) {
        Invoke-Cargo clippy --workspace --all-targets --locked @feature
        Invoke-Cargo test --workspace --locked @feature
    }
    python -B tools\check_coverage.py
    if ($LASTEXITCODE -ne 0) { throw 'A hook has neither a test nor a reason' }
    if ((Test-Path "$GameBin\bg3_dx11.exe") -and (Test-Path "$GameBin\bg3.exe")) {
        $env:BG3_BIN = $GameBin
        # One process for each executable, because both map to the same kind of private image.
        foreach ($exe in 'bg3_dx11.exe', 'bg3.exe') {
            $env:GAME_EXE = "$GameBin\$exe"
            foreach ($feature in $features) {
                Invoke-Cargo test --locked @feature '--' --ignored | Tee-Object -Variable report
                if (-not ($report -match 'installs_into_the_real_executable \.\.\. ok')) { throw "$exe was not tested" }
            }
        }
    }
    elseif ($RequireExe) { throw "No bg3_dx11.exe and bg3.exe in $GameBin" }
    else { Write-Warning "Tests with the real executables skipped: none in $GameBin" }

    # Keep local folder names and build timestamps out of the published DLL so builds are reproducible.
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$HOME\.cargo" }
    $flags = @(
        "--remap-path-prefix=$cargoHome=cargo",
        "--remap-path-prefix=$root=src",
        "-C",
        "link-arg=/Brepro"
    )
    $quotedFlags = ($flags | ForEach-Object { "'$_'" }) -join ', '
    $config = "target.x86_64-pc-windows-msvc.rustflags=[$quotedFlags]"
    $metadata = Invoke-Cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json
    $output = "$($metadata.target_directory)\x86_64-pc-windows-msvc"
    Invoke-Cargo build --locked --config $config --profile diagnostic --features debug-tools
    Invoke-Cargo build --locked --config $config --release
    Assert-Markers "$output\diagnostic\$name.dll" $true
    Assert-Markers "$output\release\$name.dll" $false
    New-Item dist -ItemType Directory -Force | Out-Null
    Copy-Item "$output\diagnostic\$name.dll" "dist\${name}_debug.dll"
    Copy-Item "$output\release\$name.dll" dist\
    Write-Output "Built $root\dist\$name.dll and ${name}_debug.dll"
    if ($Install) {
        if (Test-Path "$GameBin\NativeMods\UISwitchCache.dll") {
            throw "Remove $GameBin\NativeMods\UISwitchCache.dll first, or the mod can load twice"
        }
        if (Test-Path "$GameBin\UISwitchCache.asi") {
            throw "Remove $GameBin\UISwitchCache.asi first, or the mod can load twice"
        }
        New-Item "$GameBin\NativeMods" -ItemType Directory -Force | Out-Null
        Copy-Item "dist\$name.dll" "$GameBin\NativeMods\"
        Write-Output "Installed as $GameBin\NativeMods\$name.dll"
    }
}
finally {
    $env:BG3_BIN, $env:GAME_EXE = $previousBin, $previousExe
    Pop-Location
}
