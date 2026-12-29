#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CACHE_DIR="${ROOT_DIR}/third_party/cache"
THIRD_PARTY_DIR="${ROOT_DIR}/third_party"
MODELS_DIR="${ROOT_DIR}/models"

mkdir -p \
  "${CACHE_DIR}" \
  "${THIRD_PARTY_DIR}" \
  "${MODELS_DIR}/silero-vad" \
  "${MODELS_DIR}/sense-voice-int8" \
  "${MODELS_DIR}/streaming-zipformer-small" \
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
  curl -fL --retry 4 --retry-delay 2 --connect-timeout 20 -o "${tmp}" "${url}"
  local downloaded_size
  downloaded_size="$(file_size_bytes "${tmp}")"
  if (( downloaded_size < min_bytes )); then
    rm -f "${tmp}"
    echo "[error] ${dest} too small (${downloaded_size} < ${min_bytes} bytes)" >&2
    exit 1
  fi
  mv -f "${tmp}" "${dest}"
}

extract_archive_flat() {
  local archive="$1"
  local target_dir="$2"
  local sentinel="$3"

  if [[ -f "${target_dir}/${sentinel}" && -s "${target_dir}/${sentinel}" ]]; then
    echo "[ok] unpacked ${target_dir} (${sentinel} present)"
    return 0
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

SILERO_URL="https://github.com/k2-fsa/sherpa-ncnn/releases/download/models/sherpa-ncnn-silero-vad.tar.bz2"
SILERO_TAR="${CACHE_DIR}/sherpa-ncnn-silero-vad.tar.bz2"
fetch_file "${SILERO_URL}" "${SILERO_TAR}" 100000
extract_archive_flat "${SILERO_TAR}" "${MODELS_DIR}/silero-vad" "silero.ncnn.bin"

SENSEVOICE_URL="https://github.com/k2-fsa/sherpa-ncnn/releases/download/asr-models/sherpa-ncnn-sense-voice-zh-en-ja-ko-yue-int8-2025-09-09.tar.bz2"
SENSEVOICE_TAR="${CACHE_DIR}/sherpa-ncnn-sense-voice-zh-en-ja-ko-yue-int8-2025-09-09.tar.bz2"
fetch_file "${SENSEVOICE_URL}" "${SENSEVOICE_TAR}" 150000000
extract_archive_flat "${SENSEVOICE_TAR}" "${MODELS_DIR}/sense-voice-int8" "model.ncnn.bin"

ZIPFORMER_BASE="https://huggingface.co/csukuangfj/sherpa-ncnn-streaming-zipformer-small-bilingual-zh-en-2023-02-16/resolve/main"
ZIPFORMER_DIR="${MODELS_DIR}/streaming-zipformer-small"
fetch_file "${ZIPFORMER_BASE}/encoder_jit_trace-pnnx.ncnn.param" "${ZIPFORMER_DIR}/encoder_jit_trace-pnnx.ncnn.param" 10000
fetch_file "${ZIPFORMER_BASE}/encoder_jit_trace-pnnx.ncnn.bin"   "${ZIPFORMER_DIR}/encoder_jit_trace-pnnx.ncnn.bin"   20000000
fetch_file "${ZIPFORMER_BASE}/decoder_jit_trace-pnnx.ncnn.param" "${ZIPFORMER_DIR}/decoder_jit_trace-pnnx.ncnn.param" 100
fetch_file "${ZIPFORMER_BASE}/decoder_jit_trace-pnnx.ncnn.bin"   "${ZIPFORMER_DIR}/decoder_jit_trace-pnnx.ncnn.bin"   100000
fetch_file "${ZIPFORMER_BASE}/joiner_jit_trace-pnnx.ncnn.param"  "${ZIPFORMER_DIR}/joiner_jit_trace-pnnx.ncnn.param"  100
fetch_file "${ZIPFORMER_BASE}/joiner_jit_trace-pnnx.ncnn.bin"    "${ZIPFORMER_DIR}/joiner_jit_trace-pnnx.ncnn.bin"    100000
fetch_file "${ZIPFORMER_BASE}/tokens.txt"                        "${ZIPFORMER_DIR}/tokens.txt"                        10000

WAV_DIR="${MODELS_DIR}/test-wavs"
fetch_file "https://github.com/k2-fsa/sherpa-ncnn/releases/download/models/lei-jun-test.wav" "${WAV_DIR}/lei-jun-test.wav" 1000000
fetch_file "https://github.com/k2-fsa/sherpa-ncnn/releases/download/models/Obama.wav"        "${WAV_DIR}/Obama.wav"        1000000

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
    "sense-voice-int8": "https://github.com/k2-fsa/sherpa-ncnn/releases/download/asr-models/sherpa-ncnn-sense-voice-zh-en-ja-ko-yue-int8-2025-09-09.tar.bz2",
    "streaming-zipformer-small": "https://huggingface.co/csukuangfj/sherpa-ncnn-streaming-zipformer-small-bilingual-zh-en-2023-02-16",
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
    "streaming-zipformer-small/encoder_jit_trace-pnnx.ncnn.param",
    "streaming-zipformer-small/encoder_jit_trace-pnnx.ncnn.bin",
    "streaming-zipformer-small/decoder_jit_trace-pnnx.ncnn.param",
    "streaming-zipformer-small/decoder_jit_trace-pnnx.ncnn.bin",
    "streaming-zipformer-small/joiner_jit_trace-pnnx.ncnn.param",
    "streaming-zipformer-small/joiner_jit_trace-pnnx.ncnn.bin",
    "streaming-zipformer-small/tokens.txt",
    "test-wavs/lei-jun-test.wav",
    "test-wavs/Obama.wav",
]

for req in required_files:
    full = os.path.join(models_dir, req)
    if not os.path.isfile(full):
        raise RuntimeError(f"Missing required model file: {req}")

entries = []
for dirpath, dirnames, filenames in os.walk(models_dir):
    dirnames[:] = sorted(d for d in dirnames if d != "coreml-ane")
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
    ("sherpa-ncnn-sense-voice-zh-en-ja-ko-yue-int8-2025-09-09.tar.bz2", sources["sense-voice-int8"]),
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
