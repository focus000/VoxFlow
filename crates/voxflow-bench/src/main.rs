use voxflow_core::VoxSessionState;
use voxflow_polish::PolishTierUsed;
use voxflow_types::EvalSuiteFixture;

fn main() {
    let fixture_raw = include_str!("../../../eval/vf_eval_25.json");
    let suite: EvalSuiteFixture =
        serde_json::from_str(fixture_raw).expect("valid eval/vf_eval_25.json");
    let state = VoxSessionState::Idle;
    let default_tier = PolishTierUsed::Tier1DeterministicAst;
    println!(
        "voxflow-bench ready: suite={} cases={} state={state:?} tier={default_tier:?}",
        suite.suite,
        suite.cases.len()
    );
}
