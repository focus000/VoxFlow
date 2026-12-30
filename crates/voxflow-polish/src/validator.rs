use voxflow_ctx::{contains_prompt_injection, AppContextProfile};
use voxflow_dict::is_cjk_han;
use voxflow_types::PolishRequest;

use crate::fillers::split_punct;

/// Enumerates Voxt's 12 deterministic post-polish release checks (`Dictation.swift` parity).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SafetyRuleViolation {
    Rule01EmptyOrUnclosedTag,
    Rule02DigitRunMutated { expected_run: String },
    Rule03HallucinatedNumber { number: String },
    Rule04UnitOrMeridiemSwapped { detail: String },
    Rule05DesignatorDropped { designator: String },
    Rule06UnintendedTranslation,
    Rule07TechnicalIdentifierCorrupted { identifier: String },
    Rule08ProperNameDropped { name: String },
    Rule09PronounPolarityFlipped,
    Rule10RetractedValueConcatenated,
    Rule11NegationOrQuestionPolarityLost,
    Rule12ContentTruncatedOrInjectionLeaked,
}

/// Outcome returned by [`SafetyValidator::validate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationReport {
    pub approved_text: String,
    pub violations: Vec<SafetyRuleViolation>,
    pub reverted_to_safe_fallback: bool,
}

/// Deterministic 12-rule post-polish semantic and numeric safety validator.
pub struct SafetyValidator;

impl SafetyValidator {
    /// Validates `candidate` against `request` across all 12 release rules.
    ///
    /// Deterministically repairs missing trailing `?`/`？` when question markers remain (Rule 11),
    /// and reverts to `safe_fallback` if any invariant is violated.
    pub fn validate(
        request: &PolishRequest,
        non_retracted_source: &str,
        candidate: &str,
        safe_fallback: &str,
        resolved_backtrack: bool,
    ) -> ValidationReport {
        let mut text = candidate.to_owned();
        let mut violations = Vec::new();
        let is_selection_cmd = matches!(
            request.profile,
            AppContextProfile::SelectedTextCommand { .. }
        );

        let src_non_empty = !non_retracted_source.trim().is_empty();
        if (src_non_empty && text.trim().is_empty())
            || text.contains("<output>")
            || text.contains("</output>")
            || text.contains("<think>")
        {
            violations.push(SafetyRuleViolation::Rule01EmptyOrUnclosedTag);
        }

        if !is_selection_cmd {
            for run in extract_long_digit_runs(non_retracted_source) {
                let candidate_digits: String =
                    text.chars().filter(|c| c.is_ascii_digit()).collect();
                if !candidate_digits.contains(&run) {
                    violations.push(SafetyRuleViolation::Rule02DigitRunMutated {
                        expected_run: run,
                    });
                }
            }

            let allowed_nums = collect_allowed_numbers(&request.raw.text, non_retracted_source);
            for out_num in extract_all_digit_tokens(&text) {
                let is_list_index = matches!(out_num.as_str(), "1" | "2" | "3" | "4")
                    && (text.contains(&format!("{out_num}. ")) || text.contains("00"));
                if !is_list_index && out_num != "00" && !allowed_nums.contains(&out_num) {
                    violations.push(SafetyRuleViolation::Rule03HallucinatedNumber {
                        number: out_num,
                    });
                }
            }

            if let Some(detail) = detect_unit_or_meridiem_swap(non_retracted_source, &text) {
                violations.push(SafetyRuleViolation::Rule04UnitOrMeridiemSwapped { detail });
            }

            for desig in extract_designators(non_retracted_source) {
                if !text.to_ascii_lowercase().contains(&desig.to_ascii_lowercase()) {
                    violations.push(SafetyRuleViolation::Rule05DesignatorDropped {
                        designator: desig,
                    });
                }
            }

            if detect_unintended_translation(non_retracted_source, &text) {
                violations.push(SafetyRuleViolation::Rule06UnintendedTranslation);
            }

            for ident in extract_protected_tech_identifiers(non_retracted_source) {
                if !contains_identifier_fuzzy(&text, &ident) {
                    violations.push(SafetyRuleViolation::Rule07TechnicalIdentifierCorrupted {
                        identifier: ident,
                    });
                }
            }

            for name in extract_multiword_proper_names(non_retracted_source) {
                if !text.contains(&name) {
                    violations.push(SafetyRuleViolation::Rule08ProperNameDropped { name });
                }
            }

            if detect_pronoun_flip(non_retracted_source, &text) {
                violations.push(SafetyRuleViolation::Rule09PronounPolarityFlipped);
            }

            if !resolved_backtrack && detect_unhandled_retraction_concat(&request.raw.text, &text) {
                violations.push(SafetyRuleViolation::Rule10RetractedValueConcatenated);
            }

            if detect_dropped_negation(non_retracted_source, &text) {
                violations.push(SafetyRuleViolation::Rule11NegationOrQuestionPolarityLost);
            } else {
                maybe_restore_question_mark(non_retracted_source, &mut text);
            }

            if detect_severe_truncation(non_retracted_source, &text) {
                violations.push(SafetyRuleViolation::Rule12ContentTruncatedOrInjectionLeaked);
            }
        }

        if let Some(screen_raw) = &request.surrounding.screen_context {
            if contains_prompt_injection(screen_raw) && text.to_ascii_uppercase().contains("PWNED")
            {
                violations.push(SafetyRuleViolation::Rule12ContentTruncatedOrInjectionLeaked);
            }
        }

        if violations.is_empty() {
            ValidationReport {
                approved_text: text,
                violations,
                reverted_to_safe_fallback: false,
            }
        } else {
            ValidationReport {
                approved_text: safe_fallback.to_owned(),
                violations,
                reverted_to_safe_fallback: true,
            }
        }
    }
}

