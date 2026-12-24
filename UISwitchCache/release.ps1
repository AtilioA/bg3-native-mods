# Builds and packages dist\UISwitchCache-<version>.zip, laid out like the game folder for Native Mod Loader.
$ErrorActionPreference = 'Stop'
& "$PSScriptRoot\build.ps1"

$version = (Select-String "$PSScriptRoot\Cargo.toml" -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$dist = "$PSScriptRoot\dist"
$stage = "$dist\bin"
$mods = "$stage\NativeMods"
$texts = "$mods\UISwitchCache"
New-Item $texts -ItemType Directory -Force | Out-Null
Copy-Item "$dist\UISwitchCache.dll" $mods
Copy-Item "$PSScriptRoot\README.md", "$PSScriptRoot\LICENSE" $texts
# The picture is on the mod page; the text file does not need it.
(Get-Content "$texts\README.md") -notmatch '^!\[' | Set-Content "$texts\README.md"
Compress-Archive $stage "$dist\UISwitchCache-$version.zip" -Force
Remove-Item $stage -Recurse
Get-Item "$dist\UISwitchCache-$version.zip" | Select-Object Name, Length
