#![forbid(unsafe_code)]

//! End-to-end `benchmark-checklist` verification harness wiring the complete VoxFlow stack
//! (`voxflow-hw` -> `voxflow-audio` -> `voxflow-asr` -> `voxflow-ctx` -> `voxflow-dict` ->
//! `voxflow-polish` -> `voxflow-core`).

pub mod e2e_audio;
pub mod eval25;
pub mod eval_cmd;
pub mod hw_probe;
pub mod pareto;
pub mod render;
pub mod stats;
pub mod stress;

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

use serde::Serialize;
use voxflow_types::{VoxError, VoxResult};

pub use e2e_audio::{
    run_e2e_audio, ClipE2eBenchmark, ColdStartupBenchmark, E2eAudioReport, VoxtHeadToHeadSummary,
};
pub use eval25::{run_eval_25, Eval25Report, EvalCaseBenchmark};
pub use eval_cmd::{
    build_chart_from_utterance_report, discover_installed_local_asr_targets,
    discover_installed_local_polish_targets, emit_chart_artifacts, parse_slice_specs,
    render_corpus_eval_report, render_hf_upload_receipt, render_hydrate_corpus_report,
    render_utterance_eval_report, resolve_asr_targets, resolve_default_corpus_dir,
    resolve_polish_targets,
};
pub use hw_probe::{run_hw_probe, HwProbeReport, LavapipeTrapProof, ModelFileAudit};
pub use pareto::{
    render_pareto_bench, run_pareto_bench, ParetoAsrVertexResult, ParetoBenchReport,
    ParetoSlmVertexResult,
};
pub use render::{
    render_e2e_audio, render_eval_25, render_full_suite, render_hw_probe, render_statechart_stress,
    BenchSuiteReport,
};
pub use stats::{
    sha256_file, sha256_hex, CpuTickSnapshot, HostMicroarchAudit, LatencyStats, PhysicalLimitAudit,
    ProcessMemorySnapshot, Sha256Hasher,
};
pub use stress::{run_statechart_stress, StatechartStressReport, StressEventMix};

/// Runs all 4 benchmark suite sections (`hw-probe`, `eval-25`, `e2e-audio`, `statechart-stress`) in order.
pub fn run_full_suite(
    eval_iters: usize,
    audio_iters: usize,
    stress_events: usize,
    stress_trials: usize,
    extra_wav_dir: Option<&Path>,
) -> VoxResult<BenchSuiteReport> {
    let hw_probe = run_hw_probe(9)?;
    let eval_25 = run_eval_25(eval_iters)?;
    let e2e_audio = run_e2e_audio(audio_iters, extra_wav_dir)?;
    let statechart_stress = run_statechart_stress(stress_events, stress_trials)?;

    Ok(BenchSuiteReport {
        hw_probe,
        eval_25,
        e2e_audio,
        statechart_stress,
    })
}

