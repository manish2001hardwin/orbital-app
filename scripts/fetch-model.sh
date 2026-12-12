#!/usr/bin/env bash
# Same as fetch-model.ps1, for macOS/Linux development.
set -euo pipefail
cd "$(dirname "$0")/.."
DEST=src-tauri/models/parakeet
MODEL_SHA=9177a9146cf32ee0cc8152276ef95116f312018d316be37ccf57f7efea81fc1a
TOKENS_SHA=450e56bd2f036fe5b6aa821865838cc5aa9d8b0106134ce9a9ba0664abe6cd10
URL=https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet_tdt_ctc_110m-en-36000-int8.tar.bz2
ok() { [ -f "$1" ] && [ "$(sha256sum "$1" | cut -d' ' -f1)" = "$2" ]; }
if ok "$DEST/model.int8.onnx" "$MODEL_SHA" && ok "$DEST/tokens.txt" "$TOKENS_SHA"; then echo "Speech model already present."; exit 0; fi
mkdir -p "$DEST"; TMP=$(mktemp -d)
curl -fL --retry 3 -o "$TMP/m.tar.bz2" "$URL"
tar -xjf "$TMP/m.tar.bz2" -C "$TMP"
cp "$TMP"/*/model.int8.onnx "$TMP"/*/tokens.txt "$DEST"/
rm -rf "$TMP"
ok "$DEST/model.int8.onnx" "$MODEL_SHA" && ok "$DEST/tokens.txt" "$TOKENS_SHA" && echo "Speech model ready."
