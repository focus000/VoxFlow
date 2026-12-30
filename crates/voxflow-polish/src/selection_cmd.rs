use voxflow_dict::is_cjk_han;

/// Neural on-device SLM hook (`Qwen3-0.6B` on CoreML ANE or `ncnn` INT8) servicing free-form
/// `SelectedTextCommand` transformations and high-ambiguity implicit-repair dictation cleanup.
pub trait Tier3SlmRewriter: Send + Sync {
    /// Executes an isolated selected-text transformation instruction within `budget_ms`.
    fn rewrite_selection(
        &self,
        selected_text: &str,
        spoken_instruction: &str,
        locale: &str,
        budget_ms: u64,
    ) -> Option<String>;

    /// Cleans spoken disfluencies and implicit mid-sentence self-corrections for `profile_tag` (`0..=4`).
    fn polish_dictation(
        &self,
        _profile_tag: u32,
        _raw_transcript: &str,
        _locale: &str,
        _budget_ms: u64,
    ) -> Option<String> {
        None
    }
}

/// Executes an in-place voice editing command (`SelectedTextCommand`) on `selected_text`,
/// stripping any conversational preamble or `<think>...</think>` blocks.
pub fn execute_selected_text_command(
    selected_text: &str,
    spoken_instruction: &str,
    locale: &str,
    budget_ms: u64,
    slm_hook: Option<&dyn Tier3SlmRewriter>,
) -> (String, bool) {
    if let Some(hook) = slm_hook {
        let neural_budget_ms = budget_ms.max(6_000);
        if let Some(neural_out) =
            hook.rewrite_selection(selected_text, spoken_instruction, locale, neural_budget_ms)
        {
            let cleaned = strip_meta_commentary(&neural_out);
            if !cleaned.is_empty() {
                return (cleaned, true);
            }
        }
    }

    let inst_low = spoken_instruction.to_ascii_lowercase();
    let wants_bullets = inst_low.contains("bullet")
        || inst_low.contains("markdown list")
        || spoken_instruction.contains("列表")
        || spoken_instruction.contains("要点");
    let wants_doc_comment = inst_low.contains("doc comment")
        || inst_low.contains("docstring")
        || spoken_instruction.contains("文档注释");

    let target_bullet_count = extract_target_bullet_count(&inst_low, spoken_instruction);

    let result = if wants_bullets {
        let clauses = split_prose_into_items(selected_text);
        format_as_markdown_bullets(&clauses, target_bullet_count)
    } else if wants_doc_comment {
        selected_text
            .lines()
            .map(|l| format!("/// {}", l.trim()))
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        strip_meta_commentary(selected_text)
    };

    (strip_meta_commentary(&result), false)
}

/// Strips model deliberation, `<think>` blocks, surrounding markdown fences, and conversational wrappers.
pub fn strip_meta_commentary(raw: &str) -> String {
    let mut s = raw.trim().to_owned();
    while let (Some(open), Some(close)) = (s.find("<think>"), s.find("</think>")) {
        if open < close {
            s.replace_range(open..close + "</think>".len(), "");
            s = s.trim().to_owned();
        } else {
            break;
        }
    }
    if let Some(open) = s.find("<think>") {
        s.truncate(open);
        s = s.trim().to_owned();
    }

    while let (Some(open), Some(close)) = (s.find("<instruction>"), s.find("</instruction>")) {
        if open < close {
            let mut candidate = s.clone();
            candidate.replace_range(open..close + "</instruction>".len(), "");
            let trimmed = candidate.trim();
            if !trimmed.is_empty() {
                s = trimmed.to_owned();
                continue;
            }
        }
        break;
    }

    for tag in &[
        "<selected_text>",
        "</selected_text>",
        "<instruction>",
        "</instruction>",
        "<transcript>",
        "</transcript>",
        "<output>",
        "</output>",
    ] {
        if s.contains(tag) {
            s = s.replace(tag, "").trim().to_owned();
        }
    }

    for prefix in &[
        "Here is the rewritten text:",
        "Here are the bullet points:",
        "Here is the translation:",
        "Here are three concise markdown bullet points:",
        "Here are three concise English bullet points:",
        "Sure, here it is:",
        "好的，修改如下：",
        "好的，已为您修改：",
        "修改如下：",
        "翻译如下：",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim().to_owned();
        }
    }
    s
}

fn extract_target_bullet_count(inst_low: &str, raw_inst: &str) -> Option<usize> {
    if inst_low.contains("three ") || raw_inst.contains("三条") || raw_inst.contains("三点") {
        Some(3)
    } else if inst_low.contains("two ") || raw_inst.contains("两条") {
        Some(2)
    } else if inst_low.contains("four ") || raw_inst.contains("四条") {
        Some(4)
    } else {
        None
    }
}

fn split_prose_into_items(selected: &str) -> Vec<String> {
    selected
        .split(['。', '.', '；', ';', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            if s.chars().any(is_cjk_han) {
                format!("{s}。")
            } else {
                format!("{s}.")
            }
        })
        .collect()
}

fn format_as_markdown_bullets(items: &[String], target_count: Option<usize>) -> String {
    if items.is_empty() {
        return String::new();
    }
    let slice = match target_count {
        Some(n) if items.len() >= n => &items[..n],
        _ => items,
    };
    slice
        .iter()
        .map(|item| {
            let trimmed = item.trim().trim_start_matches("- ");
            let punct = if trimmed.ends_with(['.', '。', '!', '?']) {
                trimmed.to_owned()
            } else {
                format!("{trimmed}.")
            };
            format!("- {punct}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::strip_meta_commentary;

    #[test]
    fn strip_meta_commentary_removes_instruction_tags_and_unclosed_trailing_think() {
        let wrapped = "<think>drafting</think><instruction>make polite</instruction><output>Please update the API spec today.</output><think>truncated";
        assert_eq!(
            strip_meta_commentary(wrapped),
            "Please update the API spec today."
        );
    }
}
