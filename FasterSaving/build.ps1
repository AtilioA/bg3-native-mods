# Checks the mod, then builds dist\<name>.dll for players and dist\<name>_debug.dll with debug-tools.
param(
    # bg3_dx11.exe or bg3.exe; both are tested
    [string]$GameExe = $env:GAME_EXE,
    [switch]$RequireExe
)

$ErrorActionPreference = 'Stop'

function Invoke-Cargo {
    cargo @args
    if ($LASTEXITCODE -ne 0) { throw "cargo $args failed ($LASTEXITCODE)" }
}

if ($GameExe) {
    $GameExe = (Resolve-Path -LiteralPath $GameExe).Path
    if (-not (Test-Path -LiteralPath $GameExe -PathType Leaf)) { throw "Expected an executable file: $GameExe" }
}
elseif ($RequireExe) {
    throw 'Offline executable check: FAILED (set -GameExe or $env:GAME_EXE for release builds)'
}

$previousExe = $env:GAME_EXE
Push-Location $PSScriptRoot
try {
    $metadata = Invoke-Cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json
    $package = @($metadata.packages | Where-Object { $_.targets.kind -contains 'cdylib' })
    if ($package.Count -ne 1) { throw "Expected one DLL package, found $($package.Count)" }
    $pkg = $package[0].name
    $lib = ($package[0].targets | Where-Object { $_.kind -contains 'cdylib' }).name
    $targetTriple = 'x86_64-pc-windows-msvc'

    python -B tools\check_architecture.py
    if ($LASTEXITCODE -ne 0) { throw 'Architecture check failed' }
    Invoke-Cargo fmt --all --check
    Invoke-Cargo clippy --workspace --all-targets --locked
    Invoke-Cargo clippy --workspace --all-targets --locked --features debug-tools
    Invoke-Cargo test --workspace --locked
    Invoke-Cargo test --workspace --locked --features debug-tools
    python -B tools\check_coverage.py
    if ($LASTEXITCODE -ne 0) { throw 'A hook has neither a test nor a reason' }

    if ($GameExe) {
        if (Test-Path tools\compare_executables.py) {
            python -B tools\compare_executables.py (Split-Path $GameExe)
            if ($LASTEXITCODE -ne 0) { throw 'The two executables do not match the addresses in src' }
        }
        foreach ($exe in 'bg3_dx11.exe', 'bg3.exe') {
            $env:GAME_EXE = (Resolve-Path -LiteralPath (Join-Path (Split-Path $GameExe) $exe)).Path
            # With debug-tools, the test also undoes every edit, as a reload does.
            foreach ($features in @(), @('--features', 'debug-tools')) {
                Invoke-Cargo test --package $pkg --locked --lib @features '--' --ignored --exact tests::verifies_real_executable --color never |
                    Tee-Object -Variable report
                if (-not ($report -match '^test result: ok\. 1 passed; 0 failed;')) {
                    throw "Offline executable check: tests::verifies_real_executable did not run for $exe"
                }
            }
        }
        Write-Output 'Offline executable check: PASSED (bg3_dx11.exe and bg3.exe)'
    }
    else {
        Write-Warning "Offline executable check: SKIPPED (set -GameExe or `$env:GAME_EXE to verify against the game binary)"
    }

    # Preserve static CRT from .cargo/config.toml while stripping local paths and timestamps.
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$HOME\.cargo" }
    $flags = @(
        "-Ctarget-feature=+crt-static",
        "--remap-path-prefix=$cargoHome=cargo",
        "--remap-path-prefix=$PSScriptRoot=src",
        "-C",
        "link-arg=/Brepro"
    )
    $quotedFlags = ($flags | ForEach-Object { "'$_'" }) -join ', '
    $config = "target.$targetTriple.rustflags=[$quotedFlags]"

    New-Item dist -ItemType Directory -Force | Out-Null
    $output = "$($metadata.target_directory)\$targetTriple"
    Invoke-Cargo build --locked --target $targetTriple --config $config --profile diagnostic --features debug-tools
    Copy-Item "$output\diagnostic\$lib.dll" "dist\${pkg}_debug.dll"
    Invoke-Cargo build --locked --target $targetTriple --config $config --release
    Copy-Item "$output\release\$lib.dll" "dist\$pkg.dll"
    Write-Output "Built dist\$pkg.dll and dist\${pkg}_debug.dll"
}
finally {
    $env:GAME_EXE = $previousExe
    Pop-Location
}
