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
    foreach ($exe in 'bg3_dx11.exe', 'bg3.exe') {
        if (Test-Path "$GameBin\$exe") {
            $env:BG3_COPY = "$GameBin\$exe"
            Invoke-Cargo test --locked patches_the_real_executable '--' --ignored
            Invoke-Cargo test --locked finds_text_like_the_game '--' --ignored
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
    $built = "$target\x86_64-pc-windows-msvc\release\FasterStartupAndLoading.dll"
    if ([Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($built)).Contains("\$env:USERNAME\")) {
        throw 'The DLL contains a local path'
    }
    New-Item dist -ItemType Directory -Force | Out-Null
    Copy-Item $built dist\
    Write-Output "Built $PSScriptRoot\dist\FasterStartupAndLoading.dll"
    if ($Install) {
        foreach ($old in @(
            "$GameBin\NativeMods\LoadSpeedup.dll",
            "$GameBin\LoadSpeedup.asi",
            "$GameBin\FasterStartupAndLoading.asi"
        )) {
            if (Test-Path $old) {
                throw "Remove $old first, or the mod can load twice"
            }
        }
        New-Item "$GameBin\NativeMods" -ItemType Directory -Force | Out-Null
        Copy-Item dist\FasterStartupAndLoading.dll "$GameBin\NativeMods\"
        Write-Output "Installed as $GameBin\NativeMods\FasterStartupAndLoading.dll"
    }
}
finally {
    Remove-Item Env:BG3_COPY -ErrorAction SilentlyContinue
    Pop-Location
}
