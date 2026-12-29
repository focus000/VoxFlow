use core::fmt::Write;

use serde::{Deserialize, Serialize};

use crate::e2e_audio::E2eAudioReport;
use crate::eval25::Eval25Report;
use crate::hw_probe::HwProbeReport;
use crate::stress::StatechartStressReport;

/// Combined report emitted when running `voxflow-bench all`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchSuiteReport {
    pub hw_probe: HwProbeReport,
    pub eval_25: Eval25Report,
    pub e2e_audio: E2eAudioReport,
    pub statechart_stress: StatechartStressReport,
}

/// Renders [`HwProbeReport`] as a human-readable engineering table.
pub fn render_hw_probe(report: &HwProbeReport) -> String {
    let mut out = String::with_capacity(4_096);
    let _ = writeln!(out, "=== [1/4] VOXFLOW HARDWARE AUTO-PROBE (hw-probe) ===");
    let _ = writeln!(
        out,
        "CPU Brand          : {}",
        report.capabilities.cpu_brand
    );
    let _ = writeln!(
        out,
        "OS / Arch          : {:?} / {:?}",
        report.capabilities.os, report.capabilities.arch
    );
    let _ = writeln!(
        out,
        "Cores / Frequency  : {} physical ({} logical) @ {:.1} MHz",
        report.capabilities.physical_big_cores,
        report.capabilities.logical_cores,
        report.microarch.cpu_mhz
    );
    let _ = writeln!(
        out,
        "Cache Hierarchy    : L1d={} | L2={} | L3={} ({} KiB)",
        report.microarch.l1d_cache,
        report.microarch.l2_cache,
        report.microarch.l3_cache,
        report.microarch.l3_cache_kib
    );
    let _ = writeln!(
        out,
        "System Memory      : {} MB total ({} MB available)",
        report.capabilities.total_ram_mb, report.capabilities.available_ram_mb
    );
    let s = &report.capabilities.simd;
    let _ = writeln!(
        out,
        "Verified SIMD ISA  : sse4_2={} avx2={} fma={} f16c={} avx_vnni={} avx512f={} avx512_vnni={} avx512_bf16={} avx512_fp16={}",
        s.sse4_2, s.avx2, s.fma, s.f16c, s.avx_vnni, s.avx512f, s.avx512_vnni, s.avx512_bf16, s.avx512_fp16
    );
    let _ = writeln!(
        out,
        "Probe Latency (N={}): median={:.3} ms | P95={:.3} ms | range={:.3}..{:.3} ms",
        report.probe_latency.run_count,
        report.probe_latency.median_ms,
        report.probe_latency.p95_ms,
        report.probe_latency.min_ms,
        report.probe_latency.max_ms
    );
    let _ = writeln!(
        out,
        "Selected Profile   : tier={:?} | backend={:?} | stream_threads={} | batch_threads={} | int8={} | mmap={}",
        report.production_profile.tier,
        report.production_profile.backend,
        report.production_profile.streaming_threads,
        report.production_profile.batch_threads,
        report.production_profile.use_int8_inference,
        report.production_profile.use_mapped_model_loading
    );

    let _ = writeln!(out, "\nVulkan ICD Audit & Lavapipe Trap Rejection Proof:");
    if report.capabilities.vulkan_devices.is_empty() {
        let _ = writeln!(out, "  (0 Vulkan ICDs enumerated)");
    } else {
        for g in &report.capabilities.vulkan_devices {
            let _ = writeln!(
                out,
                "  gpu[{}] name='{}' vendor={:#06x} type={:?} score={} vram={}MB fp16_pack={} int8_pack={} coop_mat={}",
                g.device_index,
                g.device_name,
                g.vendor_id,
                g.device_type,
                g.rough_score,
                g.vram_mb,
                g.fp16_packed,
                g.int8_packed,
                g.cooperative_matrix
            );
        }
    }
    let lp = &report.lavapipe_trap_proof;
    let _ = writeln!(
        out,
        "  software_vulkan_detected={} | production_rejected={} | prod_backend={:?} | ci_override_backend={:?}",
        lp.software_vulkan_detected,
        lp.production_rejected_software_vulkan,
        lp.production_selected_backend,
        lp.ci_override_selected_backend
    );

    let _ = writeln!(
        out,
        "\nDiscovered Model Bundle ({}, {:.2} MiB total):",
        report.models_root,
        (report.total_model_bytes as f64) / (1024.0 * 1024.0)
    );
    let _ = writeln!(
        out,
        "  {:<26} {:>12}  {:<16}  PATH",
        "ROLE", "BYTES", "SHA256[:16]"
    );
    for mf in &report.model_files {
        let short_sha = &mf.sha256[..16.min(mf.sha256.len())];
        let _ = writeln!(
            out,
            "  {:<26} {:>12}  {:<16}  {}",
            mf.role, mf.size_bytes, short_sha, mf.path
        );
    }
    out
}

