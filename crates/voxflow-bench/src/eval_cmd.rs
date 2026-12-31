use std::path::{Path, PathBuf};

use voxflow_eval::{
    build_pareto_chart, render_pareto_html, render_pareto_svg, write_bytes_atomic, ChartCloudSeed,
    ChartLocalSeed, ChartYMetric, CorpusEvalReport, EvalAsrTarget, EvalPolishTarget,
    HfUploadReceipt, HydrateCorpusReport, OpenCorpusSlice, ParetoBenchmarkChart,
    UtteranceEvalReport,
};
use voxflow_hw::{auto_profile, ModelBundlePaths};
use voxflow_types::{AsrModelSelection, QwenBackendSelection, VoxResult};

/// Resolves the default local `eval-corpus` directory (`./models/eval-corpus` if `./models` exists, else `<state_dir>/eval-corpus`).
pub fn resolve_default_corpus_dir() -> PathBuf {
    let repo_models = Path::new("models");
    if repo_models.is_dir() {
        repo_models.join("eval-corpus")
    } else {
        voxflow_eval::resolve_default_state_dir().join("eval-corpus")
    }
}

/// Parses comma-separated or repeated `--slice` CLI values into [`OpenCorpusSlice`] targets.
pub fn parse_slice_specs(raw_args: &[String]) -> VoxResult<Vec<OpenCorpusSlice>> {
    let mut out = Vec::new();
    for raw in raw_args {
        for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let slice = OpenCorpusSlice::from_slug(part)?;
            if !out.contains(&slice) {
                out.push(slice);
            }
        }
    }
    Ok(out)
}

/// Parses comma-separated or repeated `--asr` CLI values, or auto-discovers installed local `ncnn` ASR bundles when empty.
pub fn resolve_asr_targets(raw_args: &[String]) -> VoxResult<Vec<EvalAsrTarget>> {
    if raw_args.is_empty() {
        return Ok(discover_installed_local_asr_targets());
    }
    let mut out = Vec::new();
    for raw in raw_args {
        for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let t = EvalAsrTarget::parse_spec(part)?;
            if !out.contains(&t) {
                out.push(t);
            }
        }
    }
    Ok(out)
}

/// Parses comma-separated or repeated `--polish` CLI values, or auto-discovers `FastPolish` + installed local `ncnn` SLMs when empty.
pub fn resolve_polish_targets(raw_args: &[String]) -> VoxResult<Vec<EvalPolishTarget>> {
    if raw_args.is_empty() {
        return Ok(discover_installed_local_polish_targets());
    }
    let mut out = Vec::new();
    for raw in raw_args {
        for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let t = EvalPolishTarget::parse_spec(part)?;
            if !out.contains(&t) {
                out.push(t);
            }
        }
    }
    Ok(out)
}

/// Discovers locally installed `ncnn` ASR bundles under `models/`.
pub fn discover_installed_local_asr_targets() -> Vec<EvalAsrTarget> {
    let mut targets = vec![EvalAsrTarget::Local {
        selection: AsrModelSelection::NcnnSenseVoiceInt8,
    }];
    if let Ok((_, profile)) = auto_profile() {
        if let Ok(bundles) = ModelBundlePaths::auto_discover(&profile) {
            if bundles.has_qwen3_asr_0_6b() {
                targets.push(EvalAsrTarget::Local {
                    selection: AsrModelSelection::NcnnQwen3Asr0_6bInt8,
                });
            }
            if bundles.has_qwen3_asr_1_7b() {
                targets.push(EvalAsrTarget::Local {
                    selection: AsrModelSelection::NcnnQwen3Asr1_7bInt8,
                });
            }
            if bundles.has_streaming_zipformer() {
                targets.push(EvalAsrTarget::Local {
                    selection: AsrModelSelection::NcnnZipformerBilingual,
                });
            }
        }
    }
    targets
}

