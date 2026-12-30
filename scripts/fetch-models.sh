#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CACHE_DIR="${ROOT_DIR}/third_party/cache"
THIRD_PARTY_DIR="${ROOT_DIR}/third_party"
MODELS_DIR="${ROOT_DIR}/models"

SDK_ONLY=0
EXTRAS=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --sdk-only)
      SDK_ONLY=1
      shift
      ;;
    --extra)
      if [[ $# -lt 2 || -z "${2:-}" ]]; then
        echo "Usage: $0 [--sdk-only] [--extra <streaming-zipformer-small|qwen3-asr-0.6b-int8|qwen3-asr-1.7b-int8|qwen3.5-2b-int8|qwen3.5-4b-int8|qwen3-4b-ane|all-extras>]" >&2
        exit 2
      fi
      EXTRAS+=("$2")
      shift 2
      ;;
    --extra=*)
      EXTRAS+=("${1#--extra=}")
      shift
      ;;
    *)
      echo "Usage: $0 [--sdk-only] [--extra <streaming-zipformer-small|qwen3-asr-0.6b-int8|qwen3-asr-1.7b-int8|qwen3.5-2b-int8|qwen3.5-4b-int8|qwen3-4b-ane|all-extras>]" >&2
      exit 2
      ;;
  esac
done

for extra_name in ${EXTRAS[@]+"${EXTRAS[@]}"}; do
  case "${extra_name}" in
    streaming-zipformer-small|qwen3-asr-0.6b-int8|qwen3-asr-1.7b-int8|qwen3.5-2b-int8|qwen3.5-4b-int8|qwen3-4b-ane|all-extras)
      ;;
    *)
      echo "[error] unknown --extra bundle '${extra_name}' (expected streaming-zipformer-small, qwen3-asr-0.6b-int8, qwen3-asr-1.7b-int8, qwen3.5-2b-int8, qwen3.5-4b-int8, qwen3-4b-ane, or all-extras)" >&2
      exit 2
      ;;
  esac
done

mkdir -p \
  "${CACHE_DIR}" \
  "${THIRD_PARTY_DIR}" \
  "${MODELS_DIR}/silero-vad" \
  "${MODELS_DIR}/sense-voice-int8" \
  "${MODELS_DIR}/qwen3-0.6b-int8" \
  "${MODELS_DIR}/test-wavs"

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
  echo "[fetch] ${url} -> ${dest}"
  if command -v aria2c >/dev/null 2>&1 && (( min_bytes >= 20000000 )); then
    aria2c -x 16 -s 16 -k 1M --continue=true --allow-overwrite=true --auto-file-renaming=false \
      --max-tries=6 --retry-wait=2 -d "$(dirname "${tmp}")" -o "$(basename "${tmp}")" "${url}"
  else
    curl -fL --retry 5 --retry-delay 2 --connect-timeout 20 -o "${tmp}" "${url}"
  fi
  local downloaded_size
  downloaded_size="$(file_size_bytes "${tmp}")"
  if (( downloaded_size < min_bytes )); then
    rm -f "${tmp}"
    echo "[error] ${dest} too small (${downloaded_size} < ${min_bytes} bytes)" >&2
    exit 1
  fi
  mv -f "${tmp}" "${dest}"
}

