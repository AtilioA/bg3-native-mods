# Replaces the hooks of a debug build in the running game: builds the debug DLL, hands it over and prints the result.
param(
    # Folder that holds the debug DLL which the game loaded
    [string]$ModFolder = 'C:\Program Files (x86)\Steam\steamapps\common\Baldurs Gate 3\bin\NativeMods',
    # Folder of the workspace's Cargo.toml
    [string]$Crate = (Split-Path $PSScriptRoot)
)

$ErrorActionPreference = 'Stop'
Push-Location $Crate
try {
    $metadata = cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
    $lib = ($metadata.packages.targets | Where-Object { $_.kind -contains 'cdylib' }).name
    $hot = "$ModFolder\$lib-hot"
    if (-not (Test-Path -LiteralPath $hot)) { throw "No $hot. Start the game once with the debug DLL in $ModFolder." }

    cargo build --locked --profile diagnostic --features debug-tools
    if ($LASTEXITCODE -ne 0) { throw 'The build failed. The game keeps the old hooks.' }

    Remove-Item -LiteralPath "$hot\status.txt" -ErrorAction Ignore
    Copy-Item "$($metadata.target_directory)\x86_64-pc-windows-msvc\diagnostic\$lib.dll" "$hot\next.tmp"
    # A copy keeps the old write time, which the running mod compares.
    (Get-Item -LiteralPath "$hot\next.tmp").LastWriteTimeUtc = [DateTime]::UtcNow
    Move-Item -LiteralPath "$hot\next.tmp" "$hot\next.dll" -Force

    $deadline = [DateTime]::UtcNow.AddSeconds(15)
    while (-not (Test-Path -LiteralPath "$hot\status.txt")) {
        if ([DateTime]::UtcNow -gt $deadline) { throw 'No answer. Is the game running with the debug DLL?' }
        Start-Sleep -Milliseconds 100
    }
    Start-Sleep -Milliseconds 50
    $status = Get-Content -LiteralPath "$hot\status.txt" -Raw
    Write-Output "Reload $status"
    if ($status -notmatch '^\d+ ok:') { exit 1 }
}
finally { Pop-Location }