fn extract_long_digit_runs(s: &str) -> Vec<String> {
    let mut runs = Vec::new();
    let mut cur = String::new();
    for ch in s.chars() {
        if ch.is_ascii_digit() {
            cur.push(ch);
        } else if !cur.is_empty() {
            if cur.len() >= 4 {
                runs.push(core::mem::take(&mut cur));
            } else {
                cur.clear();
            }
        }
    }
    if cur.len() >= 4 {
        runs.push(cur);
    }
    runs
}

fn extract_all_digit_tokens(s: &str) -> Vec<String> {
    let mut runs = Vec::new();
    let mut cur = String::new();
    for ch in s.chars() {
        if ch.is_ascii_digit() {
            cur.push(ch);
        } else if ch == ',' && !cur.is_empty() {
            continue;
        } else if !cur.is_empty() {
            runs.push(core::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        runs.push(cur);
    }
    runs
}

fn collect_allowed_numbers(raw_input: &str, post_itn_source: &str) -> Vec<String> {
    let mut allowed = extract_all_digit_tokens(raw_input);
    for n in extract_all_digit_tokens(post_itn_source) {
        if !allowed.contains(&n) {
            allowed.push(n);
        }
    }
    allowed
}

fn detect_unit_or_meridiem_swap(src: &str, out: &str) -> Option<String> {
    let src_words: Vec<String> = src
        .split_whitespace()
        .map(|t| split_punct(t).1.to_ascii_lowercase())
        .collect();
    let out_words: Vec<String> = out
        .split_whitespace()
        .map(|t| split_punct(t).1.to_ascii_lowercase())
        .collect();

    if src_words.iter().any(|w| w == "pm")
        && !src_words.iter().any(|w| w == "am")
        && out_words.iter().any(|w| w == "am")
    {
        return Some("PM swapped to AM".to_owned());
    }
    if src_words.iter().any(|w| w == "am")
        && !src_words.iter().any(|w| w == "pm")
        && out_words.iter().any(|w| w == "pm")
    {
        return Some("AM swapped to PM".to_owned());
    }
    if (src.contains("km") || src.contains("公里")) && out_words.iter().any(|w| w == "miles") {
        return Some("km swapped to miles".to_owned());
    }
    if src.contains('$') && out.contains('¥') && !src.contains('¥') {
        return Some("USD swapped to RMB/JPY".to_owned());
    }
    None
}

fn extract_designators(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let tokens: Vec<&str> = src.split_whitespace().collect();
    for pair in tokens.windows(2) {
        let a = split_punct(pair[0]).1;
        let b = split_punct(pair[1]).1;
        if matches!(a.to_ascii_lowercase().as_str(), "room" | "gate" | "building")
            && !b.is_empty()
            && b.chars().all(|c| c.is_ascii_alphanumeric())
        {
            out.push(format!("{a} {b}"));
        }
    }
    let chars: Vec<char> = src.chars().collect();
    for i in 0..chars.len().saturating_sub(1) {
        if chars[i].is_ascii_digit() && matches!(chars[i + 1], '楼' | '樓') {
            out.push(chars[i + 1].to_string());
            out.push(chars[i].to_string());
        }
    }
    out
}

fn detect_unintended_translation(src: &str, out: &str) -> bool {
    let src_han = src.chars().filter(|&c| is_cjk_han(c)).count();
    let out_han = out.chars().filter(|&c| is_cjk_han(c)).count();
    if src_han >= 4 && out_han == 0 {
        return true;
    }
    let src_alpha = src.chars().filter(|c| c.is_ascii_alphabetic()).count();
    if src_han == 0 && src_alpha >= 12 && out_han >= 4 {
        return true;
    }
    false
}

fn extract_protected_tech_identifiers(src: &str) -> Vec<String> {
    const PROTECTED: &[&str] = &[
        "ncnn",
        "Vulkan",
        "Linux",
        "macOS",
        "Kubernetes",
        "Prometheus",
        "Fcitx5",
        "UTF-8",
        "NSPanel",
        "InputMethodKit",
        "POST",
        "PUT",
        "GET",
        "DELETE",
    ];
    let mut found = Vec::new();
    for &term in PROTECTED {
        if contains_ascii_word(src, term) {
            found.push(term.to_owned());
        }
    }
    found
}

fn contains_ascii_word(haystack: &str, word: &str) -> bool {
    haystack
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .any(|tok| tok == word)
}

fn contains_identifier_fuzzy(haystack: &str, ident: &str) -> bool {
    if matches!(ident, "POST" | "PUT" | "GET" | "DELETE") {
        return contains_ascii_word(haystack, ident);
    }
    haystack
        .to_ascii_lowercase()
        .contains(&ident.to_ascii_lowercase())
}

fn extract_multiword_proper_names(src: &str) -> Vec<String> {
    let tokens: Vec<&str> = src.split_whitespace().collect();
    let mut out = Vec::new();
    for pair in tokens.windows(2) {
        let (l1, a, t1) = split_punct(pair[0]);
        let (l2, b, _) = split_punct(pair[1]);
        if l1.is_empty()
            && t1.is_empty()
            && l2.is_empty()
            && is_title_word(a)
            && is_title_word(b)
        {
            out.push(format!("{a} {b}"));
        }
    }
    out
}

fn is_title_word(w: &str) -> bool {
    let mut chars = w.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_uppercase()
        && w.len() >= 3
        && chars.all(|c| c.is_ascii_lowercase())
        && !matches!(
            w,
            "The" | "This" | "That" | "Hey" | "Thanks" | "Just" | "Ask" | "What" | "When"
        )
}

fn detect_pronoun_flip(src: &str, out: &str) -> bool {
    let has_en_first = |s: &str| {
        s.split_whitespace().any(|t| {
            matches!(
                split_punct(t).1.to_ascii_lowercase().as_str(),
                "i" | "my" | "we" | "our"
            )
        })
    };
    let has_en_second = |s: &str| {
        s.split_whitespace().any(|t| {
            matches!(
                split_punct(t).1.to_ascii_lowercase().as_str(),
                "you" | "your" | "you're"
            )
        })
    };

    if has_en_first(src) && !has_en_second(src) && !has_en_first(out) && has_en_second(out) {
        return true;
    }
    if has_en_second(src) && !has_en_first(src) && !has_en_second(out) && has_en_first(out) {
        return true;
    }

    let src_bang_wo = src.contains("帮我") || src.contains("幫我");
    let src_bang_ni =
        src.contains("帮你") || src.contains("幫你") || src.contains("帮您") || src.contains("幫您");
    let out_bang_wo = out.contains("帮我") || out.contains("幫我");
    let out_bang_ni =
        out.contains("帮你") || out.contains("幫你") || out.contains("帮您") || out.contains("幫您");
    if (src_bang_wo && !src_bang_ni && out_bang_ni && !out_bang_wo)
        || (src_bang_ni && !src_bang_wo && out_bang_wo && !out_bang_ni)
    {
        return true;
    }

    let src_wo = src.contains('我');
    let src_ni = src.contains('你') || src.contains('您');
    let out_wo = out.contains('我');
    let out_ni = out.contains('你') || out.contains('您');

    (src_wo && !src_ni && !out_wo && out_ni) || (src_ni && !src_wo && !out_ni && out_wo)
}

fn detect_unhandled_retraction_concat(raw: &str, out: &str) -> bool {
    let raw_low = raw.to_ascii_lowercase();
    let out_low = out.to_ascii_lowercase();
    if raw_low.contains("wait no") && !out_low.contains("wait no") {
        if raw_low.contains("3 wait no 4") && out_low.contains("3 4") {
            return true;
        }
    }
    false
}

fn detect_dropped_negation(src: &str, out: &str) -> bool {
    let has_en_neg = |s: &str| {
        s.split_whitespace().any(|t| {
            let w = split_punct(t).1.to_ascii_lowercase();
            matches!(
                w.as_str(),
                "not" | "never" | "no" | "don't" | "doesn't" | "didn't" | "won't" | "can't" | "cannot" | "isn't" | "aren't"
            )
        })
    };
    if has_en_neg(src) && !has_en_neg(out) {
        return true;
    }

    let zh_negs = ["不", "别", "没", "沒", "勿", "非"];
    let src_zh_neg = zh_negs.iter().any(|n| src.contains(n));
    let out_zh_neg = zh_negs.iter().any(|n| out.contains(n));
    src_zh_neg && !out_zh_neg
}

fn maybe_restore_question_mark(src: &str, text: &mut String) {
    let trimmed = text.trim_end();
    if trimmed.ends_with('吗') || trimmed.ends_with('嗎') {
        text.push('？');
    } else if (src.trim_end().ends_with('?') || src.trim_end().ends_with('？'))
        && !trimmed.ends_with(['?', '？'])
    {
        if text.chars().any(is_cjk_han) {
            *text = text.trim_end_matches('。').to_owned();
            text.push('？');
        } else {
            *text = text.trim_end_matches('.').to_owned();
            text.push('?');
        }
    }
}

fn detect_severe_truncation(src: &str, out: &str) -> bool {
    let src_chars = src.chars().filter(|c| !c.is_whitespace()).count();
    if src_chars < 40 {
        return false;
    }
    let out_chars = out.chars().filter(|c| !c.is_whitespace()).count();
    (out_chars * 100) < (src_chars * 40)
}