fetch_qwen3_asr_bundle() {
  local upstream_name="$1"
  local dest_subdir="$2"
  local encoder_min="$3"
  local embed_min="$4"
  local decoder_min="$5"
  local base_url="${VOXFLOW_NCNN_MODELZOO_BASE:-https://mirrors.sdu.edu.cn/ncnn_modelzoo}/${upstream_name}"
  local target_dir="${MODELS_DIR}/${dest_subdir}"

  mkdir -p "${target_dir}"
  fetch_file "${base_url}/model.json"                            "${target_dir}/model.json"                            1000
  fetch_file "${base_url}/vocab.txt"                             "${target_dir}/vocab.txt"                             1400000
  fetch_file "${base_url}/merges.txt"                            "${target_dir}/merges.txt"                            1500000
  fetch_file "${base_url}/qwen3_asr_mel.ncnn.param"              "${target_dir}/qwen3_asr_mel.ncnn.param"              100
  fetch_file "${base_url}/qwen3_asr_mel.ncnn.bin"                "${target_dir}/qwen3_asr_mel.ncnn.bin"                40000
  fetch_file "${base_url}/qwen3_asr_audio_conv.ncnn.param"       "${target_dir}/qwen3_asr_audio_conv.ncnn.param"       500
  fetch_file "${base_url}/qwen3_asr_audio_conv.ncnn.bin"         "${target_dir}/qwen3_asr_audio_conv.ncnn.bin"         20000000
  fetch_file "${base_url}/qwen3_asr_audio_encoder.ncnn.param"    "${target_dir}/qwen3_asr_audio_encoder.ncnn.param"    10000
  fetch_file "${base_url}/qwen3_asr_audio_encoder.ncnn.bin"      "${target_dir}/qwen3_asr_audio_encoder.ncnn.bin"      "${encoder_min}"
  fetch_file "${base_url}/qwen3_asr_text_embed.ncnn.param"       "${target_dir}/qwen3_asr_text_embed.ncnn.param"       100
  fetch_file "${base_url}/qwen3_asr_text_embed.ncnn.bin"         "${target_dir}/qwen3_asr_text_embed.ncnn.bin"         "${embed_min}"
  fetch_file "${base_url}/qwen3_asr_lm_head.ncnn.param"          "${target_dir}/qwen3_asr_lm_head.ncnn.param"          100
  fetch_file "${base_url}/qwen3_asr_decoder.ncnn.param"          "${target_dir}/qwen3_asr_decoder.ncnn.param"          50000
  fetch_file "${base_url}/qwen3_asr_decoder.ncnn.bin"            "${target_dir}/qwen3_asr_decoder.ncnn.bin"            "${decoder_min}"
}

fetch_qwen35_slm_bundle() {
  local upstream_name="$1"
  local dest_subdir="$2"
  local stem="$3"
  local embed_min="$4"
  local decoder_min="$5"
  local base_url="${VOXFLOW_NCNN_MODELZOO_BASE:-https://mirrors.sdu.edu.cn/ncnn_modelzoo}/${upstream_name}"
  local target_dir="${MODELS_DIR}/${dest_subdir}"

  mkdir -p "${target_dir}"
  fetch_file "${base_url}/model.json"                       "${target_dir}/model.json"                       1000
  fetch_file "${base_url}/vocab.txt"                        "${target_dir}/vocab.txt"                        2500000
  fetch_file "${base_url}/merges.txt"                       "${target_dir}/merges.txt"                       2500000
  fetch_file "${base_url}/${stem}_embed_token.ncnn.param"   "${target_dir}/${stem}_embed_token.ncnn.param"   100
  fetch_file "${base_url}/${stem}_embed_token.ncnn.bin"     "${target_dir}/${stem}_embed_token.ncnn.bin"     "${embed_min}"
  fetch_file "${base_url}/${stem}_proj_out.ncnn.param"      "${target_dir}/${stem}_proj_out.ncnn.param"      100
  fetch_file "${base_url}/${stem}_decoder.ncnn.param"       "${target_dir}/${stem}_decoder.ncnn.param"       30000
  fetch_file "${base_url}/${stem}_decoder.ncnn.bin"         "${target_dir}/${stem}_decoder.ncnn.bin"         "${decoder_min}"
}

fetch_qwen3_4b_ane_bundle() {
  local base_url="${VOXFLOW_QWEN3_4B_ANE_BASE:-https://huggingface.co/anemll/anemll-Qwen3-4B-ctx1024_0.3.0/resolve/main}"
  local target_dir="${MODELS_DIR}/coreml-ane/qwen3-4b-ane"

  mkdir -p "${target_dir}"
  fetch_file "${base_url}/meta.yaml"              "${target_dir}/meta.yaml"              200
  fetch_file "${base_url}/tokenizer_config.json"  "${target_dir}/tokenizer_config.json"  1000
  fetch_file "${base_url}/vocab.json"             "${target_dir}/vocab.json"             2000000
  fetch_file "${base_url}/merges.txt"             "${target_dir}/merges.txt"             1500000

  local mlmodelc_specs=(
    "qwen_embeddings.mlmodelc:700000000"
    "qwen_FFN_PF_lut4_chunk_01of02.mlmodelc:900000000"
    "qwen_FFN_PF_lut4_chunk_02of02.mlmodelc:900000000"
    "qwen_lm_head_lut8.mlmodelc:350000000"
  )
  local spec pkg weight_min
  for spec in "${mlmodelc_specs[@]}"; do
    pkg="${spec%%:*}"
    weight_min="${spec##*:}"
    fetch_file "${base_url}/${pkg}/coremldata.bin"           "${target_dir}/${pkg}/coremldata.bin"           100
    fetch_file "${base_url}/${pkg}/metadata.json"            "${target_dir}/${pkg}/metadata.json"            500
    fetch_file "${base_url}/${pkg}/model.mil"                "${target_dir}/${pkg}/model.mil"                500
    fetch_file "${base_url}/${pkg}/analytics/coremldata.bin" "${target_dir}/${pkg}/analytics/coremldata.bin" 16
    fetch_file "${base_url}/${pkg}/weights/weight.bin"       "${target_dir}/${pkg}/weights/weight.bin"       "${weight_min}"
  done
}

