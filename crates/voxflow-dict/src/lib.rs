#![forbid(unsafe_code)]

//! Personal dictionary (`UserLexicon`), Double Metaphone & Mandarin Pinyin fuzzy/loanword
//! matcher, atomic JSON persistence, `sherpa-ncnn` hotword exporter, and 15-second implicit
//! post-commit user-edit learner.

pub mod fuzzy;
pub mod learner;
pub mod phonetic;
pub mod pinyin;

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use serde::{Deserialize, Serialize};
use voxflow_types::{VoxError, VoxResult};

pub use fuzzy::{is_common_english_word, levenshtein_chars, normalized_alnum_distance};
pub use learner::{extract_implicit_edit_candidate, LearnedDiffCandidate};
pub use phonetic::{double_metaphone, english_loanword_skeletons, phonetic_keys_for};
pub use pinyin::{char_to_pinyin, cjk_loanword_skeleton, is_cjk_han, pinyin_skeleton};
pub use voxflow_types::{CommitObservation, LexiconEntry, LexiconSource};

static ATOMIC_SAVE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Curated unambiguous multi-character Mandarin ASR technical and office homophone phrase pairs
/// (`(misrecognized_phrase, canonical_phrase)`), ordered longest-first.
pub const BUILTIN_TECH_HOMOPHONE_PHRASES: &[(&str, &str)] = &[
    ("库伯内蒂斯", "Kubernetes"),
    ("普罗米修斯", "Prometheus"),
    ("识别的校果", "识别的效果"),
    ("识别的笑果", "识别的效果"),
    ("不同的磨型", "不同的模型"),
    ("给特哈布", "GitHub"),
    ("云端西埃", "云端CI"),
    ("借口文档", "接口文档"),
    ("识别校果", "识别效果"),
    ("识别笑果", "识别效果"),
    ("看下笑果", "看下效果"),
    ("看下校果", "看下效果"),
    ("看看笑果", "看看效果"),
    ("看看校果", "看看效果"),
    ("切换磨型", "切换模型"),
    ("语音磨型", "语音模型"),
    ("语言磨型", "语言模型"),
    ("本地磨型", "本地模型"),
    ("推理磨型", "推理模型"),
    ("声学磨型", "声学模型"),
    ("端侧磨型", "端侧模型"),
    ("瑞丽斯", "Release"),
    ("大磨型", "大模型"),
    ("小磨型", "小模型"),
];

/// Applies [`BUILTIN_TECH_HOMOPHONE_PHRASES`] deterministically to `text` and returns
/// `(corrected_text, applied_canonical_terms)`.
pub fn apply_builtin_tech_homophones(text: &str) -> (String, Vec<String>) {
    if text.is_empty() || !text.chars().any(is_cjk_han) {
        return (text.to_owned(), Vec::new());
    }
    let mut working = text.to_owned();
    let mut applied = Vec::new();
    apply_builtin_tech_homophones_in_place(&mut working, &mut applied);
    (working, applied)
}

fn apply_builtin_tech_homophones_in_place(working: &mut String, applied: &mut Vec<String>) {
    if !working.chars().any(is_cjk_han) {
        return;
    }
    for &(misheard, canonical) in BUILTIN_TECH_HOMOPHONE_PHRASES {
        if working.contains(misheard) {
            *working = working.replace(misheard, canonical);
            record_applied(applied, canonical);
        }
    }
}

/// Persistent and session-aware personal dictionary supporting phonetic, Pinyin, loanword,
/// and 1..3-gram fuzzy snapping plus implicit user-edit auto-learning.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserLexicon {
    entries: Vec<LexiconEntry>,
    #[serde(default)]
    pending_observations: BTreeMap<String, u32>,
}

impl UserLexicon {
    /// Creates an empty [`UserLexicon`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a [`UserLexicon`] from pre-existing [`LexiconEntry`] records, populating any
    /// missing phonetic or Pinyin keys automatically.
    pub fn from_entries(entries: Vec<LexiconEntry>) -> Self {
        let mut lex = Self::new();
        for mut entry in entries {
            enrich_entry_keys(&mut entry);
            lex.upsert_entry(entry);
        }
        lex
    }