/// Discovers `DeterministicFastPolish` plus any locally installed `ncnn` Qwen SLM bundles under `models/`.
pub fn discover_installed_local_polish_targets() -> Vec<EvalPolishTarget> {
    let mut targets = vec![EvalPolishTarget::DeterministicFastPolish];
    if let Ok((_, profile)) = auto_profile() {
        if let Ok(bundles) = ModelBundlePaths::auto_discover(&profile) {
            if bundles.has_qwen3_slm() {
                targets.push(EvalPolishTarget::LocalSlm {
                    backend: QwenBackendSelection::NcnnQwenInt8,
                });
            }
            if bundles.has_qwen35_2b_slm() {
                targets.push(EvalPolishTarget::LocalSlm {
                    backend: QwenBackendSelection::NcnnQwen35_2bInt8,
                });
            }
            if bundles.has_qwen35_4b_slm() {
                targets.push(EvalPolishTarget::LocalSlm {
                    backend: QwenBackendSelection::NcnnQwen35_4bInt8,
                });
            }
        }
    }
    targets
}

/// Builds a 1-clip [`ParetoBenchmarkChart`] from a single-utterance evaluation report when `--svg-out` or `--html-out` is requested.
pub fn build_chart_from_utterance_report(report: &UtteranceEvalReport) -> ParetoBenchmarkChart {
    let mut local_seeds = Vec::new();
    let mut cloud_seeds = Vec::new();

    for cell in &report.cells {
        let acc = cell
            .metrics
            .as_ref()
            .map(|m| m.mer.accuracy_pct)
            .unwrap_or(100.0);
        let zero = cell
            .metrics
            .as_ref()
            .map(|m| if m.zero_edit { 100.0 } else { 0.0 })
            .unwrap_or(100.0);
        let verb = cell
            .metrics
            .as_ref()
            .and_then(|m| m.verbatim_mer.as_ref())
            .map(|v| v.accuracy_pct)
            .unwrap_or(acc);

        if let Some(wb) = cell.weights.total_weight_bytes {
            local_seeds.push(ChartLocalSeed {
                id: cell.pipeline_id.clone(),
                label: cell.pipeline_label.clone(),
                weight_bytes: wb,
                p50_latency_ms: cell.total_latency_ms,
                accuracy_pct: acc,
                zero_edit_pct: zero,
                verbatim_accuracy_pct: verb,
            });
        } else {
            cloud_seeds.push(ChartCloudSeed {
                id: cell.pipeline_id.clone(),
                label: cell.pipeline_label.clone(),
                p50_latency_ms: cell.total_latency_ms,
                accuracy_pct: acc,
                zero_edit_pct: zero,
                verbatim_accuracy_pct: verb,
            });
        }
    }

    build_pareto_chart(
        format!("VoxFlow 单条语音多模型评测 · {}", report.clip_id),
        "横轴为本地驻留量化权重总大小对数坐标，右侧独立参考轨锚定 Magpie 闭源模型参考线",
        1,
        local_seeds,
        cloud_seeds,
    )
}

/// Atomically writes optional `--svg-out` and `--html-out` artifacts for `chart`.
pub fn emit_chart_artifacts(
    chart: &ParetoBenchmarkChart,
    svg_out: Option<&Path>,
    html_out: Option<&Path>,
) -> VoxResult<()> {
    if let Some(svg_path) = svg_out {
        let svg = render_pareto_svg(chart, ChartYMetric::Accuracy);
        write_bytes_atomic(svg_path, svg.as_bytes(), false)?;
    }
    if let Some(html_path) = html_out {
        let html = render_pareto_html(chart);
        write_bytes_atomic(html_path, html.as_bytes(), false)?;
    }
    Ok(())
}

/// Formats [`HydrateCorpusReport`] as a summary table.
pub fn render_hydrate_corpus_report(report: &HydrateCorpusReport) -> String {
    format!(
        "=== VoxFlow Open Evaluation Corpus Hydration ===\n\
         Destination:   {}\n\
         Manifest:      {}\n\
         Slices:        {}\n\
         Total Clips:   {} (downloaded: {}, reused SHA-256 verified cache: {})\n",
        report.dest_dir.display(),
        report.manifest_path.display(),
        report.slices_hydrated.join(", "),
        report.total_clips,
        report.downloaded_clips,
        report.reused_cached_clips
    )
}