fetch_streaming_zipformer_bundle() {
  local zf_base="https://huggingface.co/csukuangfj/sherpa-ncnn-streaming-zipformer-small-bilingual-zh-en-2023-02-16/resolve/main"
  local zf_dir="${MODELS_DIR}/streaming-zipformer-small"
  mkdir -p "${zf_dir}"
  fetch_file "${zf_base}/encoder_jit_trace-pnnx.ncnn.param" "${zf_dir}/encoder_jit_trace-pnnx.ncnn.param" 10000
  fetch_file "${zf_base}/encoder_jit_trace-pnnx.ncnn.bin"   "${zf_dir}/encoder_jit_trace-pnnx.ncnn.bin"   20000000
  fetch_file "${zf_base}/decoder_jit_trace-pnnx.ncnn.param" "${zf_dir}/decoder_jit_trace-pnnx.ncnn.param" 100
  fetch_file "${zf_base}/decoder_jit_trace-pnnx.ncnn.bin"   "${zf_dir}/decoder_jit_trace-pnnx.ncnn.bin"   100000
  fetch_file "${zf_base}/joiner_jit_trace-pnnx.ncnn.param"  "${zf_dir}/joiner_jit_trace-pnnx.ncnn.param"  100
  fetch_file "${zf_base}/joiner_jit_trace-pnnx.ncnn.bin"    "${zf_dir}/joiner_jit_trace-pnnx.ncnn.bin"    100000
  fetch_file "${zf_base}/tokens.txt"                        "${zf_dir}/tokens.txt"                        10000
}

