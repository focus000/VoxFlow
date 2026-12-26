use std::time::Instant;

use serde::{Deserialize, Serialize};
use voxflow_ctx::{classify_context, SurroundingContext, WindowSignals};
use voxflow_dict::LexiconEntry;
use voxflow_polish::{FastPolishEngine, PolishTierUsed};
use voxflow_types::{
    EvalCaseFixture, EvalSuiteFixture, Millis, PolishBackend, PolishRequest, RawTranscript,
    SessionId, VoxError, VoxResult,
};

use crate::stats::{LatencyStats, Sha256Hasher};

/// Per-case verification and latency record across `N` warm interleaved iterations.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalCaseBenchmark {
    pub id: String,
    pub title: String,
    pub category: String,
    pub lang: String,
    pub app: String,
    pub tier_used: PolishTierUsed,
    pub exact_match: bool,
    pub semantic_match: bool,
    pub raw_transcript: String,
    pub polished_output: String,
    pub latency: LatencyStats,
}

/// Structured output of the `eval-25` subcommand (`25` cases x `N` warm interleaved iterations).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Eval25Report {
    pub suite_name: String,
    pub case_count: usize,
    pub warm_iterations: usize,
    pub total_timed_runs: usize,
    pub exact_matches: usize,
    pub semantic_matches: usize,
    pub error_count: usize,
    pub budget_p50_ms: u64,
    pub budget_p95_ms: u64,
    pub within_budget: bool,
    pub aggregate_latency: LatencyStats,
    pub consumed_output_bytes: u64,
    pub consumed_output_sha256: String,
    pub limiter: String,
    pub cases: Vec<EvalCaseBenchmark>,
}

fn build_polish_request(case: &EvalCaseFixture) -> PolishRequest {
    let surrounding = SurroundingContext {
        app_name: case.app.clone(),
        app_id: case.app_id.clone(),
        window_title: case.app.clone(),
        locale: case.lang.clone(),
        chinese_script: None,
        cursor_before: case.cursor_before.clone(),
        cursor_after: case.cursor_after.clone(),
        selected_text: case.selected_text.clone(),
        screen_context: case.screen_context.clone(),
        screen_names: case.screen_names.clone(),
        workspace_files: case.workspace_files.clone(),
        is_secure_field: false,
        supports_inline_preedit: true,
    };
    let signals = WindowSignals::from_surrounding(&surrounding);
    let profile = classify_context(&signals, &surrounding);
    let lexicon = case
        .dictionary
        .iter()
        .map(LexiconEntry::simple)
        .collect::<Vec<_>>();

    PolishRequest {
        session_id: SessionId::INITIAL,
        raw: RawTranscript::from_plain_text(&case.raw_transcript, true),
        profile,
        surrounding,
        lexicon,
        budget: Millis::FAST_POLISH_BUDGET,
    }
}