/// Formats [`UtteranceEvalReport`] as a summary table.
pub fn render_utterance_eval_report(
    report: &UtteranceEvalReport,
    svg_out: Option<&Path>,
    html_out: Option<&Path>,
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "=== VoxFlow Utterance Multi-Model Eval Matrix ({}, {} ms) ===\n",
        report.clip_id, report.audio_duration_ms
    ));
    if let Some(ref exp) = report.expected_transcript {
        out.push_str(&format!("Expected Reference: {exp}\n"));
    }
    out.push_str(&format!(
        "{:<42} | {:>10} | {:>9} | {:>9} | {:>8} | {:>8}\n",
        "Pipeline (ASR + Polish)", "Weight", "ASR (ms)", "Total(ms)", "100-MER%", "ZeroEdit"
    ));
    out.push_str(&"-".repeat(102));
    out.push('\n');
    for cell in &report.cells {
        let weight_str = match cell.weights.total_weight_bytes {
            Some(b) if b >= 1_073_741_824 => {
                format!("{:.2} GiB", (b as f64) / 1_073_741_824.0)
            }
            Some(b) => format!("{:.0} MB", (b as f64) / 1_048_576.0),
            None => "Cloud Rail".to_owned(),
        };
        let (acc_str, zero_str) = match &cell.metrics {
            Some(m) => (
                format!("{:.1}%", m.mer.accuracy_pct),
                if m.zero_edit { "YES" } else { "NO" }.to_owned(),
            ),
            None => ("n/a".to_owned(), "n/a".to_owned()),
        };
        out.push_str(&format!(
            "{:<42} | {:>10} | {:>9.1} | {:>9.1} | {:>8} | {:>8}\n  raw: {}\n  out: {}\n",
            cell.pipeline_label,
            weight_str,
            cell.asr_latency_ms,
            cell.total_latency_ms,
            acc_str,
            zero_str,
            cell.raw_transcript,
            cell.polished_transcript
        ));
    }
    if let Some(p) = svg_out {
        out.push_str(&format!("SVG Chart:  {}\n", p.display()));
    }
    if let Some(p) = html_out {
        out.push_str(&format!("HTML Chart: {}\n", p.display()));
    }
    out
}

/// Formats [`CorpusEvalReport`] as a summary table.
pub fn render_corpus_eval_report(
    report: &CorpusEvalReport,
    svg_out: Option<&Path>,
    html_out: Option<&Path>,
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "=== VoxFlow Corpus Multi-Model Pareto Matrix (N={} clips) ===\n",
        report.clip_count
    ));
    out.push_str(&format!(
        "{:<42} | {:>10} | {:>10} | {:>9} | {:>9} | {:>9} | {:>8}\n",
        "Pipeline (ASR + Polish)",
        "Weight",
        "P50 (ms)",
        "100-MER%",
        "ZeroEdit%",
        "Verbatim%",
        "Frontier"
    ));
    out.push_str(&"-".repeat(116));
    out.push('\n');

    for p in &report.pipelines {
        let weight_str = match p.weights.total_weight_bytes {
            Some(b) if b >= 1_073_741_824 => {
                format!("{:.2} GiB", (b as f64) / 1_073_741_824.0)
            }
            Some(b) => format!("{:.0} MB", (b as f64) / 1_048_576.0),
            None => "Cloud Rail".to_owned(),
        };
        let frontier_tag = if p.weights.is_cloud_reference {
            "MAGPIE"
        } else if report
            .chart
            .pareto_accuracy_ids
            .iter()
            .any(|id| id == &p.pipeline_id)
        {
            "PARETO*"
        } else {
            "dom"
        };
        out.push_str(&format!(
            "{:<42} | {:>10} | {:>10.1} | {:>8.2}% | {:>8.2}% | {:>8.2}% | {:>8}\n",
            p.pipeline_label,
            weight_str,
            p.p50_latency_ms,
            p.accuracy_pct,
            p.zero_edit_pct,
            p.verbatim_accuracy_pct,
            frontier_tag
        ));
    }
    if let Some(p) = svg_out {
        out.push_str(&format!("SVG Chart:  {}\n", p.display()));
    }
    if let Some(p) = html_out {
        out.push_str(&format!("HTML Chart: {}\n", p.display()));
    }
    out
}

/// Formats [`HfUploadReceipt`] for terminal output.
pub fn render_hf_upload_receipt(receipt: &HfUploadReceipt) -> String {
    format!(
        "=== VoxFlow HuggingFace Eval Vault Upload ===\n\
         Dataset Repo: {}\n\
         Case ID:      {}\n\
         Remote Path:  {}\n\
         Dataset URL:  {}\n",
        receipt.repo_id, receipt.case_id, receipt.remote_path, receipt.dataset_url
    )
}