fetch_qwen3_asr_1_7b_repaired_bundle() {
  local modelzoo_root="${VOXFLOW_NCNN_MODELZOO_BASE:-https://mirrors.sdu.edu.cn/ncnn_modelzoo}"
  local int8_base="${modelzoo_root}/qwen3_asr_1.7b_int8"
  local bf16_base="${modelzoo_root}/qwen3_asr_1.7b"
  local target_dir="${MODELS_DIR}/qwen3-asr-1.7b-int8"
  local expected_sha="ab8a212fc99211f912b076245fc2dfa34eeca70200818731d732f350f7b85752"

  mkdir -p "${target_dir}"
  fetch_file "${int8_base}/model.json"                         "${target_dir}/model.json"                         1000
  fetch_file "${int8_base}/vocab.txt"                          "${target_dir}/vocab.txt"                          1400000
  fetch_file "${int8_base}/merges.txt"                         "${target_dir}/merges.txt"                         1500000
  fetch_file "${int8_base}/qwen3_asr_mel.ncnn.param"           "${target_dir}/qwen3_asr_mel.ncnn.param"           100
  fetch_file "${int8_base}/qwen3_asr_mel.ncnn.bin"             "${target_dir}/qwen3_asr_mel.ncnn.bin"             40000
  fetch_file "${int8_base}/qwen3_asr_audio_conv.ncnn.param"    "${target_dir}/qwen3_asr_audio_conv.ncnn.param"    500
  fetch_file "${int8_base}/qwen3_asr_audio_conv.ncnn.bin"      "${target_dir}/qwen3_asr_audio_conv.ncnn.bin"      22000000
  fetch_file "${int8_base}/qwen3_asr_audio_encoder.ncnn.param" "${target_dir}/qwen3_asr_audio_encoder.ncnn.param" 15000
  fetch_file "${int8_base}/qwen3_asr_audio_encoder.ncnn.bin"   "${target_dir}/qwen3_asr_audio_encoder.ncnn.bin"   550000000
  fetch_file "${int8_base}/qwen3_asr_text_embed.ncnn.param"    "${target_dir}/qwen3_asr_text_embed.ncnn.param"    100
  fetch_file "${int8_base}/qwen3_asr_text_embed.ncnn.bin"      "${target_dir}/qwen3_asr_text_embed.ncnn.bin"      580000000
  fetch_file "${int8_base}/qwen3_asr_lm_head.ncnn.param"       "${target_dir}/qwen3_asr_lm_head.ncnn.param"       100

  if [[ -f "${target_dir}/qwen3_asr_decoder.ncnn.bin" && -f "${target_dir}/qwen3_asr_decoder.ncnn.param" ]]; then
    local tail_ok
    tail_ok="$(python3 - "${target_dir}/qwen3_asr_decoder.ncnn.bin" <<'PY'
import os, sys
p = sys.argv[1]
if os.path.getsize(p) != 1497862144:
    print("0")
else:
    with open(p, "rb") as f:
        f.seek(-16, 2)
        print("1" if f.read(16).hex() == "0000174000001a400000184000000f40" else "0")
PY
)"
    if [[ "${tail_ok}" == "1" ]]; then
      echo "[ok] cached repaired ${target_dir}/qwen3_asr_decoder.ncnn.bin (1497862144 bytes)"
      return 0
    fi
  fi

  # Tencent/ncnn tools/modelwriter.h:692 signed-int32 ftell(bp) alignment overflow inserts a spurious 1-byte pad at offset 2164644448 (>2^31) in upstream ncnn_modelzoo/qwen3_asr_1.7b, corrupting upstream qwen3_asr_1.7b_int8/qwen3_asr_decoder.ncnn.bin from gemm_152 onward; quantize from clean BF16 locally.
  local bf16_param="${CACHE_DIR}/qwen3_asr_1.7b_bf16_decoder.ncnn.param.$$"
  local bf16_bin="${CACHE_DIR}/qwen3_asr_1.7b_bf16_decoder.ncnn.bin.$$"
  local quant_cpp="${CACHE_DIR}/vf_quant_wq801.$$.cpp"
  local quant_bin="${CACHE_DIR}/vf_quant_wq801.$$"
  local tmp_param="${target_dir}/qwen3_asr_decoder.ncnn.param.tmp.$$"
  local tmp_bin="${target_dir}/qwen3_asr_decoder.ncnn.bin.tmp.$$"
  trap 'rm -f "${bf16_param}" "${bf16_bin}" "${quant_cpp}" "${quant_bin}" "${tmp_param}" "${tmp_bin}"' RETURN

  fetch_file "${bf16_base}/qwen3_asr_decoder.ncnn.param" "${bf16_param}" 50000
  fetch_file "${bf16_base}/qwen3_asr_decoder.ncnn.bin"   "${bf16_bin}"   2700000000

  cat > "${quant_cpp}" <<'CPP'
#include "wq801_repair_quantizer.h"
#include <cstdio>
#include <string>

int main(int argc, char** argv) {
    if (argc < 5) return 2;
    std::string err;
    if (!voxflow_wq801::quantize_bf16_decoder_to_wq801_files(argv[1], argv[2], argv[3], argv[4], &err)) {
        std::fprintf(stderr, "[error] WQ801 quantizer failed: %s\n", err.c_str());
        return 1;
    }
    return 0;
}
CPP

  c++ -std=c++17 -O3 -I "${ROOT_DIR}/cpp/voxflow_ncnn_bridge/src" "${quant_cpp}" -o "${quant_bin}"
  echo "[quantize] repairing ${bf16_bin} -> ${target_dir}/qwen3_asr_decoder.ncnn.bin (WQ801 INT8)"
  "${quant_bin}" "${bf16_param}" "${bf16_bin}" "${tmp_param}" "${tmp_bin}"
  local actual_sha
  actual_sha="$(python3 -c 'import hashlib,sys; print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "${tmp_bin}")"
  if [[ "${actual_sha}" != "${expected_sha}" ]]; then
    echo "[error] repaired qwen3_asr_decoder.ncnn.bin sha256 mismatch (${actual_sha} != ${expected_sha})" >&2
    exit 1
  fi
  mv -f "${tmp_param}" "${target_dir}/qwen3_asr_decoder.ncnn.param"
  mv -f "${tmp_bin}" "${target_dir}/qwen3_asr_decoder.ncnn.bin"
  echo "[ok] verified repaired ${target_dir}/qwen3_asr_decoder.ncnn.bin (${expected_sha})"
}

