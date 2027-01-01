# Optional development checks. None of these tools is needed to load the DLL.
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
    # Only for mods with state that threads share, see the template's README.
    if ($Tool -eq 'Loom' -or ($Tool -eq 'All' -and (Test-Path verification/loom))) {
        cargo test --release --manifest-path verification/loom/Cargo.toml --target-dir target/loom | Tee-Object -Variable report
        Assert-Ran 'Loom' $report '^test result: ok\. [1-9]\d* passed; 0 failed;'
    }
    if ($Tool -in 'All', 'Miri') {
        $env:TEMP = $env:TMP = (New-Item -ItemType Directory -Force target/miri-temp).FullName
        $env:MIRIFLAGS = '-Zmiri-strict-provenance'
        cargo +nightly miri test --locked --lib '--' locate::tests:: patch::tests::call_encoding | Tee-Object -Variable report
        Assert-Ran 'Miri' $report '^test result: ok\. [1-9]\d* passed; 0 failed;'
        # The game's strings and file handles are plain addresses, which strict provenance rejects.
        $env:MIRIFLAGS = '-Zmiri-permissive-provenance -Zmiri-disable-isolation'
        cargo +nightly miri test --locked --lib '--' slots::tests:: | Tee-Object -Variable report
        Assert-Ran 'Miri' $report '^test result: ok\. [1-9]\d* passed; 0 failed;'
    }
    if ($Tool -in 'All', 'Kani') {
        # Override the Windows target and the pinned release compiler for this Linux process only.
        $distro = if ($WslDistro) { @('-d', $WslDistro) } else { @() }
        wsl.exe @distro --exec bash -lc 'RUSTUP_TOOLCHAIN=stable CARGO_BUILD_TARGET=x86_64-unknown-linux-gnu cargo kani --workspace --target-dir ~/.cache/native-mod-kani --output-format terse' |
            Tee-Object -Variable report
        Assert-Ran 'Kani' $report 'Complete - [1-9]\d* successfully verified harness'
    }
} finally {
    $env:TEMP, $env:TMP, $env:MIRIFLAGS = $oldTemp, $oldTmp, $oldFlags
    Pop-Location
}
