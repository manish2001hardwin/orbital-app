# Downloads the offline speech model (NVIDIA Parakeet 110M, int8) used by ORBITAL and
# verifies it. Safe to re-run: does nothing if the files are already correct.
$ErrorActionPreference = "Stop"

$dest = Join-Path $PSScriptRoot "..\src-tauri\models\parakeet"
$modelHash  = "9177a9146cf32ee0cc8152276ef95116f312018d316be37ccf57f7efea81fc1a"
$tokensHash = "450e56bd2f036fe5b6aa821865838cc5aa9d8b0106134ce9a9ba0664abe6cd10"
$url = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet_tdt_ctc_110m-en-36000-int8.tar.bz2"

function Test-Hash($path, $expected) {
    (Test-Path $path) -and ((Get-FileHash $path -Algorithm SHA256).Hash.ToLower() -eq $expected)
}

$modelFile = Join-Path $dest "model.int8.onnx"
$tokensFile = Join-Path $dest "tokens.txt"
if ((Test-Hash $modelFile $modelHash) -and (Test-Hash $tokensFile $tokensHash)) {
    Write-Host "Speech model already present."
    exit 0
}

New-Item -ItemType Directory -Force $dest | Out-Null
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("orbital-model-" + [guid]::NewGuid())
New-Item -ItemType Directory -Force $tmp | Out-Null
$tar = Join-Path $tmp "model.tar.bz2"

for ($i = 1; $i -le 3; $i++) {
    try {
        Write-Host "Downloading speech model (attempt $i)..."
        Invoke-WebRequest -Uri $url -OutFile $tar -UseBasicParsing
        break
    } catch {
        if ($i -eq 3) { throw }
        Start-Sleep -Seconds (5 * $i)
    }
}

tar -xjf $tar -C $tmp
if ($LASTEXITCODE -ne 0) { throw "Could not extract the speech model archive." }
$src = Get-ChildItem $tmp -Directory | Select-Object -First 1
Copy-Item (Join-Path $src.FullName "model.int8.onnx") $modelFile -Force
Copy-Item (Join-Path $src.FullName "tokens.txt") $tokensFile -Force
Remove-Item $tmp -Recurse -Force

if (-not (Test-Hash $modelFile $modelHash))  { throw "Speech model checksum mismatch." }
if (-not (Test-Hash $tokensFile $tokensHash)) { throw "Speech tokens checksum mismatch." }
Write-Host "Speech model ready."
