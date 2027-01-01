$root = Split-Path $PSScriptRoot
Remove-Item "$root/build" -Recurse -Force -ErrorAction SilentlyContinue
cmake -B "$root/build" -S $root -G "Visual Studio 17 2022" -A x64
cmake --build "$root/build" --config Release
