# Builds the DLL without local folder names and packs dist\LoadSpeedup-<version>.zip for Native Mod Loader.
$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$HOME\.cargo" }
    $flags = "'--remap-path-prefix=$cargoHome=cargo', '--remap-path-prefix=$PSScriptRoot=src', '-C', 'link-arg=/Brepro'"
    cargo build --release --locked --config "target.x86_64-pc-windows-msvc.rustflags=[$flags]"
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
    $about = cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json
    $dll = "$($about.target_directory)\x86_64-pc-windows-msvc\release\LoadSpeedup.dll"
    if ([Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($dll)).Contains("\$env:USERNAME\")) { throw 'The DLL contains a local path' }

    $version = ($about.packages | Where-Object name -EQ 'load-speedup').version
    $stage = "$PSScriptRoot\dist\stage"
    $mods = "$stage\bin\NativeMods"
    $texts = "$mods\LoadSpeedup"
    if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
    New-Item $texts -ItemType Directory -Force | Out-Null
    Copy-Item $dll, LoadSpeedup.ini $mods
    Copy-Item LICENSE $texts
    Copy-Item docs\RELEASE.md "$texts\README.md"
    # Licenses of the libraries inside the DLL.
    $about.packages | Where-Object { $_.source -and $_.name -notlike 'windows*' } | ForEach-Object {
        $folder = Split-Path $_.manifest_path
        $license = Get-ChildItem $folder -File | Where-Object Name -Match '^LICENSE[-_.]?(MIT|A2)?(\.md|\.txt)?$' | Select-Object -First 1
        "===== $($_.name) $($_.version) ($($_.license)) ====="
        if ($license) { Get-Content $license.FullName }
        ''
    } | Set-Content "$texts\THIRD-PARTY-LICENSES.txt"
    $zip = "$PSScriptRoot\dist\LoadSpeedup-$version.zip"
    Compress-Archive "$stage\*" $zip -Force
    Remove-Item $stage -Recurse -Force
    Get-FileHash $dll | Select-Object -ExpandProperty Hash
    Get-Item $zip | Select-Object FullName, Length
}
finally { Pop-Location }