/// Atomically writes `value` as pretty-printed JSON to `target_path` via a sibling temp file and rename.
pub fn write_json_atomic<T: Serialize>(value: &T, target_path: &Path) -> VoxResult<()> {
    if let Some(parent) = target_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| VoxError::InvalidValue {
                field: "json_out",
                reason: format!("failed creating output directory '{}': {err}", parent.display()),
            })?;
        }
    }
    let mut payload = serde_json::to_vec_pretty(value).map_err(|err| VoxError::InvalidValue {
        field: "json_out",
        reason: format!("failed serializing benchmark JSON: {err}"),
    })?;
    payload.push(b'\n');

    let file_name = target_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("bench.json");
    let tmp_path = target_path.with_file_name(format!(".{file_name}.tmp.{}", std::process::id()));
    {
        let mut f = File::create(&tmp_path).map_err(|err| VoxError::InvalidValue {
            field: "json_out",
            reason: format!("failed creating temp JSON '{}': {err}", tmp_path.display()),
        })?;
        f.write_all(&payload)
            .and_then(|()| f.sync_all())
            .map_err(|err| VoxError::InvalidValue {
                field: "json_out",
                reason: format!("failed syncing temp JSON '{}': {err}", tmp_path.display()),
            })?;
    }
    fs::rename(&tmp_path, target_path).map_err(|err| VoxError::InvalidValue {
        field: "json_out",
        reason: format!(
            "failed atomic rename '{}' -> '{}': {err}",
            tmp_path.display(),
            target_path.display()
        ),
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use voxflow_hw::{ComputeBackend, HardwareTier};

    static BENCH_TEST_SERIAL_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn fips_sha256_matches_nist_vectors_and_latency_stats_order_correctly() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );

        let stats = LatencyStats::from_nanos(&[
            50_000_000, 10_000_000, 30_000_000, 20_000_000, 40_000_000,
        ]);
        assert_eq!(stats.run_count, 5);
        assert!((stats.median_ms - 30.0).abs() < 1e-6);
        assert!((stats.min_ms - 10.0).abs() < 1e-6);
        assert!((stats.max_ms - 50.0).abs() < 1e-6);
    }

    #[test]
    fn hw_probe_verifies_host_tier_lavapipe_rejection_and_model_checksums() {
        let _guard = BENCH_TEST_SERIAL_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let report = run_hw_probe(5).expect("hw-probe must succeed");
        assert!(report.lavapipe_trap_proof.production_rejected_software_vulkan);
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            assert_eq!(report.production_profile.tier, HardwareTier::S1AppleMacAne);
            assert_eq!(report.production_profile.backend, ComputeBackend::CoreMlAne);
        }
        assert!(report.model_files.len() >= 12);
        assert!(report.total_model_bytes > 250_000_000);
        let rendered = render_hw_probe(&report);
        assert!(rendered.contains("Lavapipe Trap Rejection Proof"));
    }

    #[test]
    fn eval_25_passes_interleaved_runs_with_zero_errors_under_budget() {
        let _guard = BENCH_TEST_SERIAL_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let report = run_eval_25(5).expect("eval-25 must succeed");
        assert_eq!(report.case_count, 25);
        assert_eq!(report.total_timed_runs, 125);
        assert!(report.exact_matches >= 23);
        assert_eq!(report.semantic_matches, 25);
        assert_eq!(report.error_count, 0);
        assert!(report.within_budget);
        assert!(report.consumed_output_bytes > 2_000);
    }

    #[test]
    fn statechart_stress_verifies_10000_events_with_zero_invariant_violations() {
        let _guard = BENCH_TEST_SERIAL_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let report = run_statechart_stress(10_000, 5).expect("statechart-stress must succeed");
        assert_eq!(report.invariant_violations, 0);
        assert_eq!(report.total_orchestrator_events_verified, 50_000);
        assert_eq!(report.total_formal_shell_steps_verified, 50_000);
        assert!(
            report.max_single_step_us < 5_000.0,
            "expected max unpreempted step < 5000 us, got {:.2} us",
            report.max_single_step_us
        );
    }

    #[test]
    fn e2e_audio_executes_real_multilingual_pipeline_with_zero_errors() {
        let _guard = BENCH_TEST_SERIAL_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let report = run_e2e_audio(5, None).expect("e2e-audio must succeed");
        assert_eq!(report.total_errors, 0);
        assert!(report.silence_hallucination_rejected);
        if cfg!(target_os = "linux") {
            assert!(report.peak_memory.vm_hwm_mib > 50.0);
        }
        assert!(report.peak_memory.vm_hwm_mib < 1_200.0);
        for clip in &report.clips {
            assert!(clip.physical_limit_audit.within_physical_limits);
            if clip.is_silence_guard_clip {
                assert!(clip.committed_polished_text.is_empty());
            } else {
                assert!(!clip.committed_polished_text.is_empty());
            }
        }
    }
}
