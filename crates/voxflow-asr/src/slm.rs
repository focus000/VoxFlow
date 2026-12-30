use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use voxflow_hw::{auto_profile, ModelBundlePaths, RuntimeProfile};
use voxflow_ncnn_sys::{ExecOptions, SafeSlmEngine, VF_SLM_PROFILE_SELECTED_TEXT_COMMAND};
use voxflow_polish::{FastPolishEngine, Tier3SlmRewriter};
use voxflow_types::{QwenBackendSelection, VoxResult};

/// Lazy-initializing `Qwen3-0.6B-INT8`, `Qwen3.5-2B-INT8`, and `Qwen3.5-4B-INT8` `ncnn` adapter implementing [`Tier3SlmRewriter`].
pub struct NcnnSlmRewriter {
    model_dir: PathBuf,
    opt: ExecOptions,
    enable_homophone_correction: bool,
    min_dictation_budget_ms: u64,
    engine: OnceLock<Option<SafeSlmEngine>>,
}

impl NcnnSlmRewriter {
    fn infer_defaults_for_dir(model_dir: &Path, mut opt: ExecOptions) -> (ExecOptions, bool, u64) {
        let dir_name = model_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let max_cores = std::thread::available_parallelism()
            .map(|n| n.get().clamp(2, 8) as u32)
            .unwrap_or(4);
        if dir_name.contains("4b") || model_dir.join("qwen3.5_4b_decoder.ncnn.bin").is_file() {
            opt.num_threads = opt.num_threads.max(max_cores);
            (opt, true, 10_000)
        } else if dir_name.contains("2b") || model_dir.join("qwen3.5_2b_decoder.ncnn.bin").is_file()
        {
            opt.num_threads = opt.num_threads.max(max_cores);
            (opt, true, 6_000)
        } else {
            (opt, false, 3_000)
        }
    }

    /// Creates a lazy [`NcnnSlmRewriter`] pointing to `model_dir`, auto-configuring homophone correction and budget for `2B` / `4B` bundles.
    pub fn new(model_dir: PathBuf, opt: ExecOptions) -> Self {
        let (tuned_opt, homophone, budget_ms) = Self::infer_defaults_for_dir(&model_dir, opt);
        Self::new_with_options(model_dir, tuned_opt, homophone, budget_ms)
    }

    /// Creates a lazy [`NcnnSlmRewriter`] with explicit homophone-correction prompt and minimum dictation budget.
    pub fn new_with_options(
        model_dir: PathBuf,
        opt: ExecOptions,
        enable_homophone_correction: bool,
        min_dictation_budget_ms: u64,
    ) -> Self {
        Self {
            model_dir,
            opt,
            enable_homophone_correction,
            min_dictation_budget_ms,
            engine: OnceLock::new(),
        }
    }

    /// Auto-discovers the latency-accuracy Pareto-optimal installed `ncnn` SLM (`Qwen3.5-2B-INT8` > `Qwen3.5-4B-INT8` > `Qwen3-0.6B-INT8`) for `profile`.
    pub fn from_profile(profile: &RuntimeProfile) -> Option<Arc<Self>> {
        let bundles = ModelBundlePaths::auto_discover(profile).ok()?;
        Self::from_bundle(profile, &bundles)
    }

    /// Resolves the latency-accuracy Pareto-optimal installed `ncnn` SLM (`Qwen3.5-2B-INT8` > `Qwen3.5-4B-INT8` > `Qwen3-0.6B-INT8`) from `bundles`.
    pub fn from_bundle(profile: &RuntimeProfile, bundles: &ModelBundlePaths) -> Option<Arc<Self>> {
        Self::from_models_dir_for_backend(profile, &bundles.models_root, QwenBackendSelection::Auto)
    }