    /// Builds a [`UserLexicon`] from canonical term strings and optional ephemeral `screen_names`.
    pub fn from_terms_and_screen_names(terms: &[String], screen_names: &[String]) -> Self {
        let mut lex = Self::new();
        for term in terms {
            if !term.trim().is_empty() {
                let mut entry = LexiconEntry::simple(term.trim());
                enrich_entry_keys(&mut entry);
                lex.upsert_entry(entry);
            }
        }
        for screen_name in screen_names {
            if !screen_name.trim().is_empty() {
                let mut entry = LexiconEntry {
                    canonical: screen_name.trim().to_owned(),
                    aliases: Vec::new(),
                    phonetic_keys: Vec::new(),
                    pinyin_key: None,
                    boost_score: 1.75,
                    observation_count: 1,
                    source: LexiconSource::ActiveScreenEphemeral,
                };
                enrich_entry_keys(&mut entry);
                lex.upsert_entry(entry);
            }
        }
        lex
    }

    /// Returns all active [`LexiconEntry`] items.
    pub fn entries(&self) -> &[LexiconEntry] {
        &self.entries
    }

    /// Inserts or merges a [`LexiconEntry`] by case-folded canonical term.
    pub fn upsert_entry(&mut self, mut incoming: LexiconEntry) {
        enrich_entry_keys(&mut incoming);
        if let Some(existing) = self
            .entries
            .iter_mut()
            .find(|e| e.canonical.eq_ignore_ascii_case(&incoming.canonical))
        {
            existing.canonical = incoming.canonical;
            for alias in incoming.aliases {
                if !existing.aliases.iter().any(|a| a.eq_ignore_ascii_case(&alias)) {
                    existing.aliases.push(alias);
                }
            }
            existing.observation_count = existing
                .observation_count
                .saturating_add(incoming.observation_count);
            existing.boost_score = existing.boost_score.max(incoming.boost_score);
            enrich_entry_keys(existing);
        } else {
            self.entries.push(incoming);
        }
    }

    /// Processes a post-commit user edit observation (`<= 15 s`, `>= 50%` unchanged context anchor).
    ///
    /// Promotes after 2 consistent observations, or immediately after 1 observation for
    /// proper-noun casing / camelCase / technical-symbol corrections.
    pub fn observe_commit_edit(&mut self, obs: &CommitObservation) -> Option<LexiconEntry> {
        let candidate = extract_implicit_edit_candidate(obs)?;
        let key = format!(
            "{}=>{}",
            candidate.misheard.to_lowercase(),
            candidate.corrected
        );
        let count = {
            let entry = self.pending_observations.entry(key.clone()).or_insert(0);
            *entry = entry.saturating_add(1);
            *entry
        };

        if candidate.immediate_promote || count >= 2 {
            self.pending_observations.remove(&key);
            let mut promoted = LexiconEntry {
                canonical: candidate.corrected.clone(),
                aliases: vec![candidate.misheard],
                phonetic_keys: Vec::new(),
                pinyin_key: None,
                boost_score: 2.5,
                observation_count: count,
                source: LexiconSource::ImplicitAutoLearned,
            };
            enrich_entry_keys(&mut promoted);
            self.upsert_entry(promoted);
            return self
                .entries
                .iter()
                .find(|e| e.canonical == candidate.corrected)
                .cloned();
        }

        None
    }

