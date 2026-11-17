# Download models into %LOCALAPPDATA%\FnSpeak\Models, the Windows
# counterpart of fetch-models.sh. The app downloads Parakeet itself on first
# run; this is for setting up a machine from a terminal.
#
#   scripts\fetch-models.ps1                 # Parakeet, the default speech model
#   scripts\fetch-models.ps1 all             # Parakeet, Whisper, speaker model, cleanup model
#   scripts\fetch-models.ps1 whisper cleanup # just those
#
# Sizes: Parakeet TDT 0.6B int8 ~650 MB, Whisper large-v3-turbo q5 ~550 MB,
# CAM++ speaker embeddings ~28 MB, Qwen3 4B Instruct Q4_K_M ~2.5 GB.
# Downloads go to a .part file first and pick up where they left off.
$ErrorActionPreference = "Stop"
$dest = if ($env:FNSPEAK_MODELS_DIR) { $env:FNSPEAK_MODELS_DIR } else { Join-Path $env:LOCALAPPDATA "FnSpeak\Models" }
New-Item -ItemType Directory -Force $dest | Out-Null
$what = if ($args.Count -eq 0) { @("parakeet") } elseif ($args -contains "all") { @("parakeet", "whisper", "speakers", "cleanup") } else { $args }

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
    if (-not $models.ContainsKey($item)) { throw "unknown model '$item' (parakeet, whisper, speakers, cleanup, all)" }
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
if ($what -contains "cleanup") {
    Write-Host "note: local cleanup also needs llama-server.exe from llama.cpp's Windows release; choose it in Settings, Cleanup."
}
Write-Host "models are in $dest"
