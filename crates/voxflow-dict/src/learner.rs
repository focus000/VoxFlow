use voxflow_types::{CommitObservation, Millis};

use crate::pinyin::is_cjk_han;

/// Extracted candidate user correction `(misheard_span, corrected_span)` from a post-commit edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LearnedDiffCandidate {
    pub misheard: String,
    pub corrected: String,
    pub immediate_promote: bool,
}

/// Analyzes a [`CommitObservation`] within the 15-second watch window, enforcing the
/// `>= 50%` unchanged surrounding context-anchor guard before extracting a token replacement.
pub fn extract_implicit_edit_candidate(obs: &CommitObservation) -> Option<LearnedDiffCandidate> {
    if obs.observed_at.elapsed_since(obs.committed_at) > Millis::LEXICON_WATCH_WINDOW {
        return None;
    }

    let orig_trimmed = obs.committed_text.trim();
    let edit_trimmed = obs.edited_text.trim();
    if orig_trimmed.is_empty() || edit_trimmed.is_empty() || orig_trimmed == edit_trimmed {
        return None;
    }

    let orig_tokens = segment_for_diff(orig_trimmed);
    let edit_tokens = segment_for_diff(edit_trimmed);
    if orig_tokens.is_empty() || edit_tokens.is_empty() {
        return None;
    }

    let mut prefix_len = 0_usize;
    while prefix_len < orig_tokens.len()
        && prefix_len < edit_tokens.len()
        && orig_tokens[prefix_len] == edit_tokens[prefix_len]
    {
        prefix_len += 1;
    }

    let mut orig_end = orig_tokens.len();
    let mut edit_end = edit_tokens.len();
    while orig_end > prefix_len
        && edit_end > prefix_len
        && orig_tokens[orig_end - 1] == edit_tokens[edit_end - 1]
    {
        orig_end -= 1;
        edit_end -= 1;
    }

    let unchanged_count = prefix_len + (orig_tokens.len() - orig_end);
    if unchanged_count * 2 < orig_tokens.len() {
        return None;
    }

    let orig_slice = &orig_tokens[prefix_len..orig_end];
    let edit_slice = &edit_tokens[prefix_len..edit_end];
    if orig_slice.is_empty() || edit_slice.is_empty() {
        return None;
    }

    let misheard = join_diff_tokens(orig_slice);
    let corrected = join_diff_tokens(edit_slice);
    let misheard = misheard.trim().to_owned();
    let corrected = corrected.trim().to_owned();

    if misheard.is_empty()
        || corrected.is_empty()
        || misheard == corrected
        || corrected.split_whitespace().count() > 4
        || corrected.chars().count() > 28
    {
        return None;
    }

    if corrected.chars().all(|c| c.is_ascii_digit() || c.is_ascii_punctuation())
        && !corrected.chars().any(|c| c.is_ascii_alphabetic())
    {
        return None;
    }

    let immediate_promote = is_proper_casing_or_tech_fix(&misheard, &corrected);

    Some(LearnedDiffCandidate {
        misheard,
        corrected,
        immediate_promote,
    })
}

fn is_proper_casing_or_tech_fix(misheard: &str, corrected: &str) -> bool {
    let mis_flat: String = misheard
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    let cor_flat: String = corrected
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();

    if !mis_flat.is_empty() && mis_flat == cor_flat {
        return true;
    }

    let has_internal_upper = corrected
        .chars()
        .skip(1)
        .any(|c| c.is_ascii_uppercase());
    let has_tech_symbol = corrected.contains("++")
        || corrected.contains('#')
        || corrected.contains('_')
        || corrected.contains('-');
    let misheard_has_cjk = misheard.chars().any(is_cjk_han);
    let corrected_has_ascii_alpha = corrected.chars().any(|c| c.is_ascii_alphabetic());

    has_internal_upper || has_tech_symbol || (misheard_has_cjk && corrected_has_ascii_alpha)
}

fn segment_for_diff(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current_ascii = String::new();

    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '+' | '#' | '_' | '-' | '\'') {
            current_ascii.push(ch);
        } else {
            if !current_ascii.is_empty() {
                tokens.push(core::mem::take(&mut current_ascii));
            }
            if !ch.is_whitespace() {
                tokens.push(ch.to_string());
            }
        }
    }
    if !current_ascii.is_empty() {
        tokens.push(current_ascii);
    }
    tokens
}

fn join_diff_tokens(tokens: &[String]) -> String {
    let mut out = String::new();
    for (idx, tok) in tokens.iter().enumerate() {
        if idx > 0 {
            let prev = &tokens[idx - 1];
            let prev_ascii = prev.chars().last().map(|c| c.is_ascii_alphanumeric()).unwrap_or(false);
            let cur_ascii = tok.chars().next().map(|c| c.is_ascii_alphanumeric()).unwrap_or(false);
            if prev_ascii && cur_ascii {
                out.push(' ');
            }
        }
        out.push_str(tok);
    }
    out
}
