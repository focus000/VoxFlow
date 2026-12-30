use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use voxflow_hw::{auto_profile, ModelBundlePaths, RuntimeProfile};
use voxflow_ncnn_sys::{ExecOptions, SafeSlmEngine, VF_SLM_PROFILE_SELECTED_TEXT_COMMAND};
use voxflow_polish::{FastPolishEngine, Tier3SlmRewriter};
use voxflow_types::VoxResult;

/// Lazy-initializing `Qwen3-0.6B-INT8` `ncnn` adapter implementing [`Tier3SlmRewriter`].
pub struct NcnnSlmRewriter {
    model_dir: PathBuf,
    opt: ExecOptions,
    engine: OnceLock<Option<SafeSlmEngine>>,
}

impl NcnnSlmRewriter {
    /// Creates a lazy [`NcnnSlmRewriter`] pointing to `model_dir`.
    pub fn new(model_dir: PathBuf, opt: ExecOptions) -> Self {
        Self {
            model_dir,
            opt,
            engine: OnceLock::new(),
        }
    }

    /// Auto-discovers `models/qwen3-0.6b-int8` for `profile` when present on disk.
    pub fn from_profile(profile: &RuntimeProfile) -> Option<Arc<Self>> {
        let bundles = ModelBundlePaths::auto_discover(profile).ok()?;
        Self::from_bundle(profile, &bundles)
    }

    /// Resolves `qwen3-0.6b-int8` from an already-discovered [`ModelBundlePaths`].
    pub fn from_bundle(profile: &RuntimeProfile, bundles: &ModelBundlePaths) -> Option<Arc<Self>> {
        if !bundles.has_qwen3_slm() {
            return None;
        }
        let mut opt = ExecOptions::for_batch_final(profile);
        opt.use_vulkan_compute = false;
        Some(Arc::new(Self::new(bundles.qwen3_slm_dir.clone(), opt)))
    }

    /// Returns the `qwen3-0.6b-int8` directory backing this rewriter.
    pub fn model_dir(&self) -> &Path {
        &self.model_dir
    }

    /// Eagerly loads `SafeSlmEngine` and warms the `SelectedTextCommand` frozen KV snapshot.
    pub fn preload(&self) -> VoxResult<bool> {
        let loaded = self.get_or_load();
        if let Some(slm) = loaded {
            let _ = slm.rewrite(VF_SLM_PROFILE_SELECTED_TEXT_COMMAND, "ok", "ok", 1, 2_000)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn get_or_load(&self) -> Option<&SafeSlmEngine> {
        self.engine
            .get_or_init(|| SafeSlmEngine::load(&self.model_dir, self.opt).ok())
            .as_ref()
    }
}

impl Tier3SlmRewriter for NcnnSlmRewriter {
    fn rewrite_selection(
        &self,
        selected_text: &str,
        spoken_instruction: &str,
        _locale: &str,
        budget_ms: u64,
    ) -> Option<String> {
        let slm = self.get_or_load()?;
        let out = slm
            .rewrite(
                VF_SLM_PROFILE_SELECTED_TEXT_COMMAND,
                spoken_instruction,
                selected_text,
                128,
                budget_ms.max(6_000),
            )
            .ok()?;
        (!out.text.trim().is_empty()).then_some(out.text)
    }

    fn polish_dictation(
        &self,
        profile_tag: u32,
        raw_transcript: &str,
        _locale: &str,
        budget_ms: u64,
    ) -> Option<String> {
        let slm = self.get_or_load()?;
        let out = slm
            .rewrite(profile_tag, raw_transcript, "", 96, budget_ms.max(3_000))
            .ok()?;
        (!out.text.trim().is_empty()).then_some(out.text)
    }
}

/// Builds a [`FastPolishEngine`] wired with [`NcnnSlmRewriter`] whenever `qwen3-0.6b-int8` exists on disk.
pub fn build_local_polish_engine(profile: &RuntimeProfile) -> FastPolishEngine {
    if let Some(rewriter) = NcnnSlmRewriter::from_profile(profile) {
        FastPolishEngine::with_slm_hook(rewriter)
    } else {
        FastPolishEngine::new()
    }
}

/// Auto-profiles host hardware and builds a [`FastPolishEngine`] wired with [`NcnnSlmRewriter`] when available.
pub fn build_local_polish_engine_auto() -> FastPolishEngine {
    match auto_profile() {
        Ok((_, profile)) => build_local_polish_engine(&profile),
        Err(_) => FastPolishEngine::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::NcnnSlmRewriter;
    use std::path::PathBuf;
    use voxflow_hw::{auto_profile, ModelBundlePaths};
    use voxflow_types::HardwareTier;

    #[test]
    fn from_bundle_loads_lazy_qwen3_on_2core_ci_profile_and_skips_missing_dir() {
        let Ok((_, mut profile)) = auto_profile() else {
            return;
        };
        let Ok(mut bundles) = ModelBundlePaths::auto_discover(&profile) else {
            return;
        };
        profile.tier = HardwareTier::ELowResourceCpu;
        profile.enable_tier3_slm = false;
        if bundles.has_qwen3_slm() {
            assert!(NcnnSlmRewriter::from_bundle(&profile, &bundles).is_some());
        }
        bundles.qwen3_slm_dir = PathBuf::from("/nonexistent/qwen3-0.6b-int8");
        assert!(NcnnSlmRewriter::from_bundle(&profile, &bundles).is_none());
    }
}