fetch_extra_bundle() {
  case "$1" in
    streaming-zipformer-small)
      fetch_streaming_zipformer_bundle
      ;;
    qwen3-asr-0.6b-int8)
      fetch_qwen3_asr_bundle "qwen3_asr_0.6b_int8" "qwen3-asr-0.6b-int8" 300000000 300000000 450000000
      ;;
    qwen3-asr-1.7b-int8)
      fetch_qwen3_asr_1_7b_repaired_bundle
      ;;
    qwen3.5-2b-int8)
      fetch_qwen35_slm_bundle "qwen3.5_2b_int8" "qwen3.5-2b-int8" "qwen3.5_2b" 950000000 1350000000
      ;;
    qwen3.5-4b-int8)
      fetch_qwen35_slm_bundle "qwen3.5_4b_int8" "qwen3.5-4b-int8" "qwen3.5_4b" 1150000000 3500000000
      ;;
    qwen3-4b-ane)
      fetch_qwen3_4b_ane_bundle
      ;;
    all-extras)
      fetch_extra_bundle "streaming-zipformer-small"
      fetch_extra_bundle "qwen3-asr-0.6b-int8"
      fetch_extra_bundle "qwen3-asr-1.7b-int8"
      fetch_extra_bundle "qwen3.5-2b-int8"
      fetch_extra_bundle "qwen3.5-4b-int8"
      fetch_extra_bundle "qwen3-4b-ane"
      ;;
  esac
}

if [[ "${SDK_ONLY}" -eq 0 && "${#EXTRAS[@]}" -gt 0 ]]; then
  for extra_name in "${EXTRAS[@]}"; do
    fetch_extra_bundle "${extra_name}"
  done
  echo "[ok] extra model bundle(s) ready: ${EXTRAS[*]}"
  exit 0
fi

extract_archive_flat() {
  local archive="$1"
  local target_dir="$2"
  local sentinel="$3"
  local expected_sha="${4:-}"

  if [[ -f "${target_dir}/${sentinel}" && -s "${target_dir}/${sentinel}" ]]; then
    if [[ -z "${expected_sha}" ]]; then
      echo "[ok] unpacked ${target_dir} (${sentinel} present)"
      return 0
    fi
    local actual_sha
    actual_sha="$(python3 -c 'import hashlib,sys; print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "${target_dir}/${sentinel}")"
    if [[ "${actual_sha}" == "${expected_sha}" ]]; then
      echo "[ok] unpacked ${target_dir} (${sentinel} sha256 verified)"
      return 0
    fi
    echo "[upgrade] ${target_dir}/${sentinel} sha256 changed (${actual_sha:0:12} -> ${expected_sha:0:12}); refreshing ${target_dir}"
    rm -rf "${target_dir}"
  fi

  echo "[unpack] ${archive} -> ${target_dir}"
  python3 - "${archive}" "${target_dir}" <<'PY'
import os
import shutil
import sys
import tarfile
import tempfile
import zipfile

archive_path, target_dir = sys.argv[1], sys.argv[2]
parent_dir = os.path.dirname(os.path.abspath(target_dir))
tmp_extract = tempfile.mkdtemp(prefix=".unpack_", dir=parent_dir)

try:
    if archive_path.endswith(".zip"):
        with zipfile.ZipFile(archive_path, "r") as zf:
            zf.extractall(tmp_extract)
    elif archive_path.endswith((".tar.bz2", ".tbz2", ".tar.gz", ".tgz", ".tar")):
        with tarfile.open(archive_path, "r:*") as tf:
            tf.extractall(tmp_extract, filter="data")
    else:
        raise RuntimeError(f"Unsupported archive format: {archive_path}")

    entries = [e for e in os.listdir(tmp_extract) if not e.startswith(".")]
    src_root = tmp_extract
    if len(entries) == 1 and os.path.isdir(os.path.join(tmp_extract, entries[0])):
        src_root = os.path.join(tmp_extract, entries[0])

    os.makedirs(target_dir, exist_ok=True)
    for item in os.listdir(src_root):
        s = os.path.join(src_root, item)
        d = os.path.join(target_dir, item)
        if os.path.exists(d):
            if os.path.isdir(d) and not os.path.islink(d):
                shutil.rmtree(d)
            else:
                os.remove(d)
        shutil.move(s, d)
finally:
    shutil.rmtree(tmp_extract, ignore_errors=True)
PY

  if [[ ! -s "${target_dir}/${sentinel}" ]]; then
    echo "[error] expected sentinel ${target_dir}/${sentinel} missing after unpack" >&2
    exit 1
  fi
}

