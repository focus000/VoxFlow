#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
COREML_DIR="${VOXFLOW_COREML_OUT_DIR:-${ROOT_DIR}/models/coreml-ane}"

HF_BASE="${VOXFLOW_HF_BASE:-https://huggingface.co}"
HF_FALLBACK_BASE="${VOXFLOW_HF_FALLBACK_BASE:-https://hf-mirror.com}"
SENSEVOICE_REPO="FluidInference/sensevoice-small-coreml/resolve/main"
SILERO_VAD_REPO="FluidInference/silero-vad-coreml/resolve/main"
QWEN3_ANE_REPO="anemll/anemll-Qwen-Qwen3-0.6B-ctx512_0.3.4/resolve/main"

SENSEVOICE_BASE="${HF_BASE}/${SENSEVOICE_REPO}"
SILERO_VAD_BASE="${HF_BASE}/${SILERO_VAD_REPO}"
QWEN3_ANE_BASE="${HF_BASE}/${QWEN3_ANE_REPO}"

rm -rf "${COREML_DIR}/silero_vad.mlmodelc"

mkdir -p \
  "${COREML_DIR}/SenseVoicePreprocessor.mlmodelc/weights" \
  "${COREML_DIR}/SenseVoicePreprocessor.mlmodelc/analytics" \
  "${COREML_DIR}/SenseVoiceSmall_int8.mlmodelc/weights" \
  "${COREML_DIR}/SenseVoiceSmall_int8.mlmodelc/analytics" \
  "${COREML_DIR}/silero-vad-unified-256ms-v6.2.1.mlmodelc/weights" \
  "${COREML_DIR}/silero-vad-unified-256ms-v6.2.1.mlmodelc/analytics" \
  "${COREML_DIR}/qwen3-0.6b-ane/qwen_embeddings.mlmodelc/weights" \
  "${COREML_DIR}/qwen3-0.6b-ane/qwen_embeddings.mlmodelc/analytics" \
  "${COREML_DIR}/qwen3-0.6b-ane/qwen_FFN_PF_lut6_chunk_01of01.mlmodelc/weights" \
  "${COREML_DIR}/qwen3-0.6b-ane/qwen_FFN_PF_lut6_chunk_01of01.mlmodelc/analytics" \
  "${COREML_DIR}/qwen3-0.6b-ane/qwen_lm_head_lut6.mlmodelc/weights" \
  "${COREML_DIR}/qwen3-0.6b-ane/qwen_lm_head_lut6.mlmodelc/analytics"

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
  trap 'rm -f "${tmp}" "${tmp}.aria2"' RETURN
  echo "[fetch] ${url} -> ${dest}"
  local fallback_url="${url/${HF_BASE}/${HF_FALLBACK_BASE}}"
  if command -v aria2c >/dev/null 2>&1 && (( min_bytes >= 20000000 )); then
    aria2c -x 16 -s 16 -k 1M --continue=true --allow-overwrite=true --auto-file-renaming=false \
      --max-tries=5 --retry-wait=2 -d "$(dirname "${tmp}")" -o "$(basename "${tmp}")" "${url}" \
      || aria2c -x 16 -s 16 -k 1M --continue=true --allow-overwrite=true --auto-file-renaming=false \
        --max-tries=6 --retry-wait=2 -d "$(dirname "${tmp}")" -o "$(basename "${tmp}")" "${fallback_url}"
  else
    curl -fL --retry 3 --retry-delay 2 --connect-timeout 15 -o "${tmp}" "${url}" \
      || curl -fL --retry 4 --retry-delay 2 --connect-timeout 20 -o "${tmp}" "${fallback_url}"
  fi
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

QWEN3_DIR="${COREML_DIR}/qwen3-0.6b-ane"
fetch_file "${QWEN3_ANE_BASE}/meta.yaml"             "${QWEN3_DIR}/meta.yaml"             200
fetch_file "${QWEN3_ANE_BASE}/config.json"           "${QWEN3_DIR}/config.json"           20
fetch_file "${QWEN3_ANE_BASE}/tokenizer_config.json" "${QWEN3_DIR}/tokenizer_config.json" 1000
fetch_file "${QWEN3_ANE_BASE}/vocab.json"            "${QWEN3_DIR}/vocab.json"            2000000
fetch_file "${QWEN3_ANE_BASE}/merges.txt"            "${QWEN3_DIR}/merges.txt"            1500000