/// Renders [`Eval25Report`] as a human-readable engineering table.
pub fn render_eval_25(report: &Eval25Report) -> String {
    let mut out = String::with_capacity(6_144);
    let _ = writeln!(
        out,
        "=== [2/4] VF-EVAL-25 TYPELESS & VOXT PARITY SUITE (eval-25) ==="
    );
    let _ = writeln!(
        out,
        "Suite              : {} ({} cases x N={} warm interleaved = {} runs)",
        report.suite_name, report.case_count, report.warm_iterations, report.total_timed_runs
    );
    let _ = writeln!(
        out,
        "Accuracy & Errors  : {}/{} exact match | {}/{} semantic match | {} errors",
        report.exact_matches,
        report.case_count,
        report.semantic_matches,
        report.case_count,
        report.error_count
    );
    let _ = writeln!(
        out,
        "Aggregate Latency  : median={:.3} ms | P95={:.3} ms | min={:.3} ms | max={:.3} ms | mean={:.3} ms (budget P50<={}ms, P95<={}ms)",
        report.aggregate_latency.median_ms,
        report.aggregate_latency.p95_ms,
        report.aggregate_latency.min_ms,
        report.aggregate_latency.max_ms,
        report.aggregate_latency.mean_ms,
        report.budget_p50_ms,
        report.budget_p95_ms
    );
    let _ = writeln!(
        out,
        "Consumed Output    : {} bytes | sha256={}",
        report.consumed_output_bytes, report.consumed_output_sha256
    );
    let _ = writeln!(out, "Hardware Limiter   : {}\n", report.limiter);

    let _ = writeln!(
        out,
        "  {:<11} {:<6} {:<18} {:<24} {:>9} {:>9} {:>15}  MATCH",
        "CASE_ID", "LANG", "APP", "TIER", "MED_MS", "P95_MS", "MIN..MAX_MS"
    );
    for c in &report.cases {
        let range = format!("{:.3}..{:.3}", c.latency.min_ms, c.latency.max_ms);
        let status = if c.exact_match && c.semantic_match {
            "EXACT"
        } else if c.semantic_match {
            "SEMANTIC"
        } else {
            "FAIL"
        };
        let _ = writeln!(
            out,
            "  {:<11} {:<6} {:<18} {:<24} {:>9.3} {:>9.3} {:>15}  {}",
            c.id,
            c.lang,
            truncate_ascii(&c.app, 18),
            format!("{:?}", c.tier_used),
            c.latency.median_ms,
            c.latency.p95_ms,
            range,
            status
        );
    }
    out
}