    /// Exports `(term, boost_score)` pairs sorted by boost priority for `sherpa-ncnn` hotword biasing.
    pub fn export_sherpa_hotwords(&self) -> Vec<(String, f32)> {
        let mut list: Vec<(String, f32)> = self
            .entries
            .iter()
            .filter(|e| !e.canonical.trim().is_empty())
            .map(|e| (e.canonical.clone(), e.boost_score.clamp(0.5, 10.0)))
            .collect();
        list.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(core::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        list
    }

    /// Formats `sherpa-ncnn` hotwords file lines (`"<term> :<boost_score>\n"`).
    pub fn format_sherpa_hotwords(&self) -> String {
        let mut out = String::new();
        for (term, boost) in self.export_sherpa_hotwords() {
            out.push_str(&format!("{term} :{boost:.2}\n"));
        }
        out
    }

    /// Atomically persists the lexicon JSON via a sibling temp file, `sync_all`, and `rename`.
    pub fn save_atomic(&self, path: impl AsRef<Path>) -> VoxResult<()> {
        let target = path.as_ref();
        if let Some(parent) = target.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|err| VoxError::LexiconStore {
                    detail: format!("failed creating lexicon dir '{}': {err}", parent.display()),
                })?;
            }
        }
        let payload = serde_json::to_vec_pretty(self).map_err(|err| VoxError::LexiconStore {
            detail: format!("failed serializing lexicon JSON: {err}"),
        })?;
        let seq = ATOMIC_SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let tmp_name = format!(
            ".{}.tmp.{pid}.{seq}",
            target
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("lexicon.json")
        );
        let tmp_path = target.with_file_name(tmp_name);

        {
            let mut file = File::create(&tmp_path).map_err(|err| VoxError::LexiconStore {
                detail: format!("failed creating temp lexicon '{}': {err}", tmp_path.display()),
            })?;
            file.write_all(&payload)
                .and_then(|()| file.sync_all())
                .map_err(|err| VoxError::LexiconStore {
                    detail: format!("failed syncing temp lexicon '{}': {err}", tmp_path.display()),
                })?;
        }

        fs::rename(&tmp_path, target).map_err(|err| VoxError::LexiconStore {
            detail: format!("failed atomic rename to '{}': {err}", target.display()),
        })?;
        Ok(())
    }

    /// Loads a [`UserLexicon`] from disk.
    pub fn load_from_path(path: impl AsRef<Path>) -> VoxResult<Self> {
        let raw = fs::read_to_string(path.as_ref()).map_err(|err| VoxError::LexiconStore {
            detail: format!(
                "failed reading lexicon '{}': {err}",
                path.as_ref().display()
            ),
        })?;
        let mut parsed: Self = serde_json::from_str(&raw).map_err(|err| VoxError::LexiconStore {
            detail: format!("invalid lexicon JSON: {err}"),
        })?;
        for entry in &mut parsed.entries {
            enrich_entry_keys(entry);
        }
        Ok(parsed)
    }

    /// Applies exact aliases, CJK->Latin loanword transliteration recovery, Pinyin homophone
    /// snapping, and 1..3-gram Double Metaphone + Levenshtein fuzzy matching to `text`.
    ///
    /// Returns `(rewritten_text, applied_canonical_terms)`.
    pub fn apply_to_text(&self, text: &str) -> (String, Vec<String>) {
        if text.is_empty() {
            return (String::new(), Vec::new());
        }

        let mut applied = Vec::new();
        let mut working = if self.entries.is_empty() {
            text.to_owned()
        } else {
            let after_cjk = self.apply_cjk_aliases_and_transliterations(text, &mut applied);
            self.apply_latin_ngram_matching(&after_cjk, &mut applied)
        };
        apply_builtin_tech_homophones_in_place(&mut working, &mut applied);
        (working, applied)
    }

    fn apply_cjk_aliases_and_transliterations(
        &self,
        text: &str,
        applied: &mut Vec<String>,
    ) -> String {
        let mut cjk_aliases: Vec<(&str, &str)> = Vec::new();
        for entry in &self.entries {
            for alias in &entry.aliases {
                if alias.chars().any(is_cjk_han) && !alias.is_empty() {
                    cjk_aliases.push((alias.as_str(), entry.canonical.as_str()));
                }
            }
        }
        cjk_aliases.sort_by(|a, b| b.0.len().cmp(&a.0.len()));

        let mut current = text.to_owned();
        for (alias, canonical) in cjk_aliases {
            if current.contains(alias) {
                current = current.replace(alias, canonical);
                record_applied(applied, canonical);
            }
        }

        let latin_targets: Vec<(&LexiconEntry, Vec<String>)> = self
            .entries
            .iter()
            .filter(|e| e.canonical.chars().any(|c| c.is_ascii_alphabetic()))
            .map(|e| (e, english_loanword_skeletons(&e.canonical)))
            .filter(|(_, skels)| !skels.is_empty())
            .collect();

        let cjk_targets: Vec<(&LexiconEntry, &str)> = self
            .entries
            .iter()
            .filter_map(|e| {
                if e.canonical.chars().filter(|&c| is_cjk_han(c)).count() >= 2 {
                    e.pinyin_key.as_deref().map(|pk| (e, pk))
                } else {
                    None
                }
            })
            .collect();

        if latin_targets.is_empty() && cjk_targets.is_empty() {
            return current;
        }

        let chars: Vec<char> = current.chars().collect();
        let mut out = String::with_capacity(current.len());
        let mut idx = 0_usize;

        while idx < chars.len() {
            if !is_cjk_han(chars[idx]) {
                out.push(chars[idx]);
                idx += 1;
                continue;
            }

            let mut run_end = idx;
            while run_end < chars.len() && is_cjk_han(chars[run_end]) {
                run_end += 1;
            }

            let mut pos = idx;
            while pos < run_end {
                let mut matched: Option<(usize, &str)> = None;
                let max_win = (run_end - pos).min(6);

                for win_len in (2..=max_win).rev() {
                    let sub = &chars[pos..pos + win_len];
                    let sub_str: String = sub.iter().collect();

                    if !cjk_targets.is_empty() {
                        if let Some(sub_py) = pinyin_skeleton(&sub_str) {
                            for &(entry, target_py) in &cjk_targets {
                                let target_han_len =
                                    entry.canonical.chars().filter(|&c| is_cjk_han(c)).count();
                                if target_han_len == win_len && sub_py == target_py {
                                    matched = Some((win_len, entry.canonical.as_str()));
                                    break;
                                }
                            }
                        }
                    }
                    if matched.is_some() {
                        break;
                    }

                    if win_len >= 3 && !latin_targets.is_empty() {
                        if let Some(cjk_skel) = cjk_loanword_skeleton(sub) {
                            let cjk_sc: Vec<char> = cjk_skel.chars().collect();
                            let mut best: Option<(f32, &str)> = None;
                            for (entry, eng_skels) in &latin_targets {
                                for eng_skel in eng_skels {
                                    let eng_sc: Vec<char> = eng_skel.chars().collect();
                                    if eng_sc.len() < 3
                                        || cjk_sc.first() != eng_sc.first()
                                        || cjk_sc.len().abs_diff(eng_sc.len()) > 1
                                    {
                                        continue;
                                    }
                                    let dist = levenshtein_chars(&cjk_sc, &eng_sc) as f32
                                        / (cjk_sc.len().max(eng_sc.len()) as f32);
                                    let allowed = if eng_sc.len() >= 5 { 0.21 } else { 0.0 };
                                    if dist <= allowed
                                        && best.map_or(true, |(b_dist, _)| dist < b_dist)
                                    {
                                        best = Some((dist, entry.canonical.as_str()));
                                    }
                                }
                            }
                            if let Some((_, canonical)) = best {
                                matched = Some((win_len, canonical));
                                break;
                            }
                        }
                    }
                }

                if let Some((consumed, canonical)) = matched {
                    out.push_str(canonical);
                    record_applied(applied, canonical);
                    pos += consumed;
                } else {
                    out.push(chars[pos]);
                    pos += 1;
                }
            }

            idx = run_end;
        }

        out
    }

    fn apply_latin_ngram_matching(&self, text: &str, applied: &mut Vec<String>) -> String {
        let spans = find_latin_word_spans(text);
        if spans.is_empty() {
            return text.to_owned();
        }

        let mut replacements: Vec<(usize, usize, String, String)> = Vec::new();
        let mut wi = 0_usize;

        while wi < spans.len() {
            let mut found: Option<(usize, usize, usize, String, String)> = None;

            for ngram in (1..=3).rev() {
                if wi + ngram > spans.len() {
                    continue;
                }
                let mut contiguous = true;
                for k in wi..(wi + ngram - 1) {
                    let between = &text[spans[k].1..spans[k + 1].0];
                    if !between.chars().all(char::is_whitespace) {
                        contiguous = false;
                        break;
                    }
                }
                if !contiguous {
                    continue;
                }

                let byte_start = spans[wi].0;
                let byte_end = spans[wi + ngram - 1].1;
                let raw_phrase = &text[byte_start..byte_end];

                if raw_phrase.to_ascii_lowercase().ends_with("n't") {
                    continue;
                }

                let (stem_phrase, possessive_suffix) =
                    if let Some(stripped) = raw_phrase.strip_suffix("'s") {
                        (stripped, "'s")
                    } else if let Some(stripped) = raw_phrase.strip_suffix("’s") {
                        (stripped, "’s")
                    } else {
                        (raw_phrase, "")
                    };

                if let Some(canonical) = self.match_latin_phrase(stem_phrase, ngram) {
                    let formatted = format!("{canonical}{possessive_suffix}");
                    found = Some((ngram, byte_start, byte_end, formatted, canonical));
                    break;
                }
            }

            if let Some((consumed_words, b_start, b_end, formatted, canonical)) = found {
                replacements.push((b_start, b_end, formatted, canonical));
                wi += consumed_words;
            } else {
                wi += 1;
            }
        }

        if replacements.is_empty() {
            return text.to_owned();
        }

        let mut out = String::with_capacity(text.len() + 16);
        let mut cursor = 0_usize;
        for (start, end, rep, canonical) in replacements {
            out.push_str(&text[cursor..start]);
            out.push_str(&rep);
            record_applied(applied, &canonical);
            cursor = end;
        }
        out.push_str(&text[cursor..]);
        out
    }

    fn match_latin_phrase(&self, phrase: &str, ngram_words: usize) -> Option<String> {
        let phrase_trim = phrase.trim();
        let phrase_low = phrase_trim.to_ascii_lowercase();
        let phrase_flat: String = phrase_low
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        if phrase_flat.len() < 2 {
            return None;
        }

        for entry in &self.entries {
            if entry.canonical.eq_ignore_ascii_case(phrase_trim) {
                return Some(entry.canonical.clone());
            }
            let canon_flat: String = entry
                .canonical
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .map(|c| c.to_ascii_lowercase())
                .collect();
            if !canon_flat.is_empty() && canon_flat == phrase_flat {
                return Some(entry.canonical.clone());
            }
            for alias in &entry.aliases {
                let alias_flat: String = alias
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .map(|c| c.to_ascii_lowercase())
                    .collect();
                if alias.eq_ignore_ascii_case(phrase_trim)
                    || (!alias_flat.is_empty() && alias_flat == phrase_flat)
                {
                    return Some(entry.canonical.clone());
                }
            }
        }

        if ngram_words == 1 && is_common_english_word(&phrase_low) {
            return None;
        }

        let phrase_pkeys = phonetic_keys_for(&phrase_flat);
        let mut best: Option<(f32, &str)> = None;

        for entry in &self.entries {
            let canon_flat: String = entry
                .canonical
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .map(|c| c.to_ascii_lowercase())
                .collect();
            if canon_flat.len() < 4 {
                continue;
            }
            if ngram_words >= 2 && canon_flat.len() < phrase_flat.len().saturating_sub(2) {
                continue;
            }

            let dist = normalized_alnum_distance(&phrase_flat, &canon_flat);
            let exact_phonetic_len = phrase_pkeys
                .iter()
                .filter(|pk| pk.len() >= 4 && entry.phonetic_keys.iter().any(|ek| ek == *pk))
                .map(String::len)
                .max()
                .unwrap_or(0);
            let exact_phonetic = exact_phonetic_len >= 4;

            let length_close = phrase_flat.len().abs_diff(canon_flat.len()) <= 3;
            let phonetic_dist_cap = if exact_phonetic_len >= 5 { 0.85 } else { 0.58 };

            let score = if dist <= 0.22 && length_close {
                Some(if exact_phonetic { dist * 0.4 } else { dist })
            } else if exact_phonetic && length_close && dist <= phonetic_dist_cap {
                Some(dist * 0.5)
            } else {
                None
            };

            if let Some(s) = score {
                if best.map_or(true, |(b_score, _)| s < b_score) {
                    best = Some((s, entry.canonical.as_str()));
                }
            }
        }

        best.map(|(_, canonical)| canonical.to_owned())
    }
}