clone_shallow_idempotent() {
  local repo_url="$1"
  local target_dir="$2"
  local sentinel="$3"
  local branch="${4:-}"

  if [[ -f "${target_dir}/${sentinel}" ]]; then
    echo "[ok] git clone present at ${target_dir}"
    return 0
  fi

  rm -rf "${target_dir}"
  if [[ -n "${branch}" ]]; then
    echo "[clone] ${repo_url} (${branch}) -> ${target_dir}"
    git clone --depth 1 --branch "${branch}" "${repo_url}" "${target_dir}"
  else
    echo "[clone] ${repo_url} -> ${target_dir}"
    git clone --depth 1 "${repo_url}" "${target_dir}"
  fi

  if [[ ! -f "${target_dir}/${sentinel}" ]]; then
    echo "[error] expected sentinel ${target_dir}/${sentinel} missing after clone" >&2
    exit 1
  fi
}

HOST_OS="$(uname -s)"
if [[ "${HOST_OS}" != "Darwin" ]]; then
  NCNN_SDK_URL="https://github.com/Tencent/ncnn/releases/download/20261020/ncnn-20261020-ubuntu-2404.zip"
  NCNN_SDK_ZIP="${CACHE_DIR}/ncnn-20261020-ubuntu-2404.zip"
  fetch_file "${NCNN_SDK_URL}" "${NCNN_SDK_ZIP}" 50000000
  extract_archive_flat "${NCNN_SDK_ZIP}" "${THIRD_PARTY_DIR}/ncnn-ubuntu-2404" "lib/libncnn.a"
fi

clone_shallow_idempotent \
  "https://github.com/Tencent/ncnn.git" \
  "${THIRD_PARTY_DIR}/ncnn-src" \
  "CMakeLists.txt" \
  "20261020"

if [[ "${HOST_OS}" != "Darwin" && -d "${THIRD_PARTY_DIR}/ncnn-src/.git" && -f "${THIRD_PARTY_DIR}/ncnn-src/.gitmodules" && ! -f "${THIRD_PARTY_DIR}/ncnn-src/glslang/CMakeLists.txt" ]]; then
  echo "[submodule] initializing glslang in third_party/ncnn-src for Vulkan shader compilation"
  git -C "${THIRD_PARTY_DIR}/ncnn-src" submodule update --init --depth 1 glslang
fi

clone_shallow_idempotent \
  "https://github.com/k2-fsa/sherpa-ncnn.git" \
  "${THIRD_PARTY_DIR}/sherpa-ncnn-src" \
  "CMakeLists.txt"

KNF_URL="https://github.com/csukuangfj/kaldi-native-fbank/archive/refs/tags/v1.22.3.tar.gz"
KNF_TAR="${CACHE_DIR}/kaldi-native-fbank-1.22.3.tar.gz"
fetch_file "${KNF_URL}" "${KNF_TAR}" 50000
extract_archive_flat "${KNF_TAR}" "${THIRD_PARTY_DIR}/kaldi-native-fbank-src" "CMakeLists.txt"

if [[ "${SDK_ONLY}" -eq 1 ]]; then
  echo "[ok] third-party C++ SDK sources ready (--sdk-only)"
  exit 0
fi

SILERO_URL="https://github.com/k2-fsa/sherpa-ncnn/releases/download/models/sherpa-ncnn-silero-vad.tar.bz2"
SILERO_TAR="${CACHE_DIR}/sherpa-ncnn-silero-vad.tar.bz2"
fetch_file "${SILERO_URL}" "${SILERO_TAR}" 100000
extract_archive_flat "${SILERO_TAR}" "${MODELS_DIR}/silero-vad" "silero.ncnn.bin"

SENSEVOICE_URL="https://github.com/k2-fsa/sherpa-ncnn/releases/download/asr-models/sherpa-ncnn-sense-voice-zh-en-ja-ko-yue-int8-2024-07-17.tar.bz2"
SENSEVOICE_TAR="${CACHE_DIR}/sherpa-ncnn-sense-voice-zh-en-ja-ko-yue-int8-2024-07-17.tar.bz2"
fetch_file "${SENSEVOICE_URL}" "${SENSEVOICE_TAR}" 150000000
extract_archive_flat "${SENSEVOICE_TAR}" "${MODELS_DIR}/sense-voice-int8" "model.ncnn.bin" "e3f4f1059cfb94785cea3cff45a5119d02505ed0159ec23232c0be77de9023d0"

