# Builds and packages dist\UISwitchCache-<version>.zip: DLL, README and LICENSE.
$ErrorActionPreference = 'Stop'
& "$PSScriptRoot\build.ps1"

$version = (Select-String "$PSScriptRoot\Cargo.toml" -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$dist = "$PSScriptRoot\dist"
$stage = "$dist\UISwitchCache"
New-Item $stage -ItemType Directory -Force | Out-Null
Copy-Item "$dist\UISwitchCache.dll", "$PSScriptRoot\README.md", "$PSScriptRoot\LICENSE" $stage
# The picture is on the mod page; the text file does not need it.
(Get-Content "$stage\README.md") -notmatch '^!\[' | Set-Content "$stage\README.md"
Compress-Archive $stage "$dist\UISwitchCache-$version.zip" -Force
Remove-Item $stage -Recurse
Get-Item "$dist\UISwitchCache-$version.zip" | Select-Object Name, Length