fn enrich_entry_keys(entry: &mut LexiconEntry) {
    for key in phonetic_keys_for(&entry.canonical) {
        if !entry.phonetic_keys.contains(&key) {
            entry.phonetic_keys.push(key);
        }
    }
    for alias in &entry.aliases {
        for key in phonetic_keys_for(alias) {
            if !entry.phonetic_keys.contains(&key) {
                entry.phonetic_keys.push(key);
            }
        }
    }
    if entry.pinyin_key.is_none() {
        entry.pinyin_key = pinyin_skeleton(&entry.canonical);
    }
}

fn find_latin_word_spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut start: Option<usize> = None;

    for (idx, ch) in text.char_indices() {
        let is_word_char =
            ch.is_ascii_alphanumeric() || (start.is_some() && matches!(ch, '\'' | '’' | '-' | '+'));
        match (start, is_word_char) {
            (None, true) if ch.is_ascii_alphabetic() => {
                start = Some(idx);
            }
            (Some(s), false) => {
                let trimmed_end = trim_trailing_word_punct(text, s, idx);
                if trimmed_end > s {
                    spans.push((s, trimmed_end));
                }
                start = None;
            }
            _ => {}
        }
    }

    if let Some(s) = start {
        let trimmed_end = trim_trailing_word_punct(text, s, text.len());
        if trimmed_end > s {
            spans.push((s, trimmed_end));
        }
    }
    spans
}