    /// Resolves the requested `ncnn` SLM bundle (`0.6B`, `2B`, or `4B`) under `models_dir` for `backend`.
    pub fn from_models_dir_for_backend(
        profile: &RuntimeProfile,
        models_dir: &Path,
        backend: QwenBackendSelection,
    ) -> Option<Arc<Self>> {
        let bundles = ModelBundlePaths::resolve(models_dir, profile);
        let mut opt = ExecOptions::for_batch_final(profile);
        opt.use_vulkan_compute = false;

        match backend {
            QwenBackendSelection::NcnnQwenInt8 => {
                if !bundles.has_qwen3_slm() {
                    return None;
                }
                Some(Arc::new(Self::new(bundles.qwen3_slm_dir, opt)))
            }
            QwenBackendSelection::NcnnQwen35_2bInt8 => {
                if !bundles.has_qwen35_2b_slm() {
                    return None;
                }
                Some(Arc::new(Self::new(bundles.qwen35_2b_slm_dir(), opt)))
            }
            QwenBackendSelection::NcnnQwen35_4bInt8 => {
                if !bundles.has_qwen35_4b_slm() {
                    return None;
                }
                Some(Arc::new(Self::new(bundles.qwen35_4b_slm_dir(), opt)))
            }
            QwenBackendSelection::Auto => {
                if bundles.has_qwen35_2b_slm() {
                    Some(Arc::new(Self::new(bundles.qwen35_2b_slm_dir(), opt)))
                } else if bundles.has_qwen35_4b_slm() {
                    Some(Arc::new(Self::new(bundles.qwen35_4b_slm_dir(), opt)))
                } else if bundles.has_qwen3_slm() {
                    Some(Arc::new(Self::new(bundles.qwen3_slm_dir, opt)))
                } else {
                    None
                }
            }
            QwenBackendSelection::CoreMlQwenAne | QwenBackendSelection::CoreMlQwen3_4bAne => None,
        }
    }

    /// Returns the `ncnn` SLM bundle directory backing this rewriter.
    pub fn model_dir(&self) -> &Path {
        &self.model_dir
    }

    /// Returns `true` when this rewriter runs the `>= 2B` ASR homophone-correction prompt.
    pub const fn homophone_correction_enabled(&self) -> bool {
        self.enable_homophone_correction
    }

    /// Eagerly loads `SafeSlmEngine` and warms the `SelectedTextCommand` frozen KV snapshot.
    pub fn preload(&self) -> VoxResult<bool> {
        let loaded = self.get_or_load();
        if let Some(slm) = loaded {
            let _ = slm.rewrite(
                VF_SLM_PROFILE_SELECTED_TEXT_COMMAND,
                "ok",
                "ok",
                1,
                self.min_dictation_budget_ms.max(2_000),
            )?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn get_or_load(&self) -> Option<&SafeSlmEngine> {
        self.engine
            .get_or_init(|| {
                SafeSlmEngine::load_with_options(
                    &self.model_dir,
                    self.opt,
                    self.enable_homophone_correction,
                )
                .ok()
            })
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
                budget_ms.max(self.min_dictation_budget_ms).max(6_000),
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
        let max_tokens = if self.enable_homophone_correction {
            128
        } else {
            96
        };
        let out = slm
            .rewrite(
                profile_tag,
                raw_transcript,
                "",
                max_tokens,
                budget_ms.max(self.min_dictation_budget_ms),
            )
            .ok()?;
        (!out.text.trim().is_empty()).then_some(out.text)
    }
}

/// Builds a [`FastPolishEngine`] wired with [`NcnnSlmRewriter`] whenever an `ncnn` Qwen SLM bundle is installed on disk.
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
    use voxflow_types::{HardwareTier, QwenBackendSelection};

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
        if bundles.has_qwen35_2b_slm() {
            let r2b = NcnnSlmRewriter::from_models_dir_for_backend(
                &profile,
                &bundles.models_root,
                QwenBackendSelection::NcnnQwen35_2bInt8,
            )
            .expect("resolve qwen3.5-2b-int8");
            assert!(r2b.homophone_correction_enabled());
        }
        assert!(
            NcnnSlmRewriter::from_models_dir_for_backend(
                &profile,
                &bundles.models_root,
                QwenBackendSelection::CoreMlQwen3_4bAne,
            )
            .is_none()
        );
        bundles.models_root = PathBuf::from("/nonexistent");
        bundles.qwen3_slm_dir = PathBuf::from("/nonexistent/qwen3-0.6b-int8");
        assert!(NcnnSlmRewriter::from_bundle(&profile, &bundles).is_none());
    }
}
