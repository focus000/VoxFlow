use serde::{Deserialize, Serialize};

/// Levenshtein edit-distance breakdown and accuracy percentage (`(100.0 - error_rate_pct).clamp(0.0, 100.0)`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextErrorScore {
    pub substitutions: usize,
    pub insertions: usize,
    pub deletions: usize,
    pub ref_len: usize,
    pub error_rate_pct: f64,
    pub accuracy_pct: f64,
}

impl TextErrorScore {
    /// Total edit operations (`substitutions + insertions + deletions`).
    pub const fn total_edits(&self) -> usize {
        self.substitutions + self.insertions + self.deletions
    }

    /// Computes a [`TextErrorScore`] from normalized reference and hypothesis token slices.
    pub fn from_tokens(reference: &[String], hypothesis: &[String]) -> Self {
        let m = reference.len();
        let n = hypothesis.len();
        if m == 0 {
            let error_rate_pct = if n == 0 { 0.0 } else { 100.0 };
            return Self {
                substitutions: 0,
                insertions: n,
                deletions: 0,
                ref_len: 0,
                error_rate_pct,
                accuracy_pct: 100.0 - error_rate_pct,
            };
        }

        let mut prev: Vec<(usize, usize, usize, usize)> = (0..=n)
            .map(|j| (j, 0, j, 0))
            .collect();
        let mut curr = vec![(0, 0, 0, 0); n + 1];

        for (i, ref_tok) in reference.iter().enumerate() {
            curr[0] = (i + 1, 0, 0, i + 1);
            for (j, hyp_tok) in hypothesis.iter().enumerate() {
                if ref_tok == hyp_tok {
                    curr[j + 1] = prev[j];
                } else {
                    let sub = (prev[j].0 + 1, prev[j].1 + 1, prev[j].2, prev[j].3);
                    let del = (prev[j + 1].0 + 1, prev[j + 1].1, prev[j + 1].2, prev[j + 1].3 + 1);
                    let ins = (curr[j].0 + 1, curr[j].1, curr[j].2 + 1, curr[j].3);
                    let mut best = sub;
                    if del.0 < best.0 {
                        best = del;
                    }
                    if ins.0 < best.0 {
                        best = ins;
                    }
                    curr[j + 1] = best;
                }
            }
            core::mem::swap(&mut prev, &mut curr);
        }

        let (edits, substitutions, insertions, deletions) = prev[n];
        let error_rate_pct = ((edits as f64) * 100.0) / (m as f64);
        let accuracy_pct = (100.0 - error_rate_pct).clamp(0.0, 100.0);

        Self {
            substitutions,
            insertions,
            deletions,
            ref_len: m,
            error_rate_pct,
            accuracy_pct,
        }
    }
}

/// Complete per-utterance CER, WER, mixed CJK-Latin MER, Zero-Edit flag, and optional Verbatim MER.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UtteranceEvalMetrics {
    pub cer: TextErrorScore,
    pub wer: TextErrorScore,
    pub mer: TextErrorScore,
    pub zero_edit: bool,
    pub verbatim_mer: Option<TextErrorScore>,
}

/// Returns `true` when `c` is a CJK Unified Ideograph, Kana, or Hangul syllable/jamo counted as 1 MER token.
pub const fn is_cjk_or_east_asian_scalar(c: char) -> bool {
    matches!(
        c,
        '\u{4E00}'..='\u{9FFF}'
            | '\u{3400}'..='\u{4DBF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{20000}'..='\u{323AF}'
            | '\u{3040}'..='\u{309F}'
            | '\u{30A0}'..='\u{30FF}'
            | '\u{31F0}'..='\u{31FF}'
            | '\u{FF66}'..='\u{FF9F}'
            | '\u{AC00}'..='\u{D7AF}'
            | '\u{1100}'..='\u{11FF}'
            | '\u{3130}'..='\u{318F}'
    )
}

fn normalize_scalar(c: char) -> char {
    match c {
        '\u{3000}' => ' ',
        '\u{2018}' | '\u{2019}' | '\u{02BC}' => '\'',
        '\u{FF01}'..='\u{FF5E}' => char::from_u32((c as u32) - 0xFEE0).unwrap_or(c),
        _ => c,
    }
}

/// Mixed CJK-character + Latin-word tokenizer normalizing Unicode punctuation, fullwidth ASCII, whitespace, and case.
pub fn tokenize_mixed_cjk_latin(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().map(normalize_scalar).collect();
    let mut tokens = Vec::new();
    let mut word = String::new();
    let len = chars.len();
    let mut i = 0;

    while i < len {
        let c = chars[i];
        if is_cjk_or_east_asian_scalar(c) {
            if !word.is_empty() {
                tokens.push(core::mem::take(&mut word));
            }
            tokens.push(c.to_string());
            i += 1;
            continue;
        }

        if c.is_alphanumeric() {
            for lc in c.to_lowercase() {
                word.push(lc);
            }
            i += 1;
            continue;
        }

        if c == '\''
            && !word.is_empty()
            && i + 1 < len
            && chars[i - 1].is_alphabetic()
            && chars[i + 1].is_alphabetic()
        {
            word.push('\'');
            i += 1;
            continue;
        }

        if c == ','
            && !word.is_empty()
            && i + 3 < len
            && chars[i - 1].is_ascii_digit()
            && chars[i + 1].is_ascii_digit()
            && chars[i + 2].is_ascii_digit()
            && chars[i + 3].is_ascii_digit()
        {
            i += 1;
            continue;
        }

        if !word.is_empty() {
            tokens.push(core::mem::take(&mut word));
        }
        i += 1;
    }

    if !word.is_empty() {
        tokens.push(word);
    }
    tokens
}