/// Renders [`E2eAudioReport`] as a human-readable engineering table with verbatim transcripts.
pub fn render_e2e_audio(report: &E2eAudioReport) -> String {
    let mut out = String::with_capacity(8_192);
    let _ = writeln!(
        out,
        "=== [3/4] END-TO-END MULTILINGUAL AUDIO-TO-POLISHED-TEXT BENCHMARK (e2e-audio) ==="
    );
    let _ = writeln!(
        out,
        "Hardware & Backend : {} ({} cores) | tier={} | backend={}",
        report.cpu_brand, report.physical_cores, report.selected_tier, report.selected_backend
    );
    let cs = &report.cold_startup;
    let _ = writeln!(
        out,
        "Cold mmap Startup  : SileroVAD={:.2} ms | Zipformer={:.2} ms | SenseVoiceINT8={:.2} ms | FullOrchestrator={:.2} ms",
        cs.silero_vad_cold_load_ms,
        cs.streaming_zipformer_cold_load_ms,
        cs.sensevoice_int8_cold_load_ms,
        cs.full_orchestrator_cold_load_ms
    );
    let _ = writeln!(
        out,
        "Process Memory     : RSS_before={:.1} MiB | RSS_after_load={:.1} MiB | Final_RSS={:.1} MiB | Peak_RSS(VmHWM)={:.1} MiB ({} kB)",
        cs.rss_before_load_mib,
        cs.rss_after_load_mib,
        report.peak_memory.vm_rss_mib,
        report.peak_memory.vm_hwm_mib,
        report.peak_memory.vm_hwm_kb
    );
    let _ = writeln!(
        out,
        "Trials & Gates     : N={} warm interleaved runs/clip | errors={} | 3s_silence_rejected={}\n",
        report.warm_iterations, report.total_errors, report.silence_hallucination_rejected
    );

    let _ = writeln!(
        out,
        "  {:<11} {:>6} {:>8} {:>9} {:>10} {:>10} {:>10} {:>8} {:>9} {:>11} {:>11} {:>17}",
        "CLIP",
        "DUR_S",
        "DSP_MS",
        "VAD_F_MS",
        "ZF_1ST_MS",
        "ZF_CHK_MS",
        "SV_FIN_MS",
        "SV_RTFx",
        "POL_MS",
        "E2E_MED_MS",
        "E2E_P95_MS",
        "E2E_MIN..MAX_MS"
    );
    for c in &report.clips {
        let range = format!(
            "{:.2}..{:.2}",
            c.stop_to_commit_ms.min_ms, c.stop_to_commit_ms.max_ms
        );
        let _ = writeln!(
            out,
            "  {:<11} {:>6.2} {:>8.3} {:>9.4} {:>10.2} {:>10.2} {:>10.2} {:>8.1} {:>9.3} {:>11.2} {:>11.2} {:>17}",
            c.clip_id,
            c.audio_duration_s,
            c.dsp_conditioning_ms.median_ms,
            c.silero_vad_per_32ms_frame_ms,
            c.zipformer_first_partial_chunk_ms.median_ms,
            c.zipformer_per_80ms_chunk_ms,
            c.sensevoice_final_ms.median_ms,
            c.sensevoice_rtfx,
            c.fast_polish_ms.median_ms,
            c.stop_to_commit_ms.median_ms,
            c.stop_to_commit_ms.p95_ms,
            range
        );
    }

    let _ = writeln!(
        out,
        "\nVerbatim Decoded & Polished Transcripts (Gates 4 & 7 Proof):"
    );
    for c in &report.clips {
        let _ = writeln!(
            out,
            "  [{}] lang={:?} partials={} cpu_util={:.2}x phys_ok={} bw={:.1}GB/s wav_sha256[:12]={}",
            c.clip_id,
            c.detected_language,
            c.streaming_partial_count,
            c.cpu_core_utilization_x,
            c.physical_limit_audit.within_physical_limits,
            c.physical_limit_audit.achieved_weight_bw_gbps,
            &c.source_sha256[..12.min(c.source_sha256.len())]
        );
        let _ = writeln!(out, "    partial  : {:?}", c.last_streaming_partial);
        let _ = writeln!(out, "    raw_asr  : {:?}", c.raw_final_transcript);
        let _ = writeln!(out, "    committed: {:?}", c.committed_polished_text);
        let _ = writeln!(
            out,
            "    consumed : {} bytes (sha256[:16]={}) | limiter: {}",
            c.consumed_transcript_bytes,
            &c.consumed_transcript_sha256[..16],
            c.limiter
        );
    }

    let cmp = &report.voxt_comparison;
    let _ = writeln!(out, "\nHead-to-Head Comparison vs Voxt 2.2 / 2.2.1:");
    let _ = writeln!(
        out,
        "  Cold Startup         : VoxFlow {:.2} ms vs Voxt macOS MLX {} vs Voxt Windows CUDA {}",
        cmp.voxflow_cold_load_ms,
        cmp.voxt_macos_mlx_cold_load_ms_range,
        cmp.voxt_windows_cuda_ptx_jit_ms_range
    );
    let _ = writeln!(
        out,
        "  Stop-to-Commit (2.7s): VoxFlow {:.2} ms (ASR+FastPolish) vs Voxt 0.6B {:.1} ms (ASR only) / 1.7B {:.1} ms (ASR only)",
        cmp.voxflow_short_stop_to_commit_ms,
        cmp.voxt_macos_0_6b_asr_only_warm_ms,
        cmp.voxt_macos_1_7b_asr_only_warm_ms
    );
    let _ = writeln!(
        out,
        "  Stop-to-Commit (5.0s): VoxFlow {:.2} ms (100% local) vs Voxt+Cloud LLM {} vs Voxt 2.0 Local LLM {}",
        cmp.voxflow_5s_stop_to_commit_ms,
        cmp.voxt_cloud_llm_stop_to_inject_ms_range,
        cmp.voxt_2_0_local_llm_stop_to_inject_ms_range
    );
    let _ = writeln!(
        out,
        "  Peak Memory Footprint: VoxFlow {:.1} MiB RSS vs Voxt macOS {:.1} MiB vs Voxt Win CUDA {:.1} MiB (VAD alone {:.1} MiB)",
        cmp.voxflow_peak_rss_mib,
        cmp.voxt_macos_asr_only_rss_mib,
        cmp.voxt_windows_1_7b_rss_vram_mib,
        cmp.voxt_windows_vad_only_rss_vram_mib
    );
    out
}

