#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-${REPO_ROOT}/target}"
OUT_JSON="${VOXFLOW_BENCH_JSON:-${CARGO_TARGET_DIR}/bench-vm-report.json}"
PROFILE_LOG="${CARGO_TARGET_DIR}/untimed-profile.json"

mkdir -p "${CARGO_TARGET_DIR}"

RUSTFLAGS="-D warnings" cargo build \
    --manifest-path "${REPO_ROOT}/Cargo.toml" \
    -p voxflow-bench \
    --release

BENCH_BIN="${CARGO_TARGET_DIR}/release/voxflow-bench"

printf '=== GATE 1: SEPARATE UN-TIMED PROFILER PASS ===\n'
PARANOID="$(cat /proc/sys/kernel/perf_event_paranoid 2>/dev/null || printf '99')"
if command -v perf >/dev/null 2>&1 && [[ "${PARANOID}" -le 1 ]]; then
    perf stat -e cycles,instructions,cache-references,cache-misses \
        "${BENCH_BIN}" e2e-audio --audio-iters 5 >/dev/null
else
    python3 - "${BENCH_BIN}" "${PROFILE_LOG}" <<'PY'
import json
import os
import resource
import subprocess
import sys
import time

bench_bin, out_log = sys.argv[1], sys.argv[2]
t0 = time.perf_counter()
proc = subprocess.run(
    [bench_bin, "e2e-audio", "--audio-iters", "5", "--json"],
    stdout=subprocess.PIPE,
    stderr=subprocess.PIPE,
    text=True,
)
if proc.returncode != 0:
    sys.stderr.write(proc.stderr)
    sys.exit(proc.returncode)
wall_s = time.perf_counter() - t0
ru = resource.getrusage(resource.RUSAGE_CHILDREN)
summary = {
    "profiler": "linux_rusage_and_procfs",
    "perf_event_paranoid": int(open("/proc/sys/kernel/perf_event_paranoid").read().strip())
    if os.path.exists("/proc/sys/kernel/perf_event_paranoid")
    else None,
    "wall_seconds": round(wall_s, 4),
    "user_cpu_seconds": round(ru.ru_utime, 4),
    "sys_cpu_seconds": round(ru.ru_stime, 4),
    "effective_core_parallelism": round((ru.ru_utime + ru.ru_stime) / max(wall_s, 1e-6), 3),
    "max_rss_kb": ru.ru_maxrss,
    "max_rss_mib": round(ru.ru_maxrss / 1024.0, 2),
    "minor_page_faults": ru.ru_minflt,
    "major_page_faults": ru.ru_majflt,
    "voluntary_context_switches": ru.ru_nvcsw,
    "involuntary_context_switches": ru.ru_nivcsw,
}
tmp = f"{out_log}.tmp.{os.getpid()}"
with open(tmp, "w", encoding="utf-8") as f:
    json.dump(summary, f, indent=2)
    f.write("\n")
os.replace(tmp, out_log)
print(
    f"Untimed rusage profile: wall={summary['wall_seconds']}s "
    f"user={summary['user_cpu_seconds']}s sys={summary['sys_cpu_seconds']}s "
    f"parallelism={summary['effective_core_parallelism']}x "
    f"max_rss={summary['max_rss_mib']}MiB maj_faults={summary['major_page_faults']} "
    f"min_faults={summary['minor_page_faults']}"
)
PY
fi

printf '\n=== AUTHORITATIVE TIMED BENCHMARK SUITE ===\n'
"${BENCH_BIN}" all \
    --eval-iters 25 \
    --audio-iters 9 \
    --stress-events 10000 \
    --stress-trials 9 \
    --json-out "${OUT_JSON}"

python3 - "${OUT_JSON}" <<'PY'
import json
import sys

report_path = sys.argv[1]
with open(report_path, "r", encoding="utf-8") as f:
    rep = json.load(f)

hw = rep["hw_probe"]
ev = rep["eval_25"]
au = rep["e2e_audio"]
st = rep["statechart_stress"]

assert hw["lavapipe_trap_proof"]["production_rejected_software_vulkan"] is True
assert ev["exact_matches"] == 25 and ev["semantic_matches"] == 25 and ev["error_count"] == 0
assert ev["within_budget"] is True
assert au["total_errors"] == 0 and au["silence_hallucination_rejected"] is True
assert st["invariant_violations"] == 0

for clip in au["clips"]:
    assert clip["physical_limit_audit"]["within_physical_limits"] is True, clip["clip_id"]
    if clip["is_silence_guard_clip"]:
        assert clip["committed_polished_text"] == ""
    else:
        assert len(clip["committed_polished_text"].strip()) > 0
        assert clip["consumed_transcript_bytes"] > 0

print("\n=== ALL 7 BENCHMARK-CHECKLIST GATES VERIFIED ===")
print(f"Report JSON : {report_path}")
print(f"Cold Startup: {au['cold_startup']['full_orchestrator_cold_load_ms']:.2f} ms")
print(f"Peak VmHWM  : {au['peak_memory']['vm_hwm_mib']:.2f} MiB ({au['peak_memory']['vm_hwm_kb']} kB)")
print(f"VF-EVAL-25  : {ev['exact_matches']}/{ev['case_count']} exact ({ev['total_timed_runs']} runs), median={ev['aggregate_latency']['median_ms']:.3f} ms, P95={ev['aggregate_latency']['p95_ms']:.3f} ms")
print(f"E2E Short   : {au['short_utterance_stop_to_commit_median_ms']:.2f} ms Stop-to-Commit (2.69 s clip)")
print(f"E2E 5s Med  : {au['median_5s_stop_to_commit_ms']:.2f} ms Stop-to-Commit (~5.0 s clips)")
print(f"Stress 10k  : {st['invariant_violations']} violations across {st['total_orchestrator_events_verified']} orchestrator + {st['total_formal_shell_steps_verified']} formal shell events ({st['orchestrator_events_per_sec_median']:.0f} events/s)")
PY
