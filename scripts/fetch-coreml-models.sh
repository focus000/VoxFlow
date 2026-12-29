#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
COREML_DIR="${VOXFLOW_COREML_OUT_DIR:-${ROOT_DIR}/models/coreml-ane}"

SENSEVOICE_BASE="https://huggingface.co/FluidInference/sensevoice-small-coreml/resolve/main"
SILERO_VAD_BASE="https://huggingface.co/FluidInference/silero-vad-coreml/resolve/main"

rm -rf "${COREML_DIR}/silero_vad.mlmodelc"

mkdir -p \
  "${COREML_DIR}/SenseVoicePreprocessor.mlmodelc/weights" \
  "${COREML_DIR}/SenseVoicePreprocessor.mlmodelc/analytics" \
  "${COREML_DIR}/SenseVoiceSmall_int8.mlmodelc/weights" \
  "${COREML_DIR}/SenseVoiceSmall_int8.mlmodelc/analytics" \
  "${COREML_DIR}/silero-vad-unified-256ms-v6.2.1.mlmodelc/weights" \
  "${COREML_DIR}/silero-vad-unified-256ms-v6.2.1.mlmodelc/analytics"

file_size_bytes() {
  if stat -c%s "$1" >/dev/null 2>&1; then
    stat -c%s "$1"
  else
    stat -f%z "$1"
  fi
}

fetch_file() {
  local url="$1"
  local dest="$2"
  local min_bytes="${3:-1}"

  if [[ -f "${dest}" ]]; then
    local existing_size
    existing_size="$(file_size_bytes "${dest}")"
    if (( existing_size >= min_bytes )); then
      echo "[ok] cached ${dest} (${existing_size} bytes)"
      return 0
    fi
  fi

  mkdir -p "$(dirname "${dest}")"
  local tmp="${dest}.part.$$"
  trap 'rm -f "${tmp}"' RETURN
  echo "[fetch] ${url} -> ${dest}"
  curl -fL --retry 4 --retry-delay 2 --connect-timeout 20 -o "${tmp}" "${url}"
  local downloaded_size
  downloaded_size="$(file_size_bytes "${tmp}")"
  if (( downloaded_size < min_bytes )); then
    rm -f "${tmp}"
    echo "[error] ${dest} too small (${downloaded_size} < ${min_bytes} bytes)" >&2
    exit 1
  fi
  mv -f "${tmp}" "${dest}"
  trap - RETURN
}

fetch_file "${SENSEVOICE_BASE}/SenseVoicePreprocessor.mlmodelc/coremldata.bin" \
  "${COREML_DIR}/SenseVoicePreprocessor.mlmodelc/coremldata.bin" 200
fetch_file "${SENSEVOICE_BASE}/SenseVoicePreprocessor.mlmodelc/model.mil" \
  "${COREML_DIR}/SenseVoicePreprocessor.mlmodelc/model.mil" 10000
fetch_file "${SENSEVOICE_BASE}/SenseVoicePreprocessor.mlmodelc/weights/weight.bin" \
  "${COREML_DIR}/SenseVoicePreprocessor.mlmodelc/weights/weight.bin" 2500000
fetch_file "${SENSEVOICE_BASE}/SenseVoicePreprocessor.mlmodelc/analytics/coremldata.bin" \
  "${COREML_DIR}/SenseVoicePreprocessor.mlmodelc/analytics/coremldata.bin" 100

fetch_file "${SENSEVOICE_BASE}/SenseVoiceSmall_int8.mlmodelc/coremldata.bin" \
  "${COREML_DIR}/SenseVoiceSmall_int8.mlmodelc/coremldata.bin" 200
fetch_file "${SENSEVOICE_BASE}/SenseVoiceSmall_int8.mlmodelc/model.mil" \
  "${COREML_DIR}/SenseVoiceSmall_int8.mlmodelc/model.mil" 500000
fetch_file "${SENSEVOICE_BASE}/SenseVoiceSmall_int8.mlmodelc/weights/weight.bin" \
  "${COREML_DIR}/SenseVoiceSmall_int8.mlmodelc/weights/weight.bin" 200000000
fetch_file "${SENSEVOICE_BASE}/SenseVoiceSmall_int8.mlmodelc/analytics/coremldata.bin" \
  "${COREML_DIR}/SenseVoiceSmall_int8.mlmodelc/analytics/coremldata.bin" 100

fetch_file "${SENSEVOICE_BASE}/vocab.json" \
  "${COREML_DIR}/vocab.json" 250000

SILERO_UNIFIED_BUNDLE="silero-vad-unified-256ms-v6.2.1.mlmodelc"
fetch_file "${SILERO_VAD_BASE}/${SILERO_UNIFIED_BUNDLE}/coremldata.bin" \
  "${COREML_DIR}/${SILERO_UNIFIED_BUNDLE}/coremldata.bin" 200
fetch_file "${SILERO_VAD_BASE}/${SILERO_UNIFIED_BUNDLE}/metadata.json" \
  "${COREML_DIR}/${SILERO_UNIFIED_BUNDLE}/metadata.json" 500
