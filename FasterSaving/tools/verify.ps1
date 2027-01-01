# Optional development checks. None of the tools is needed to load the DLL.
param(
    [ValidateSet('All', 'Miri', 'Kani', 'Loom')]
    [string]$Tool = 'All',
    [string]$WslDistro
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot

# Fails when a filter matches nothing. The tools themselves report that as a success.
function Assert-Ran([string]$Name, [string[]]$Report, [string]$Pattern) {
    if ($LASTEXITCODE -ne 0) { throw "$Name failed ($LASTEXITCODE)" }
    if (-not ($Report -match $Pattern)) { throw "$Name ran no checks" }
}

$oldTemp, $oldTmp, $oldFlags = $env:TEMP, $env:TMP, $env:MIRIFLAGS
Push-Location $root
try {
    if ($Tool -in 'All', 'Loom') {
        # The queues that the save threads share, compiled from core/src with instrumented locks.
        cargo test --locked --release --manifest-path verification/loom/Cargo.toml | Tee-Object -Variable report
        Assert-Ran 'Loom' $report '^test result: ok\. [1-9]\d* passed; 0 failed;'
    }
    if ($Tool -in 'All', 'Miri') {
        $env:TEMP = $env:TMP = (New-Item -ItemType Directory -Force target/miri-temp).FullName
        # Game structures hold addresses as integers. The digest thread outlives its test, as in the game.
        $env:MIRIFLAGS = '-Zmiri-permissive-provenance -Zmiri-ignore-leaks'
        # Only code that reads or writes raw memory, without zstd and calls into the game.
        cargo +nightly miri test --locked --lib '--' membership::tests:: strided::tests:: osiris::tests:: freeze::tests::story_writer save::tests::stale_name save::tests::aborted_pipeline |
            Tee-Object -Variable report
        Assert-Ran 'Miri' $report '^test result: ok\. [1-9]\d* passed; 0 failed;'
    }
    if ($Tool -in 'All', 'Kani') {
        # Override the Windows target and the pinned release compiler for this Linux process only.
        $distro = if ($WslDistro) { @('-d', $WslDistro) } else { @() }
        wsl.exe @distro --exec bash -lc 'RUSTUP_TOOLCHAIN=stable CARGO_BUILD_TARGET=x86_64-unknown-linux-gnu cargo kani --package mod_core --target-dir ~/.cache/faster-saving-kani --output-format terse' |
            Tee-Object -Variable report
        Assert-Ran 'Kani' $report 'Complete - [1-9]\d* successfully verified harness'
    }
} finally {
    $env:TEMP, $env:TMP, $env:MIRIFLAGS = $oldTemp, $oldTmp, $oldFlags
    Pop-Location
}