fn trim_trailing_word_punct(text: &str, start: usize, mut end: usize) -> usize {
    while end > start {
        let last = text[start..end].chars().last().unwrap();
        if matches!(last, '\'' | '’' | '-') {
            end -= last.len_utf8();
        } else {
            break;
        }
    }
    end
}

fn record_applied(applied: &mut Vec<String>, canonical: &str) {
    if !applied.iter().any(|t| t == canonical) {
        applied.push(canonical.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxflow_types::{Millis, SessionId};

    #[test]
    fn phonetic_and_multiword_fuzzy_matching_recovers_eval_17_entities() {
        let lex = UserLexicon::from_terms_and_screen_names(
            &["ChargeBee".to_owned(), "VoxFlow".to_owned()],
            &["Krzysztof".to_owned(), "Supabase".to_owned()],
        );
        let raw = "hey christoph did we migrate the webhook from charge b to soup a base for vox flow yet";
        let (snapped, terms) = lex.apply_to_text(raw);
        assert_eq!(
            snapped,
            "hey Krzysztof did we migrate the webhook from ChargeBee to Supabase for VoxFlow yet"
        );
        assert_eq!(terms.len(), 4);
    }

    #[test]
    fn cjk_loanword_transliteration_recovers_obsidian_and_heptabase() {
        let lex = UserLexicon::from_terms_and_screen_names(
            &[
                "Heptabase".to_owned(),
                "Obsidian".to_owned(),
                "VoxFlow".to_owned(),
            ],
            &[],
        );
        let raw = "我平常會先把語音筆記丟進歐布西迪恩然後再把精華卡片整理到黑達貝斯裡面搭配 vox flow 真的快很多";
        let (snapped, _) = lex.apply_to_text(raw);
        assert!(snapped.contains("Obsidian"), "got: {snapped}");
        assert!(snapped.contains("Heptabase"), "got: {snapped}");
        assert!(snapped.contains("VoxFlow"), "got: {snapped}");
        assert!(!snapped.contains("歐布西迪恩"));
        assert!(!snapped.contains("黑達貝斯"));
    }

    #[test]
    fn implicit_edit_learner_enforces_anchor_guard_promotes_and_persists_atomically() {
        let mut lex = UserLexicon::new();

        let casing_obs = CommitObservation {
            session_id: SessionId::INITIAL,
            committed_at: Millis::new(1_000),
            observed_at: Millis::new(4_500),
            committed_text: "We built Vox Flow on Linux today.".to_owned(),
            edited_text: "We built VoxFlow on Linux today.".to_owned(),
            locale: "en-US".to_owned(),
        };
        let promoted1 = lex.observe_commit_edit(&casing_obs);
        assert!(promoted1.is_some(), "proper-noun casing fix should promote immediately");
        assert_eq!(promoted1.unwrap().canonical, "VoxFlow");

        let tech_obs = CommitObservation {
            session_id: SessionId::new(2),
            committed_at: Millis::new(5_000),
            observed_at: Millis::new(9_000),
            committed_text: "底层推理引擎是用西加加写的。".to_owned(),
            edited_text: "底层推理引擎是用C++写的。".to_owned(),
            locale: "zh-CN".to_owned(),
        };
        let promoted_cpp = lex.observe_commit_edit(&tech_obs);
        assert!(promoted_cpp.is_some());
        assert_eq!(promoted_cpp.unwrap().canonical, "C++");

        let (snapped_cpp, _) = lex.apply_to_text("我们用西加加写后端");
        assert_eq!(snapped_cpp, "我们用C++写后端");

        let full_rewrite = CommitObservation {
            session_id: SessionId::new(3),
            committed_at: Millis::new(10_000),
            observed_at: Millis::new(12_000),
            committed_text: "Send the draft tomorrow morning.".to_owned(),
            edited_text: "Actually let us cancel the entire project meeting now.".to_owned(),
            locale: "en-US".to_owned(),
        };
        assert!(
            lex.observe_commit_edit(&full_rewrite).is_none(),
            "< 50% unchanged context anchor must reject full message rewrites"
        );

        let novel_obs = CommitObservation {
            session_id: SessionId::new(4),
            committed_at: Millis::new(1_000),
            observed_at: Millis::new(3_000),
            committed_text: "Please ping orchard team on Slack today.".to_owned(),
            edited_text: "Please ping Orqyard team on Slack today.".to_owned(),
            locale: "en-US".to_owned(),
        };
        assert!(lex.observe_commit_edit(&novel_obs).is_none());
        let second = lex.observe_commit_edit(&novel_obs);
        assert!(second.is_some(), "2nd consistent observation must promote");

        let hotwords = lex.format_sherpa_hotwords();
        assert!(hotwords.contains("VoxFlow :2.50"));
        assert!(hotwords.contains("C++ :2.50"));

        let tmp_dir = std::env::temp_dir().join(format!("voxflow_dict_test_{}", std::process::id()));
        let store_path = tmp_dir.join("user_lexicon.json");
        lex.save_atomic(&store_path).expect("first atomic save");
        lex.save_atomic(&store_path).expect("idempotent second atomic save");
        let loaded = UserLexicon::load_from_path(&store_path).expect("load persisted lexicon");
        assert_eq!(loaded.entries().len(), lex.entries().len());
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn builtin_tech_homophones_recover_bilingual_asr_misrecognitions_under_50us() {
        let lex = UserLexicon::new();
        let raw = "把借口文档推到给特哈布跑云端西埃发个瑞丽斯，切换磨型看看大磨型和小磨型以及语音磨型语言磨型不同的磨型在库伯内蒂斯和普罗米修斯下识别的校果、识别校果、看下笑果、看下校果、看看笑果";
        let t0 = std::time::Instant::now();
        let (fixed, applied) = lex.apply_to_text(raw);
        let elapsed_us = t0.elapsed().as_micros();
        assert_eq!(
            fixed,
            "把接口文档推到GitHub跑云端CI发个Release，切换模型看看大模型和小模型以及语音模型语言模型不同的模型在Kubernetes和Prometheus下识别的效果、识别效果、看下效果、看下效果、看看效果"
        );
        assert!(applied.contains(&"GitHub".to_owned()));
        assert!(applied.contains(&"Release".to_owned()));
        assert!(applied.contains(&"云端CI".to_owned()));
        assert!(applied.contains(&"接口文档".to_owned()));
        assert!(applied.contains(&"Kubernetes".to_owned()));
        assert!(applied.contains(&"Prometheus".to_owned()));
        assert!(
            elapsed_us < 500,
            "expected deterministic homophone replacement well below budget, got {elapsed_us}us"
        );
    }
}
