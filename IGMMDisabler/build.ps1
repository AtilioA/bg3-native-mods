Remove-Item "$PSScriptRoot/build" -Recurse -Force -ErrorAction SilentlyContinue
cmake -B "$PSScriptRoot/build" -S "$PSScriptRoot" -G "Visual Studio 17 2022" -A x64
cmake --build "$PSScriptRoot/build" --config Release
Write-Output "Installed to NativeMods and bin/"