# Downloads the sherpa-onnx speech-engine runtime for Windows (shared build, v1.12.9),
# verifies it and copies the DLLs ORBITAL loads at runtime into src-tauri/dlls.
# Safe to re-run: does nothing if the DLLs are already there.
$ErrorActionPreference = "Stop"

$dest = Join-Path $PSScriptRoot "..\src-tauri\dlls"
$url  = "https://github.com/k2-fsa/sherpa-onnx/releases/download/v1.12.9/sherpa-onnx-v1.12.9-win-x64-shared.tar.bz2"
$sha  = "57a0dff63c468ed067c6ffd1a9c9b6f66f4cf73304d44b5f17518010ce2e0977"
$dlls = @("sherpa-onnx-c-api.dll", "onnxruntime.dll", "onnxruntime_providers_shared.dll", "cargs.dll")

New-Item -ItemType Directory -Force $dest | Out-Null
$have = $dlls | Where-Object { Test-Path (Join-Path $dest $_) }
if ($have.Count -eq $dlls.Count) { Write-Host "Speech engine DLLs already present."; exit 0 }

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("orbital-sherpa-" + [guid]::NewGuid())
New-Item -ItemType Directory -Force $tmp | Out-Null
$tar = Join-Path $tmp "sherpa.tar.bz2"

for ($i = 1; $i -le 3; $i++) {
    try {
        Write-Host "Downloading the speech engine (attempt $i)..."
        Invoke-WebRequest -Uri $url -OutFile $tar -UseBasicParsing
        break
    } catch {
        if ($i -eq 3) { throw }
        Start-Sleep -Seconds (5 * $i)
    }
}

if ((Get-FileHash $tar -Algorithm SHA256).Hash.ToLower() -ne $sha) { throw "Speech engine archive checksum mismatch." }

tar -xjf $tar -C $tmp
if ($LASTEXITCODE -ne 0) { throw "Could not extract the speech engine archive." }
$root = Get-ChildItem $tmp -Directory | Select-Object -First 1
foreach ($d in $dlls) {
    $src = Join-Path $root.FullName "lib\$d"
    if (-not (Test-Path $src)) { $src = Join-Path $root.FullName "bin\$d" }
    if (-not (Test-Path $src)) { throw "$d was not found in the speech engine archive." }
    Copy-Item $src (Join-Path $dest $d) -Force
}
Remove-Item $tmp -Recurse -Force
Write-Host "Speech engine ready: $($dlls -join ', ')"
