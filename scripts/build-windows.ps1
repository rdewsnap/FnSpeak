# Build FnSpeak for Windows into build\FnSpeak\: FnSpeak.exe, the speech
# engine's DLLs, fnspeak-mcp.exe and the word packs.
#
#   scripts\build-windows.ps1                 # release build with Parakeet
#   scripts\build-windows.ps1 -Whisper        # also Whisper (needs CMake)
#   scripts\build-windows.ps1 -NoSpeech       # no speech engine: fast, what CI's quick job builds
#   $env:LLAMA_SERVER = "C:\path\llama-server.exe"; scripts\build-windows.ps1
#                                             # also copy llama-server for local cleanup
#
# Needs Rust (rustup) with the MSVC toolchain, the Visual Studio C++ build
# tools, and LLVM (libclang, for the speech library's bindings).
param(
    [switch]$Whisper,
    [switch]$NoSpeech,
    [string]$OutDir = ""
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
if (-not $OutDir) { $OutDir = Join-Path $root "build\FnSpeak" }
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
if (-not $env:LIBCLANG_PATH -and (Test-Path "C:\Program Files\LLVM\bin\libclang.dll")) {
    $env:LIBCLANG_PATH = "C:\Program Files\LLVM\bin"
}

$features = if ($NoSpeech) { "" } elseif ($Whisper) { "whisper" } else { "windows" }
# The speech library's build script copies its DLLs into target\release\deps
# and fails if that folder isn't there yet.
New-Item -ItemType Directory -Force (Join-Path $root "target\release\deps") | Out-Null

Write-Host "==> Building FnSpeak (features: $(if ($features) { $features } else { 'none' }))"
$cargoArgs = @("build", "--release", "-p", "fnspeak-windows", "-p", "fnspeak-mcp", "--manifest-path", (Join-Path $root "Cargo.toml"))
if ($features) { $cargoArgs += @("--features", "fnspeak-windows/$features") }
& cargo @cargoArgs
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

Write-Host "==> Assembling $OutDir"
if (Test-Path $OutDir) { Remove-Item -Recurse -Force $OutDir }
New-Item -ItemType Directory -Force $OutDir, (Join-Path $OutDir "wordpacks") | Out-Null
$release = Join-Path $root "target\release"
Copy-Item (Join-Path $release "FnSpeak.exe") $OutDir
Copy-Item (Join-Path $release "fnspeak-mcp.exe") $OutDir
# onnxruntime and sherpa-onnx, only there when a speech engine is built in.
foreach ($pattern in "onnxruntime*.dll", "sherpa-onnx-*.dll", "cargs.dll") {
    Get-ChildItem -Path $release -Filter $pattern -ErrorAction SilentlyContinue | Copy-Item -Destination $OutDir
}
Copy-Item (Join-Path $root "wordpacks\packs\*.json") (Join-Path $OutDir "wordpacks")
Copy-Item (Join-Path $root "LICENSE") (Join-Path $OutDir "LICENSE.txt")
if ($env:LLAMA_SERVER) {
    if (-not (Test-Path $env:LLAMA_SERVER)) { throw "LLAMA_SERVER doesn't exist: $env:LLAMA_SERVER" }
    $llama = Split-Path -Parent $env:LLAMA_SERVER
    # llama.cpp's Windows builds come with their DLLs beside the exe.
    Copy-Item $env:LLAMA_SERVER $OutDir
    Get-ChildItem -Path $llama -Filter "*.dll" | Copy-Item -Destination $OutDir
}

Write-Host "Built $OutDir"
Write-Host "Models go in $env:LOCALAPPDATA\FnSpeak\Models (scripts\fetch-models.ps1, or the app downloads them on first run)."
