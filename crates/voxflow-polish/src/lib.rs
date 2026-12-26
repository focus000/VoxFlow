//! Sub-80ms 3-tier local speech refinement (`Tier 1` deterministic AST, `Tier 2` edit-tagger, `Tier 3` speculative SLM).

pub use voxflow_ctx::{AppContextProfile, SurroundingContext};
pub use voxflow_dict::LexiconEntry;
pub use voxflow_types::{PolishBackend, PolishRequest, PolishResult, PolishTierUsed};
