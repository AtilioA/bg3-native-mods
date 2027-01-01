# Optional development checks. None is needed to build or load the DLL.
param(
    [ValidateSet('All', 'Miri', 'Kani', 'Loom')]
    [string]$Tool = 'All',
    [string]$WslDistro = 'ER-Kani'
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot

# Fails when a filter matches nothing. The tools themselves report that as a success.
function Assert-Ran([string]$Name, [string[]]$Report, [string]$Pattern) {
    if ($LASTEXITCODE -ne 0) { throw "$Name failed ($LASTEXITCODE)" }
    if (-not ($Report -match $Pattern)) { throw "$Name ran no checks" }
}

function Invoke-RustTest {
    cargo @args | Tee-Object -Variable report
    Assert-Ran "cargo $args" $report '^test result: ok\. [1-9]\d* passed; 0 failed;'
}

$oldTemp, $oldTmp, $oldFlags = $env:TEMP, $env:TMP, $env:MIRIFLAGS
Push-Location $root
try {
    if ($Tool -in 'All', 'Loom') {
        Invoke-RustTest test --locked --release --manifest-path verification/loom/Cargo.toml
    }
    if ($Tool -in 'All', 'Miri') {
        # Cargo looks for manifests in the parent folders of its temporary folder.
        $env:TEMP = $env:TMP = (New-Item -ItemType Directory -Force target/miri-temp).FullName
        $env:MIRIFLAGS = '-Zmiri-strict-provenance'
        Invoke-RustTest +nightly miri test --locked --package mod_core
        Invoke-RustTest +nightly miri test --locked --lib '--' xaml::tests:: scan::tests:: preparse::tests:: hooks::tests::finds_lost hooks::tests::stand_in
    }
    if ($Tool -in 'All', 'Kani') {
        # Override the Windows target and the pinned compiler for this Linux process only.
        wsl.exe -d $WslDistro --exec bash -lc 'RUSTUP_TOOLCHAIN=stable CARGO_BUILD_TARGET=x86_64-unknown-linux-gnu cargo kani --package mod_core --target-dir ~/.cache/faster-ui-switching-kani --output-format terse' |
            Tee-Object -Variable report
        Assert-Ran 'Kani' $report 'Complete - [1-9]\d* successfully verified harness'
    }
}
finally {
    $env:TEMP, $env:TMP, $env:MIRIFLAGS = $oldTemp, $oldTmp, $oldFlags
    Pop-Location
}
