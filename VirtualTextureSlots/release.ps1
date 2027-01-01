# Build both DLLs. Publish the ZIPs only after the extracted source builds.
param(
    [string]$GameExe = $env:GAME_EXE
)

$ErrorActionPreference = 'Stop'

& "$PSScriptRoot\build.ps1" -GameExe $GameExe -RequireExe

python -B "$PSScriptRoot\tools\verify_release.py" --package
if ($LASTEXITCODE -ne 0) { throw "verify_release.py failed ($LASTEXITCODE)" }