/// Renders [`StatechartStressReport`] as a human-readable engineering table.
pub fn render_statechart_stress(report: &StatechartStressReport) -> String {
    let mut out = String::with_capacity(2_048);
    let _ = writeln!(
        out,
        "=== [4/4] 10,000-EVENT STATECHART & INVARIANT STRESS BENCHMARK (statechart-stress) ==="
    );
    let _ = writeln!(
        out,
        "Events Verified    : {} events/trial x N={} trials = {} VoxOrchestrator + {} SimulatedHostShell transitions",
        report.events_per_trial,
        report.warm_trials,
        report.total_orchestrator_events_verified,
        report.total_formal_shell_steps_verified
    );
    let _ = writeln!(
        out,
        "Formal Invariants  : {} violations (NoFocusSteal, ZeroOrphanPreedit, ClipboardIntegrity, UniversalInterruptibility, MicClosedWhenIdle)",
        report.invariant_violations
    );
    let _ = writeln!(
        out,
        "Orchestrator Trial : median={:.3} ms | P95={:.3} ms | range={:.3}..{:.3} ms",
        report.orchestrator_trial_latency.median_ms,
        report.orchestrator_trial_latency.p95_ms,
        report.orchestrator_trial_latency.min_ms,
        report.orchestrator_trial_latency.max_ms
    );
    let _ = writeln!(
        out,
        "Throughput & Step  : {:.0} events/sec | {:.3} us/event median | max_single_step={:.2} us (< {:.1} ms ceiling)",
        report.orchestrator_events_per_sec_median,
        report.orchestrator_per_event_us_median,
        report.max_single_step_us,
        report.interruptibility_ceiling_ms
    );
    let _ = writeln!(
        out,
        "Formal Shell Trial : median={:.3} ms | P95={:.3} ms | range={:.3}..{:.3} ms",
        report.formal_shell_trial_latency.median_ms,
        report.formal_shell_trial_latency.p95_ms,
        report.formal_shell_trial_latency.min_ms,
        report.formal_shell_trial_latency.max_ms
    );
    let m = &report.event_mix_per_trial;
    let _ = writeln!(
        out,
        "Per-Trial Event Mix: hotkey_mash={} | mid_polish_esc={} | stale_drops={} | mic_disconnect={} | two_stage_undo={} | password_shield={}",
        m.hotkey_mashing_events,
        m.mid_polish_esc_cancels,
        m.stale_session_async_drops,
        m.mic_disconnect_rescues,
        m.two_stage_undo_events,
        m.secure_password_shields
    );
    let _ = writeln!(
        out,
        "Consumed Digest    : {} bytes | sha256={}",
        report.consumed_state_bytes, report.consumed_state_sha256
    );
    let _ = writeln!(out, "Hardware Limiter   : {}", report.limiter);
    out
}

/// Renders the complete 4-section [`BenchSuiteReport`] as human-readable tables.
pub fn render_full_suite(suite: &BenchSuiteReport) -> String {
    let mut out = String::with_capacity(20_480);
    out.push_str(&render_hw_probe(&suite.hw_probe));
    out.push('\n');
    out.push_str(&render_eval_25(&suite.eval_25));
    out.push('\n');
    out.push_str(&render_e2e_audio(&suite.e2e_audio));
    out.push('\n');
    out.push_str(&render_statechart_stress(&suite.statechart_stress));
    out
}

fn truncate_ascii(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(2)).collect();
    out.push_str("..");
    out
}
