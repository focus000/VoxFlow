use voxflow_types::LexiconEntry;

/// Default ultra-sensitive Silero VAD speech probability floor (`0.20`) below which an entire
/// audio segment is classified as non-speech (`Voxt speechFree`, issue `#5224`).
pub const DEFAULT_SPEECH_FREE_FLOOR: f32 = 0.20;

/// Returns true when the maximum VAD speech probability across an audio segment falls below
/// `speech_floor`, suppressing phantom `"Okay."` / `"Thank you."` / dictionary-echo hallucinations.
pub fn is_speech_free(max_speech_probability: f32, speech_floor: f32) -> bool {
    !max_speech_probability.is_finite() || max_speech_probability < speech_floor
}

fn is_sentence_boundary(ch: char) -> bool {
    matches!(ch, '.' | '。' | '!' | '！' | '?' | '？' | '\n')
}

fn is_list_or_clause_punct(ch: char) -> bool {
    matches!(
        ch,
        ',' | '，' | '、' | ';' | '；' | ':' | '：' | '.' | '。' | '!' | '！' | '?' | '？'
    ) || ch.is_whitespace()
}

fn collect_hotword_terms(lexicon: &[LexiconEntry]) -> Vec<String> {
    let mut terms = Vec::new();
    for entry in lexicon {
        let c = entry.canonical.trim();
        if !c.is_empty() {
            terms.push(c.to_lowercase());
        }
        for alias in &entry.aliases {
            let a = alias.trim();
            if !a.is_empty() {
                terms.push(a.to_lowercase());
            }
        }
    }
    terms.sort_by(|a, b| b.len().cmp(&a.len()));
    terms.dedup();
    terms
}

fn is_composed_exclusively_of_hotwords<'a>(
    clause: &'a str,
    lower_terms: &[String],
) -> Option<Vec<String>> {
    if lower_terms.is_empty() {
        return None;
    }
    let trimmed = clause.trim_matches(is_list_or_clause_punct);
    if trimmed.is_empty() {
        return None;
    }

    let lower_clause = trimmed.to_lowercase();
    let mut cursor = 0usize;
    let mut matched = Vec::new();

    while cursor < lower_clause.len() {
        let rest = &lower_clause[cursor..];
        let skip: usize = rest
            .chars()
            .take_while(|&ch| is_list_or_clause_punct(ch))
            .map(char::len_utf8)
            .sum();
        cursor += skip;
        if cursor >= lower_clause.len() {
            break;
        }

        let target = &lower_clause[cursor..];
        let mut found: Option<&String> = None;
        for term in lower_terms {
            if target.starts_with(term.as_str()) {
                let after_idx = term.len();
                let boundary_ok = if after_idx >= target.len() {
                    true
                } else {
                    let next_ch = target[after_idx..].chars().next().unwrap_or(' ');
                    let term_is_ascii = term.is_ascii();
                    !term_is_ascii || !next_ch.is_ascii_alphanumeric()
                };
                if boundary_ok {
                    found = Some(term);
                    break;
                }
            }
        }

        match found {
            Some(term) => {
                matched.push(term.clone());
                cursor += term.len();
            }
            None => return None,
        }
    }

    if matched.is_empty() {
        None
    } else {
        Some(matched)
    }
}

/// Splits `transcript` into `(kept_prefix, echoed_tail, matched_terms)` when either the entire
/// transcript or its final sentence consists exclusively of dictionary hotwords and list punctuation.
pub fn detect_hotword_echo_tail<'a>(
    transcript: &'a str,
    lexicon: &[LexiconEntry],
) -> Option<(&'a str, &'a str, Vec<String>)> {
    let trimmed = transcript.trim();
    if trimmed.is_empty() || lexicon.is_empty() {
        return None;
    }
    let lower_terms = collect_hotword_terms(lexicon);
    if lower_terms.is_empty() {
        return None;
    }

    if let Some(matched) = is_composed_exclusively_of_hotwords(trimmed, &lower_terms) {
        return Some(("", trimmed, matched));
    }

    let without_final_punct = trimmed.trim_end_matches(is_sentence_boundary);
    if let Some((idx, ch)) = without_final_punct
        .char_indices()
        .rev()
        .find(|&(_, c)| is_sentence_boundary(c))
    {
        let split_at = idx + ch.len_utf8();
        let prefix = trimmed[..split_at].trim_end();
        let tail = trimmed[split_at..].trim();
        if !tail.is_empty() {
            if let Some(matched) = is_composed_exclusively_of_hotwords(tail, &lower_terms) {
                return Some((prefix, tail, matched));
            }
        }
    }

    None
}

/// Implements Voxt's `trimEcho` anti-hallucination guard (`internal/omni/echo.go`, issue `#24`):
/// when a transcript ends with a sentence composed exclusively of dictionary hotwords, verifies
/// those terms against an unbiased context-free decode and strips the echoed tail unless confirmed.
pub fn verify_and_trim_echo<F>(
    transcript: &str,
    lexicon: &[LexiconEntry],
    unbiased_decode_fn: F,
) -> String
where
    F: FnOnce() -> Option<String>,
{
    let Some((prefix, _tail, matched_terms)) = detect_hotword_echo_tail(transcript, lexicon) else {
        return transcript.to_owned();
    };

    let Some(unbiased_raw) = unbiased_decode_fn() else {
        return prefix.to_owned();
    };

    let unbiased_lower = unbiased_raw.to_lowercase();
    let confirmed_in_audio = matched_terms
        .iter()
        .all(|term| unbiased_lower.contains(term.as_str()));

    if confirmed_in_audio {
        transcript.to_owned()
    } else {
        prefix.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_free_rejects_silence_and_accepts_soft_speech() {
        assert!(is_speech_free(0.02, DEFAULT_SPEECH_FREE_FLOOR));
        assert!(is_speech_free(0.19, DEFAULT_SPEECH_FREE_FLOOR));
        assert!(!is_speech_free(0.21, DEFAULT_SPEECH_FREE_FLOOR));
        assert!(!is_speech_free(0.85, DEFAULT_SPEECH_FREE_FLOOR));
    }

    #[test]
    fn trim_echo_strips_unconfirmed_dictionary_tail_and_preserves_confirmed_speech() {
        let lexicon = vec![
            LexiconEntry::simple("VoxFlow"),
            LexiconEntry::simple("CoreML"),
            LexiconEntry::simple("ncnn"),
        ];

        let hallucinated = "Please send the summary tomorrow. VoxFlow, CoreML, ncnn.";
        let stripped = verify_and_trim_echo(hallucinated, &lexicon, || {
            Some("Please send the summary tomorrow.".to_owned())
        });
        assert_eq!(stripped, "Please send the summary tomorrow.");

        let genuine = "VoxFlow, CoreML";
        let preserved = verify_and_trim_echo(genuine, &lexicon, || {
            Some("voxflow coreml".to_owned())
        });
        assert_eq!(preserved, "VoxFlow, CoreML");
    }
}
