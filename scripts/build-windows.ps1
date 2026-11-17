# Build FnSpeak for Windows into build\FnSpeak\: FnSpeak.exe, the speech
# engine's DLLs, fnspeak-mcp.exe and the word packs.
#
#   scripts\build-windows.ps1                 # release build with Parakeet
#   scripts\build-windows.ps1 -Whisper        # also Whisper (needs CMake)
#   scripts\build-windows.ps1 -NoSpeech       # no speech engine: fast, what CI's quick job builds
#   $env:LLAMA_SERVER = "C:\path\llama-server.exe"; scripts\build-windows.ps1
#                                             # bundle that llama-server instead of the
#                                             # downloaded one (scripts\fetch-models.ps1 llama-server)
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

# Whisper needs CMake; Visual Studio ships one, so use it if none is on PATH.
if ($Whisper -and -not (Get-Command cmake -ErrorAction SilentlyContinue)) {
    $vsCmake = Get-ChildItem "C:\Program Files*\Microsoft Visual Studio\*\*\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe" -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($vsCmake) { $env:PATH = "$($vsCmake.DirectoryName);$env:PATH" } else { throw "-Whisper needs CMake (winget install Kitware.CMake)" }
}
if ($Whisper) {
    # The cmake crate replaces CMake's Release flags with the C compiler's,
    # which with MSVC have no /O2: whisper.cpp then builds unoptimised and
    # takes ~50 s to load and minutes per dictation. whisper-rs-sys passes
    # CMAKE_* variables from the environment through, so put them back.
    # (Cargo doesn't notice the change: after an unoptimised build, run
    # `cargo clean -p whisper-rs-sys --release` once.)
    if (-not $env:CMAKE_C_FLAGS_RELEASE) { $env:CMAKE_C_FLAGS_RELEASE = "/O2 /Ob2 /DNDEBUG" }
    if (-not $env:CMAKE_CXX_FLAGS_RELEASE) { $env:CMAKE_CXX_FLAGS_RELEASE = "/O2 /Ob2 /DNDEBUG" }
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
# The licences of what ships beside FnSpeak.exe: the speech libraries' DLLs
# and llama-server. Their terms ask for the text to travel with the binaries.
Copy-Item (Join-Path $root "apps\windows\licenses") (Join-Path $OutDir "licenses") -Recurse
# llama-server for local cleanup, so a build runs it out of the box as the
# Mac's bundle does: LLAMA_SERVER if set, else the one fetch-models.ps1 or the
# app downloaded. Without one the app offers the download itself.
$llamaExe = if ($env:LLAMA_SERVER) { $env:LLAMA_SERVER } else { Join-Path $env:LOCALAPPDATA "FnSpeak\Models\llama-server\llama-server.exe" }
if ($env:LLAMA_SERVER -and -not (Test-Path $env:LLAMA_SERVER)) { throw "LLAMA_SERVER doesn't exist: $env:LLAMA_SERVER" }
if (Test-Path $llamaExe) {
    $llama = Split-Path -Parent $llamaExe
    # In a folder of its own: its DLLs (ggml, libomp) mustn't sit beside
    # FnSpeak.exe's. llama.cpp's Windows builds keep their DLLs next to the exe.
    $llamaOut = Join-Path $OutDir "llama"
    New-Item -ItemType Directory -Force $llamaOut | Out-Null
    Copy-Item $llamaExe (Join-Path $llamaOut "llama-server.exe")
    Get-ChildItem -Path $llama -File | Where-Object { $_.Extension -eq ".dll" -or $_.Name -like "LICENSE*" -or $_.Name -eq "VERSION.txt" } | Copy-Item -Destination $llamaOut
    Write-Host "Bundled llama-server from $llama"
} else {
    Write-Host "No llama-server to bundle; the app downloads it when local cleanup is chosen."
}

Write-Host "Built $OutDir"
Write-Host "Models go in $env:LOCALAPPDATA\FnSpeak\Models (scripts\fetch-models.ps1, or the app downloads them on first run)."
