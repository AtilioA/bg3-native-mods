# Checks and builds the release DLL.
param(
    # Copy the DLL to the game for Native Mod Loader. Close the game first.
    [switch]$Install,
    [string]$GameBin = 'C:\Program Files (x86)\Steam\steamapps\common\Baldurs Gate 3\bin'
)

$ErrorActionPreference = 'Stop'

function Invoke-Cargo {
    cargo @args
    if ($LASTEXITCODE -ne 0) { throw "cargo $args failed ($LASTEXITCODE)" }
}

Push-Location $PSScriptRoot
try {
    Invoke-Cargo fmt --check
    Invoke-Cargo clippy --all-targets --locked
    Invoke-Cargo test --locked
    if (Test-Path "$GameBin\bg3_dx11.exe") {
        $env:BG3_BIN = $GameBin
        foreach ($exe in 'bg3_dx11.exe', 'bg3.exe') {
            $env:BG3_EXE = $exe
            Invoke-Cargo test --locked '--' --ignored
        }
    }
    # Keep local folder names and build timestamps out of the published DLL so builds are reproducible.
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$HOME\.cargo" }
    $flags = @(
        "--remap-path-prefix=$cargoHome=cargo",
        "--remap-path-prefix=$PSScriptRoot=src",
        "-C",
        "link-arg=/Brepro"
    )
    $quotedFlags = ($flags | ForEach-Object { "'$_'" }) -join ', '
    Invoke-Cargo build --release --locked --config "target.x86_64-pc-windows-msvc.rustflags=[$quotedFlags]"
    $target = (cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json).target_directory
    New-Item dist -ItemType Directory -Force | Out-Null
    Copy-Item "$target\x86_64-pc-windows-msvc\release\FasterKeyboardAndControllerUISwitching.dll" dist\
    Write-Output "Built $PSScriptRoot\dist\FasterKeyboardAndControllerUISwitching.dll"
    if ($Install) {
        if (Test-Path "$GameBin\NativeMods\UISwitchCache.dll") {
            throw "Remove $GameBin\NativeMods\UISwitchCache.dll first, or the mod can load twice"
        }
        if (Test-Path "$GameBin\UISwitchCache.asi") {
            throw "Remove $GameBin\UISwitchCache.asi first, or the mod can load twice"
        }
        New-Item "$GameBin\NativeMods" -ItemType Directory -Force | Out-Null
        Copy-Item dist\FasterKeyboardAndControllerUISwitching.dll "$GameBin\NativeMods\"
        Write-Output "Installed as $GameBin\NativeMods\FasterKeyboardAndControllerUISwitching.dll"
    }
}
finally {
    Remove-Item Env:BG3_BIN, Env:BG3_EXE -ErrorAction SilentlyContinue
    Pop-Location
}