for qbundle in \
  "qwen_embeddings.mlmodelc:290000000:1000" \
  "qwen_FFN_PF_lut6_chunk_01of01.mlmodelc:310000000:1000000" \
  "qwen_lm_head_lut6.mlmodelc:110000000:10000"; do
  IFS=":" read -r qb_name qb_min_weight qb_min_mil <<< "${qbundle}"
  fetch_file "${QWEN3_ANE_BASE}/${qb_name}/coremldata.bin"           "${QWEN3_DIR}/${qb_name}/coremldata.bin"           200
  fetch_file "${QWEN3_ANE_BASE}/${qb_name}/metadata.json"            "${QWEN3_DIR}/${qb_name}/metadata.json"            500
  fetch_file "${QWEN3_ANE_BASE}/${qb_name}/model.mil"                "${QWEN3_DIR}/${qb_name}/model.mil"                "${qb_min_mil}"
  fetch_file "${QWEN3_ANE_BASE}/${qb_name}/analytics/coremldata.bin" "${QWEN3_DIR}/${qb_name}/analytics/coremldata.bin" 100
  fetch_file "${QWEN3_ANE_BASE}/${qb_name}/weights/weight.bin"       "${QWEN3_DIR}/${qb_name}/weights/weight.bin"       "${qb_min_weight}"
done

ATTR_TMP="${COREML_DIR}/ATTRIBUTION.txt.part.$$"
cat > "${ATTR_TMP}" <<'EOF'
VoxFlow CoreML Apple Neural Engine (ANE) Speech & Language Model Bundle

1. SenseVoiceSmall (Multilingual ASR: zh / en / yue / ja / ko)
   - Base model: FunAudioLLM/SenseVoiceSmall (https://huggingface.co/FunAudioLLM/SenseVoiceSmall)
   - Upstream project: FunAudioLLM/SenseVoice (https://github.com/FunAudioLLM/SenseVoice) and ModelScope FunASR (https://github.com/modelscope/FunASR)
   - CoreML ANE conversion: FluidInference/sensevoice-small-coreml (https://huggingface.co/FluidInference/sensevoice-small-coreml) from the FluidAudio project (https://github.com/FluidInference/FluidAudio)
   - License: SenseVoice upstream model license (https://github.com/FunAudioLLM/SenseVoice)

2. Silero VAD Unified 256ms v6.2.1 (Stateful Voice Activity Detection)
   - Base model: snakers4/silero-vad (https://github.com/snakers4/silero-vad, MIT License)
   - CoreML ANE conversion: FluidInference/silero-vad-coreml silero-vad-unified-256ms-v6.2.1.mlmodelc (https://huggingface.co/FluidInference/silero-vad-coreml, MIT License)

3. Qwen3-0.6B-LUT6 Context-512 (On-Device Polish & SelectedTextCommand SLM)
   - Base model: Qwen/Qwen3-0.6B (https://huggingface.co/Qwen/Qwen3-0.6B, Apache-2.0 License)
   - CoreML ANE conversion: anemll/anemll-Qwen-Qwen3-0.6B-ctx512_0.3.4 (https://huggingface.co/anemll/anemll-Qwen-Qwen3-0.6B-ctx512_0.3.4, MIT License)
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
    ("qwen3-0.6b-ane/qwen_embeddings.mlmodelc", 290_000_000),
    ("qwen3-0.6b-ane/qwen_FFN_PF_lut6_chunk_01of01.mlmodelc", 310_000_000),
    ("qwen3-0.6b-ane/qwen_lm_head_lut6.mlmodelc", 110_000_000),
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

qwen_vocab_path = os.path.join(coreml_dir, "qwen3-0.6b-ane", "vocab.json")
with open(qwen_vocab_path, "r", encoding="utf-8") as f:
    qwen_vocab = json.load(f)
if not isinstance(qwen_vocab, dict) or len(qwen_vocab) < 150000:
    raise RuntimeError(f"Expected Qwen3 vocab.json dict >= 150000 entries, got {type(qwen_vocab).__name__}")

print(f"[ok] verified CoreML ANE bundle in {coreml_dir} (asr_vocab={len(vocab)}, qwen_vocab={len(qwen_vocab)}, vad={vad_bundle})")
PY
