# Download models into %LOCALAPPDATA%\FnSpeak\Models, the Windows
# counterpart of fetch-models.sh. The app downloads Parakeet itself on first
# run; this is for setting up a machine from a terminal.
#
#   scripts\fetch-models.ps1                 # Parakeet, the default speech model
#   scripts\fetch-models.ps1 all             # Parakeet, Whisper, speaker model, cleanup model and llama-server
#   scripts\fetch-models.ps1 whisper cleanup # just those (cleanup brings llama-server with it)
#   scripts\fetch-models.ps1 llama-server    # just llama.cpp's server, for local cleanup
#
# Sizes: Parakeet TDT 0.6B int8 ~650 MB, Whisper large-v3-turbo q5 ~550 MB,
# CAM++ speaker embeddings ~28 MB, Qwen3 4B Instruct Q4_K_M ~2.5 GB,
# llama-server ~38 MB (Vulkan build) or ~25 MB (CPU build).
# Downloads go to a .part file first and pick up where they left off.
$ErrorActionPreference = "Stop"
$dest = if ($env:FNSPEAK_MODELS_DIR) { $env:FNSPEAK_MODELS_DIR } else { Join-Path $env:LOCALAPPDATA "FnSpeak\Models" }
New-Item -ItemType Directory -Force $dest | Out-Null
$what = if ($args.Count -eq 0) { @("parakeet") } elseif ($args -contains "all") { @("parakeet", "whisper", "speakers", "cleanup") } else { @($args) }
if ($what -contains "cleanup" -and $what -notcontains "llama-server") { $what += "llama-server" }

# The llama.cpp release the app downloads too (download.rs); keep them in step.
# Vulkan runs on any NVIDIA, AMD or Intel GPU without CUDA and carries the CPU
# backends as well; the CPU build is for PCs with no GPU or Vulkan driver.
$llamaBuild = "b12000"
$llamaAssets = @{
    vulkan = @("llama-$llamaBuild-bin-win-vulkan-x64.zip", 37490081, "7377042036a1db75639316459accc336e8fd4b772b27ae35f7ce19a66226a95d")
    cpu    = @("llama-$llamaBuild-bin-win-cpu-x64.zip", 24548752, "6fb512a768e6b93c9ced1d01e1f84a3a96bc16b5f0a5948e38fb320d6e067220")
}

$speakers = "3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx"
$models = @{
    # "recongition" is how the release tag is spelled upstream.
    parakeet = @("https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8.tar.bz2", "parakeet.tar.bz2")
    whisper  = @("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin", "ggml-large-v3-turbo-q5_0.bin")
    speakers = @("https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/$speakers", $speakers)
    cleanup  = @("https://huggingface.co/unsloth/Qwen3-4B-Instruct-2507-GGUF/resolve/main/Qwen3-4B-Instruct-2507-Q4_K_M.gguf", "Qwen3-4B-Instruct-2507-Q4_K_M.gguf")
}

function Fetch($url, $out) {
    if (Test-Path $out) { Write-Host "already have $(Split-Path -Leaf $out)"; return }
    Write-Host "downloading $(Split-Path -Leaf $out)"
    # curl.exe ships with Windows 10 and later; -C - resumes a .part.
    & curl.exe -fL --retry 3 -C - -o "$out.part" $url
    if ($LASTEXITCODE -ne 0) { throw "download failed: $url" }
    Move-Item -Force "$out.part" $out
}

foreach ($item in $what) {
    if ($item -eq "llama-server") {
        $folder = Join-Path $dest "llama-server"
        if (Test-Path (Join-Path $folder "llama-server.exe")) { Write-Host "already have llama-server"; continue }
        $gpu = Get-CimInstance Win32_VideoController | Where-Object { $_.Name -notmatch "Basic (Display|Render)" }
        $flavor = if ($env:FNSPEAK_LLAMA_BUILD) { $env:FNSPEAK_LLAMA_BUILD } elseif ($gpu -and (Test-Path "$env:WINDIR\System32\vulkan-1.dll")) { "vulkan" } else { "cpu" }
        $name, $size, $sha = $llamaAssets[$flavor]
        Write-Host "llama.cpp $llamaBuild, $flavor build"
        $zip = Join-Path $dest $name
        Fetch "https://github.com/ggml-org/llama.cpp/releases/download/$llamaBuild/$name" $zip
        $got = (Get-Item $zip).Length
        $hash = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLower()
        if ($got -ne $size -or $hash -ne $sha) { Remove-Item $zip; throw "llama.cpp download doesn't match the pinned size and SHA-256 ($got bytes, $hash)" }
        $tmp = Join-Path $dest "llama-server-unpack"
        if (Test-Path $tmp) { Remove-Item -Recurse -Force $tmp }
        New-Item -ItemType Directory $tmp | Out-Null
        & "$env:WINDIR\System32\tar.exe" -xf $zip -C $tmp
        if ($LASTEXITCODE -ne 0) { throw "couldn't unpack $zip" }
        # Only the server, its DLLs and the licences, as the app keeps.
        Get-ChildItem $tmp -File | Where-Object { $_.Name -ne "llama-server.exe" -and $_.Extension -ne ".dll" -and $_.Name -notlike "LICENSE*" } | Remove-Item
        Set-Content -Path (Join-Path $tmp "VERSION.txt") -Value "llama.cpp $llamaBuild $flavor"
        if (Test-Path $folder) { Remove-Item -Recurse -Force $folder }
        Move-Item $tmp $folder
        Remove-Item $zip
        continue
    }
    if (-not $models.ContainsKey($item)) { throw "unknown model '$item' (parakeet, whisper, speakers, cleanup, llama-server, all)" }
    $url, $file = $models[$item]
    if ($item -eq "parakeet") {
        $folder = Join-Path $dest "parakeet-tdt-0.6b-v2"
        if (Test-Path (Join-Path $folder "tokens.txt")) { Write-Host "already have parakeet-tdt-0.6b-v2"; continue }
        $archive = Join-Path $dest $file
        Fetch $url $archive
        $tmp = Join-Path $dest "parakeet-unpack"
        if (Test-Path $tmp) { Remove-Item -Recurse -Force $tmp }
        New-Item -ItemType Directory $tmp | Out-Null
        # Windows' own tar reads bzip2.
        & "$env:WINDIR\System32\tar.exe" -xjf $archive -C $tmp
        if ($LASTEXITCODE -ne 0) { throw "couldn't unpack $archive" }
        Move-Item (Join-Path $tmp "sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8") $folder
        Remove-Item -Recurse -Force $tmp, $archive
        continue
    }
    Fetch $url (Join-Path $dest $file)
}
Write-Host "models are in $dest"