WAV_DIR="${MODELS_DIR}/test-wavs"
fetch_file "https://github.com/k2-fsa/sherpa-ncnn/releases/download/models/lei-jun-test.wav" "${WAV_DIR}/lei-jun-test.wav" 1000000
fetch_file "https://github.com/k2-fsa/sherpa-ncnn/releases/download/models/Obama.wav"        "${WAV_DIR}/Obama.wav"        1000000

QWEN3_BASE="${VOXFLOW_QWEN3_NCNN_BASE:-https://mirrors.sdu.edu.cn/ncnn_modelzoo/qwen3_0.6b_int8}"
QWEN3_DIR="${MODELS_DIR}/qwen3-0.6b-int8"
fetch_file "${QWEN3_BASE}/model.json"                    "${QWEN3_DIR}/model.json"                    1000
fetch_file "${QWEN3_BASE}/vocab.txt"                     "${QWEN3_DIR}/vocab.txt"                     1400000
fetch_file "${QWEN3_BASE}/merges.txt"                    "${QWEN3_DIR}/merges.txt"                    1500000
fetch_file "${QWEN3_BASE}/qwen3_embed_token.ncnn.param"  "${QWEN3_DIR}/qwen3_embed_token.ncnn.param"  100
fetch_file "${QWEN3_BASE}/qwen3_embed_token.ncnn.bin"    "${QWEN3_DIR}/qwen3_embed_token.ncnn.bin"    300000000
fetch_file "${QWEN3_BASE}/qwen3_proj_out.ncnn.param"     "${QWEN3_DIR}/qwen3_proj_out.ncnn.param"     100
fetch_file "${QWEN3_BASE}/qwen3_decoder.ncnn.param"      "${QWEN3_DIR}/qwen3_decoder.ncnn.param"      50000
fetch_file "${QWEN3_BASE}/qwen3_decoder.ncnn.bin"        "${QWEN3_DIR}/qwen3_decoder.ncnn.bin"        450000000

python3 - "${ROOT_DIR}" <<'PY'
import hashlib
import json
import os
import sys

root_dir = sys.argv[1]
models_dir = os.path.join(root_dir, "models")
cache_dir = os.path.join(root_dir, "third_party", "cache")

sources = {
    "silero-vad": "https://github.com/k2-fsa/sherpa-ncnn/releases/download/models/sherpa-ncnn-silero-vad.tar.bz2",
    "sense-voice-int8": "https://github.com/k2-fsa/sherpa-ncnn/releases/download/asr-models/sherpa-ncnn-sense-voice-zh-en-ja-ko-yue-int8-2024-07-17.tar.bz2",
    "streaming-zipformer-small": "https://huggingface.co/csukuangfj/sherpa-ncnn-streaming-zipformer-small-bilingual-zh-en-2023-02-16",
    "qwen3-0.6b-int8": "https://mirrors.sdu.edu.cn/ncnn_modelzoo/qwen3_0.6b_int8",
    "qwen3-asr-0.6b-int8": "https://mirrors.sdu.edu.cn/ncnn_modelzoo/qwen3_asr_0.6b_int8",
    "qwen3-asr-1.7b-int8": "https://mirrors.sdu.edu.cn/ncnn_modelzoo/qwen3_asr_1.7b_int8",
    "qwen3.5-2b-int8": "https://mirrors.sdu.edu.cn/ncnn_modelzoo/qwen3.5_2b_int8",
    "qwen3.5-4b-int8": "https://mirrors.sdu.edu.cn/ncnn_modelzoo/qwen3.5_4b_int8",
    "test-wavs/lei-jun-test.wav": "https://github.com/k2-fsa/sherpa-ncnn/releases/download/models/lei-jun-test.wav",
    "test-wavs/Obama.wav": "https://github.com/k2-fsa/sherpa-ncnn/releases/download/models/Obama.wav",
}

def sha256_file(path: str) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while chunk := f.read(1024 * 1024):
            h.update(chunk)
    return h.hexdigest()

