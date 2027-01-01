# Optional development checks. None of these tools is needed to build or load the DLL.
param(
    [ValidateSet('All', 'Miri', 'Kani', 'Loom', 'Tla')]
    [string]$Tool = 'All',
    # The WSL distribution with Kani
    [string]$WslDistro
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot

# Fails when a filter matches nothing. The tools themselves report that as a success.
function Assert-Ran([string]$Name, [string[]]$Report, [string]$Pattern) {
    if ($LASTEXITCODE -ne 0) { throw "$Name failed ($LASTEXITCODE)" }
    if (-not ($Report -match $Pattern)) { throw "$Name ran no checks" }
}

$passed = '^test result: ok\. [1-9]\d* passed; 0 failed;'
$oldTemp, $oldTmp, $oldFlags = $env:TEMP, $env:TMP, $env:MIRIFLAGS
Push-Location $root
try {
    if ($Tool -in 'All', 'Loom') {
        cargo test --release --locked --manifest-path verification\loom\Cargo.toml --target-dir target\loom |
            Tee-Object -Variable report
        Assert-Ran 'Loom' $report $passed
    }
    if ($Tool -in 'All', 'Tla') {
        python -B verification\check.py
        if ($LASTEXITCODE -ne 0) { throw "TLA+ failed ($LASTEXITCODE)" }
    }
    if ($Tool -in 'All', 'Miri') {
        $env:TEMP = $env:TMP = (New-Item -ItemType Directory -Force target/miri-temp).FullName
        # Addresses of functions and of game data are numbers here, so strict provenance is not possible.
        # Tests leak data on purpose, as the game never frees its own.
        $env:MIRIFLAGS = '-Zmiri-permissive-provenance -Zmiri-disable-isolation -Zmiri-ignore-leaks'
        # The modules that read memory of the game. `strings` is left out: its table of a million entries takes too long.
        cargo +nightly miri test --locked --lib '--' folders:: lookup:: index:: streaming:: threads:: scripts:: `
            honour::tests::finds_ids removal::tests::finds_all removal::tests::reads_the_list `
            story::tests::reads_game_strings | Tee-Object -Variable report
        Assert-Ran 'Miri' $report $passed
    }
    if ($Tool -in 'All', 'Kani') {
        # Override the Windows target and the pinned release compiler for this Linux process only.
        $distro = if ($WslDistro) { @('-d', $WslDistro) } else { @() }
        wsl.exe @distro --exec bash -lc 'RUSTUP_TOOLCHAIN=stable CARGO_BUILD_TARGET=x86_64-unknown-linux-gnu cargo kani -p mod_core --target-dir ~/.cache/faster-startup-and-loading-kani --output-format terse' |
            Tee-Object -Variable report
        Assert-Ran 'Kani' $report 'Complete - [1-9]\d* successfully verified harness'
    }
} finally {
    $env:TEMP, $env:TMP, $env:MIRIFLAGS = $oldTemp, $oldTmp, $oldFlags
    Pop-Location
}