/// Punctuation- and case-normalized Unicode scalar character tokenizer for CER.
pub fn tokenize_normalized_chars(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.chars() {
        let c = normalize_scalar(raw);
        if is_cjk_or_east_asian_scalar(c) {
            out.push(c.to_string());
        } else if c.is_alphanumeric() {
            for lc in c.to_lowercase() {
                out.push(lc.to_string());
            }
        }
    }
    out
}

/// Punctuation- and case-normalized whitespace word tokenizer for WER.
pub fn tokenize_normalized_words(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().map(normalize_scalar).collect();
    let mut tokens = Vec::new();
    let mut word = String::new();
    let len = chars.len();

    for i in 0..len {
        let c = chars[i];
        if c.is_alphanumeric() || is_cjk_or_east_asian_scalar(c) {
            for lc in c.to_lowercase() {
                word.push(lc);
            }
        } else if c == '\''
            && !word.is_empty()
            && i + 1 < len
            && chars[i - 1].is_alphabetic()
            && chars[i + 1].is_alphabetic()
        {
            word.push('\'');
        } else if c == ','
            && !word.is_empty()
            && i + 3 < len
            && chars[i - 1].is_ascii_digit()
            && chars[i + 1].is_ascii_digit()
            && chars[i + 2].is_ascii_digit()
            && chars[i + 3].is_ascii_digit()
        {
        } else if !word.is_empty() {
            tokens.push(core::mem::take(&mut word));
        }
    }
    if !word.is_empty() {
        tokens.push(word);
    }
    tokens
}

/// Computes Mixed Error Rate (`MER`) between `reference` and `hypothesis`.
pub fn compute_mer(reference: &str, hypothesis: &str) -> TextErrorScore {
    let ref_toks = tokenize_mixed_cjk_latin(reference);
    let hyp_toks = tokenize_mixed_cjk_latin(hypothesis);
    TextErrorScore::from_tokens(&ref_toks, &hyp_toks)
}

/// Computes Character Error Rate (`CER`) between `reference` and `hypothesis`.
pub fn compute_cer(reference: &str, hypothesis: &str) -> TextErrorScore {
    let ref_toks = tokenize_normalized_chars(reference);
    let hyp_toks = tokenize_normalized_chars(hypothesis);
    TextErrorScore::from_tokens(&ref_toks, &hyp_toks)
}

/// Computes Word Error Rate (`WER`) between `reference` and `hypothesis`.
pub fn compute_wer(reference: &str, hypothesis: &str) -> TextErrorScore {
    let ref_toks = tokenize_normalized_words(reference);
    let hyp_toks = tokenize_normalized_words(hypothesis);
    TextErrorScore::from_tokens(&ref_toks, &hyp_toks)
}

/// Request payload for instant `< 0.1 ms` text-only ground-truth re-scoring across FFI/UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScoreTextRequest {
    pub hypothesis: String,
    pub expected_ref: String,
    #[serde(default)]
    pub raw_transcript: Option<String>,
    #[serde(default)]
    pub verbatim_ref: Option<String>,
}

/// Scores a single hypothesis against `expected_ref` and an optional `verbatim_ref`.
pub fn score_utterance(
    hypothesis: &str,
    expected_ref: &str,
    verbatim_ref: Option<&str>,
) -> UtteranceEvalMetrics {
    let cer = compute_cer(expected_ref, hypothesis);
    let wer = compute_wer(expected_ref, hypothesis);
    let mer = compute_mer(expected_ref, hypothesis);
    let zero_edit = if mer.ref_len > 0 {
        mer.total_edits() == 0
    } else {
        mer.insertions == 0 && hypothesis.trim().is_empty()
    };
    let verbatim_mer = verbatim_ref.map(|vref| compute_mer(vref, hypothesis));
    UtteranceEvalMetrics {
        cer,
        wer,
        mer,
        zero_edit,
        verbatim_mer,
    }
}

/// Scores both stages of an `(ASR raw_transcript, polished_transcript)` pair against `expected_polished_ref`
/// and optional acoustic `verbatim_ref` (falling back to `expected_polished_ref` for single-ref corpora).
pub fn score_pipeline_utterance(
    raw_transcript: &str,
    polished_transcript: &str,
    expected_polished_ref: &str,
    verbatim_ref: Option<&str>,
) -> UtteranceEvalMetrics {
    let cer = compute_cer(expected_polished_ref, polished_transcript);
    let wer = compute_wer(expected_polished_ref, polished_transcript);
    let mer = compute_mer(expected_polished_ref, polished_transcript);
    let zero_edit = if mer.ref_len > 0 {
        mer.total_edits() == 0
    } else {
        mer.insertions == 0 && polished_transcript.trim().is_empty()
    };
    let acoustic_ref = verbatim_ref.unwrap_or(expected_polished_ref);
    let verbatim_mer = Some(compute_mer(acoustic_ref, raw_transcript));
    UtteranceEvalMetrics {
        cer,
        wer,
        mer,
        zero_edit,
        verbatim_mer,
    }
}