def validate_model_file(path: str, rel: str) -> int:
    size = os.path.getsize(path)
    if size <= 0:
        raise RuntimeError(f"Empty model file: {rel}")
    if rel.endswith(".ncnn.param"):
        with open(path, "r", encoding="utf-8") as f:
            magic = f.readline().strip()
        if magic != "7767517":
            raise RuntimeError(f"Invalid ncnn param magic in {rel}: {magic!r}")
    elif rel.endswith(".wav"):
        with open(path, "rb") as f:
            hdr = f.read(12)
        if len(hdr) < 12 or hdr[:4] != b"RIFF" or hdr[8:12] != b"WAVE":
            raise RuntimeError(f"Invalid WAV RIFF/WAVE header in {rel}")
    elif rel.endswith("tokens.txt"):
        with open(path, "r", encoding="utf-8") as f:
            lines = [ln for ln in f if ln.strip()]
        if len(lines) < 100:
            raise RuntimeError(f"Unexpectedly short tokens.txt in {rel}: {len(lines)} lines")
    return size

required_files = [
    "silero-vad/silero.ncnn.param",
    "silero-vad/silero.ncnn.bin",
    "sense-voice-int8/model.ncnn.param",
    "sense-voice-int8/model.ncnn.bin",
    "sense-voice-int8/tokens.txt",
    "qwen3-0.6b-int8/model.json",
    "qwen3-0.6b-int8/vocab.txt",
    "qwen3-0.6b-int8/merges.txt",
    "qwen3-0.6b-int8/qwen3_embed_token.ncnn.param",
    "qwen3-0.6b-int8/qwen3_embed_token.ncnn.bin",
    "qwen3-0.6b-int8/qwen3_proj_out.ncnn.param",
    "qwen3-0.6b-int8/qwen3_decoder.ncnn.param",
    "qwen3-0.6b-int8/qwen3_decoder.ncnn.bin",
    "test-wavs/lei-jun-test.wav",
    "test-wavs/Obama.wav",
]

for req in required_files:
    full = os.path.join(models_dir, req)
    if not os.path.isfile(full):
        raise RuntimeError(f"Missing required model file: {req}")

base_bundles = {"silero-vad", "sense-voice-int8", "qwen3-0.6b-int8", "test-wavs"}
entries = []
for dirpath, dirnames, filenames in os.walk(models_dir):
    if os.path.abspath(dirpath) == os.path.abspath(models_dir):
        dirnames[:] = sorted(d for d in dirnames if d in base_bundles)
    else:
        dirnames[:] = sorted(dirnames)
    for fname in sorted(filenames):
        if fname.startswith("MANIFEST.json"):
            continue
        full = os.path.join(dirpath, fname)
        rel = os.path.relpath(full, models_dir).replace(os.sep, "/")
        size = validate_model_file(full, rel)
        digest = sha256_file(full)
        bundle = rel.split("/")[0]
        source_url = sources.get(rel) or sources.get(bundle, "")
        entries.append({
            "path": f"models/{rel}",
            "bundle": bundle,
            "size_bytes": size,
            "sha256": digest,
            "source_url": source_url,
        })

sdk_archives = []
for archive_name, url in sorted([
    ("kaldi-native-fbank-1.22.3.tar.gz", "https://github.com/csukuangfj/kaldi-native-fbank/archive/refs/tags/v1.22.3.tar.gz"),
    ("ncnn-20261020-ubuntu-2404.zip", "https://github.com/Tencent/ncnn/releases/download/20261020/ncnn-20261020-ubuntu-2404.zip"),
    ("sherpa-ncnn-silero-vad.tar.bz2", sources["silero-vad"]),
    ("sherpa-ncnn-sense-voice-zh-en-ja-ko-yue-int8-2024-07-17.tar.bz2", sources["sense-voice-int8"]),
]):
    archive_full = os.path.join(cache_dir, archive_name)
    if os.path.isfile(archive_full):
        sdk_archives.append({
            "archive": f"third_party/cache/{archive_name}",
            "size_bytes": os.path.getsize(archive_full),
            "sha256": sha256_file(archive_full),
            "source_url": url,
        })

manifest = {
    "schema_version": 1,
    "ncnn_release": "20261020",
    "archives": sdk_archives,
    "files": entries,
}

manifest_path = os.path.join(models_dir, "MANIFEST.json")
tmp_manifest = f"{manifest_path}.tmp.{os.getpid()}"
with open(tmp_manifest, "w", encoding="utf-8") as f:
    json.dump(manifest, f, indent=2)
    f.write("\n")
os.replace(tmp_manifest, manifest_path)
print(f"[ok] verified {len(entries)} model files and wrote {manifest_path}")
PY
