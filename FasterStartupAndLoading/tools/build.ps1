# Checks the mod, then builds dist\FasterStartupAndLoading.dll for players and dist\FasterStartupAndLoading_debug.dll
# with debug-tools.
param(
    # Copy the DLL to the game for Native Mod Loader. Close the game first.
    [switch]$Install,
    [string]$GameBin = 'C:\Program Files (x86)\Steam\steamapps\common\Baldurs Gate 3\bin'
)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot

function Invoke-Cargo {
    cargo @args
    if ($LASTEXITCODE -ne 0) { throw "cargo $args failed ($LASTEXITCODE)" }
}

Push-Location $root
try {
    python -B tools\check_architecture.py
    if ($LASTEXITCODE -ne 0) { throw 'Architecture check failed' }
    Invoke-Cargo fmt --all --check
    foreach ($features in @(), @('--features', 'debug-tools')) {
        Invoke-Cargo clippy --workspace --all-targets --locked @features
        Invoke-Cargo test --workspace --locked @features
        foreach ($exe in 'bg3_dx11.exe', 'bg3.exe') {
            if (-not (Test-Path "$GameBin\$exe")) {
                Write-Warning "Not tested: $GameBin\$exe does not exist"
                continue
            }
            $env:GAME_EXE = "$GameBin\$exe"
            # One process per test: installed functions keep the addresses of the executable they were installed in.
            # With debug-tools, the first one also undoes every change, as a reload does.
            foreach ($test in 'tests::patches_the_real_executable', 'stats::tests::finds_text_like_the_game') {
                Invoke-Cargo test --locked --lib @features '--' --ignored --exact $test --color never |
                    Tee-Object -Variable report
                if (-not ($report -match '^test result: ok\. 1 passed; 0 failed;')) { throw "$test did not run" }
            }
        }
    }
    python -B tools\check_coverage.py
    if ($LASTEXITCODE -ne 0) { throw 'A hook has neither a test nor a reason' }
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
    $target = (cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json).target_directory
    $built = "$target\x86_64-pc-windows-msvc"
    New-Item dist -ItemType Directory -Force | Out-Null
    Invoke-Cargo build --locked --config $config --profile diagnostic --features debug-tools
    Copy-Item "$built\diagnostic\FasterStartupAndLoading.dll" dist\FasterStartupAndLoading_debug.dll
    Invoke-Cargo build --locked --config $config --release
    $player = "$built\release\FasterStartupAndLoading.dll"
    $bytes = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($player))
    if ($bytes.Contains("\$env:USERNAME\")) { throw 'The DLL contains a local path' }
    foreach ($text in 'hot_start', 'debug-tools enabled', 'UNCAP_PERIODS') {
        if ($bytes.Contains($text)) { throw "The player DLL contains debug-tools: $text" }
    }
    Copy-Item $player dist\
    Write-Output "Built $root\dist\FasterStartupAndLoading.dll and FasterStartupAndLoading_debug.dll"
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
    Remove-Item Env:GAME_EXE -ErrorAction SilentlyContinue
    Pop-Location
}