fetch_file "${SILERO_VAD_BASE}/${SILERO_UNIFIED_BUNDLE}/model.mil" \
  "${COREML_DIR}/${SILERO_UNIFIED_BUNDLE}/model.mil" 20000
fetch_file "${SILERO_VAD_BASE}/${SILERO_UNIFIED_BUNDLE}/weights/weight.bin" \
  "${COREML_DIR}/${SILERO_UNIFIED_BUNDLE}/weights/weight.bin" 800000
fetch_file "${SILERO_VAD_BASE}/${SILERO_UNIFIED_BUNDLE}/analytics/coremldata.bin" \
  "${COREML_DIR}/${SILERO_UNIFIED_BUNDLE}/analytics/coremldata.bin" 100

ATTR_TMP="${COREML_DIR}/ATTRIBUTION.txt.part.$$"
cat > "${ATTR_TMP}" <<'EOF'
VoxFlow CoreML Apple Neural Engine (ANE) Speech Model Bundle

1. SenseVoiceSmall (Multilingual ASR: zh / en / yue / ja / ko)
   - Base model: FunAudioLLM/SenseVoiceSmall (https://huggingface.co/FunAudioLLM/SenseVoiceSmall)
   - Upstream project: FunAudioLLM/SenseVoice (https://github.com/FunAudioLLM/SenseVoice) and ModelScope FunASR (https://github.com/modelscope/FunASR)
   - CoreML ANE conversion: FluidInference/sensevoice-small-coreml (https://huggingface.co/FluidInference/sensevoice-small-coreml) from the FluidAudio project (https://github.com/FluidInference/FluidAudio)
   - License: SenseVoice upstream model license (https://github.com/FunAudioLLM/SenseVoice)

2. Silero VAD Unified 256ms v6.2.1 (Stateful Voice Activity Detection)
   - Base model: snakers4/silero-vad (https://github.com/snakers4/silero-vad, MIT License)
   - CoreML ANE conversion: FluidInference/silero-vad-coreml silero-vad-unified-256ms-v6.2.1.mlmodelc (https://huggingface.co/FluidInference/silero-vad-coreml, MIT License)
EOF
mv -f "${ATTR_TMP}" "${COREML_DIR}/ATTRIBUTION.txt"

python3 - "${COREML_DIR}" <<'PY'
import json
import os
import sys

coreml_dir = sys.argv[1]
vad_bundle = "silero-vad-unified-256ms-v6.2.1.mlmodelc"

bundles = [
    ("SenseVoicePreprocessor.mlmodelc", 2_500_000),
    ("SenseVoiceSmall_int8.mlmodelc", 200_000_000),
    (vad_bundle, 800_000),
]

for bundle_name, min_weight_bytes in bundles:
    bundle_dir = os.path.join(coreml_dir, bundle_name)
    for rel in ("coremldata.bin", "model.mil", "weights/weight.bin", "analytics/coremldata.bin"):
        full = os.path.join(bundle_dir, rel)
        if not os.path.isfile(full) or os.path.getsize(full) <= 0:
            raise RuntimeError(f"Missing or empty CoreML file: {bundle_name}/{rel}")

    mil_path = os.path.join(bundle_dir, "model.mil")
    with open(mil_path, "r", encoding="utf-8") as f:
        mil_text = f.read()
    if not mil_text.startswith("program("):
        raise RuntimeError(f"Invalid MIL program header in {bundle_name}/model.mil")

    if bundle_name == vad_bundle:
        for token in ("audio_input", "cell_state", "hidden_state", "vad_output", "new_hidden_state", "new_cell_state"):
            if token not in mil_text:
                raise RuntimeError(f"Missing expected tensor '{token}' in {vad_bundle}/model.mil")

    weight_size = os.path.getsize(os.path.join(bundle_dir, "weights/weight.bin"))
    if weight_size < min_weight_bytes:
        raise RuntimeError(
            f"Unexpectedly small {bundle_name}/weights/weight.bin: {weight_size} < {min_weight_bytes}"
        )

vad_meta_path = os.path.join(coreml_dir, vad_bundle, "metadata.json")
with open(vad_meta_path, "r", encoding="utf-8") as f:
    vad_meta = json.load(f)
if not isinstance(vad_meta, list) or not vad_meta:
    raise RuntimeError(f"Invalid {vad_bundle}/metadata.json")

vocab_path = os.path.join(coreml_dir, "vocab.json")
with open(vocab_path, "r", encoding="utf-8") as f:
    vocab = json.load(f)
if not isinstance(vocab, list) or len(vocab) != 25055:
    raise RuntimeError(f"Expected vocab.json list of length 25055, got {type(vocab).__name__} len={len(vocab) if isinstance(vocab, list) else 'n/a'}")
if vocab[0] != "<unk>":
    raise RuntimeError(f"Expected vocab[0] == '<unk>', got {vocab[0]!r}")

attr_path = os.path.join(coreml_dir, "ATTRIBUTION.txt")
if not os.path.isfile(attr_path) or os.path.getsize(attr_path) < 200:
    raise RuntimeError("Missing or incomplete ATTRIBUTION.txt")

print(f"[ok] verified CoreML ANE bundle in {coreml_dir} (vocab={len(vocab)} tokens, vad={vad_bundle})")
PY