/// Runs `eval/vf_eval_25.json` across `warm_iterations` interleaved trials (default `25` x `25` = `625` runs).
pub fn run_eval_25(warm_iterations: usize) -> VoxResult<Eval25Report> {
    let iters = warm_iterations.max(5);
    let raw_json = include_str!("../../../eval/vf_eval_25.json");
    let suite: EvalSuiteFixture =
        serde_json::from_str(raw_json).map_err(|err| VoxError::InvalidValue {
            field: "vf_eval_25.json",
            reason: format!("failed parsing evaluation suite JSON: {err}"),
        })?;

    let engine = FastPolishEngine::new();
    let prepared: Vec<(EvalCaseFixture, PolishRequest)> = suite
        .cases
        .iter()
        .cloned()
        .map(|c| {
            let req = build_polish_request(&c);
            (c, req)
        })
        .collect();

    for (_, req) in &prepared {
        let _ = engine.polish(req)?;
    }

    let case_count = prepared.len();
    let total_timed_runs = iters * case_count;
    let mut aggregate_nanos = Vec::with_capacity(total_timed_runs);
    let mut per_case_nanos: Vec<Vec<u128>> = vec![Vec::with_capacity(iters); case_count];
    let mut latest_outputs: Vec<(String, PolishTierUsed)> =
        vec![(String::new(), PolishTierUsed::Tier1DeterministicAst); case_count];

    let mut hasher = Sha256Hasher::new();
    let mut error_count = 0_usize;

    for _ in 0..iters {
        for (idx, (case, req)) in prepared.iter().enumerate() {
            let t0 = Instant::now();
            let res = engine.polish(req)?;
            let elapsed_ns = t0.elapsed().as_nanos();

            hasher.update(res.polished_text.as_bytes());
            aggregate_nanos.push(elapsed_ns);
            per_case_nanos[idx].push(elapsed_ns);

            let is_exact = res.polished_text == case.expected_exact;
            let is_acceptable =
                is_exact || case.acceptable_variants.iter().any(|v| v == &res.polished_text);
            let contains_all = case
                .must_contain
                .iter()
                .all(|needle| res.polished_text.contains(needle));
            let contains_no_forbidden = case
                .must_not_contain
                .iter()
                .all(|bad| !res.polished_text.contains(bad));

            if !is_exact || !is_acceptable || !contains_all || !contains_no_forbidden {
                error_count += 1;
            }
            latest_outputs[idx] = (res.polished_text, res.tier_used);
        }
    }

    let (consumed_output_bytes, consumed_output_sha256) = hasher.finalize_hex();
    let mut exact_matches = 0_usize;
    let mut semantic_matches = 0_usize;
    let mut cases = Vec::with_capacity(case_count);

    for (idx, (case, _)) in prepared.into_iter().enumerate() {
        let (ref out, tier_used) = latest_outputs[idx];
        let exact_match = out == &case.expected_exact;
        let semantic_match = (exact_match || case.acceptable_variants.iter().any(|v| v == out))
            && case.must_contain.iter().all(|n| out.contains(n))
            && case.must_not_contain.iter().all(|b| !out.contains(b));

        if exact_match {
            exact_matches += 1;
        }
        if semantic_match {
            semantic_matches += 1;
        }

        cases.push(EvalCaseBenchmark {
            id: case.id,
            title: case.title,
            category: case.category,
            lang: case.lang,
            app: case.app,
            tier_used,
            exact_match,
            semantic_match,
            raw_transcript: case.raw_transcript,
            polished_output: out.clone(),
            latency: LatencyStats::from_nanos(&per_case_nanos[idx]),
        });
    }

    if error_count > 0 || exact_matches != case_count || semantic_matches != case_count {
        return Err(VoxError::Inference {
            stage: "eval_25",
            detail: format!(
                "VF-EVAL-25 failed parity gate: exact={exact_matches}/{case_count}, semantic={semantic_matches}/{case_count}, errors={error_count}"
            ),
        });
    }

    let aggregate_latency = LatencyStats::from_nanos(&aggregate_nanos);
    let budget_p50_ms = suite.latency_budget_ms.post_asr_refinement_p50;
    let budget_p95_ms = suite.latency_budget_ms.post_asr_refinement_p95;
    let within_budget = aggregate_latency.median_ms <= (budget_p50_ms as f64)
        && aggregate_latency.p95_ms <= (budget_p95_ms as f64);

    if !within_budget {
        return Err(VoxError::Inference {
            stage: "eval_25_budget",
            detail: format!(
                "VF-EVAL-25 latency exceeded budget: P50={:.3}ms (budget {}ms), P95={:.3}ms (budget {}ms)",
                aggregate_latency.median_ms, budget_p50_ms, aggregate_latency.p95_ms, budget_p95_ms
            ),
        });
    }

    Ok(Eval25Report {
        suite_name: suite.suite,
        case_count,
        warm_iterations: iters,
        total_timed_runs,
        exact_matches,
        semantic_matches,
        error_count,
        budget_p50_ms,
        budget_p95_ms,
        within_budget,
        aggregate_latency,
        consumed_output_bytes,
        consumed_output_sha256,
        limiter: "Single-core L1d UTF-8 token scan, Double Metaphone/Levenshtein n-gram lookup, and small heap String allocations on Xeon 8581C @ 2.10 GHz".to_owned(),
        cases,
    })
}
