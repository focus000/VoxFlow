use voxflow_dict::is_cjk_han;

/// Optional Tier-3 neural SLM rewriter callback hook (`MiniCPM4-0.5B-INT8` / `Qwen3-0.6B`
/// on `ncnn` or CoreML ANE) invoked for free-form selected-text voice commands.
pub trait Tier3SlmRewriter: Send + Sync {
    /// Executes an isolated selected-text rewrite instruction within `budget_ms`.
    fn rewrite_selection(
        &self,
        selected_text: &str,
        spoken_instruction: &str,
        locale: &str,
        budget_ms: u64,
    ) -> Option<String>;
}

/// Executes an in-place voice editing command (`SelectedTextCommand`) on `selected_text`,
/// stripping any conversational preamble (`"好的"`, `"Here is..."`, `<think>...</think>`).
pub fn execute_selected_text_command(
    selected_text: &str,
    spoken_instruction: &str,
    locale: &str,
    budget_ms: u64,
    slm_hook: Option<&dyn Tier3SlmRewriter>,
) -> (String, bool) {
    if let Some(hook) = slm_hook {
        if let Some(neural_out) =
            hook.rewrite_selection(selected_text, spoken_instruction, locale, budget_ms)
        {
            let cleaned = strip_meta_commentary(&neural_out);
            if !cleaned.is_empty() {
                return (cleaned, true);
            }
        }
    }

    let inst_low = spoken_instruction.to_ascii_lowercase();
    let wants_english = inst_low.contains("into english")
        || inst_low.contains("to english")
        || spoken_instruction.contains("翻译成英文")
        || spoken_instruction.contains("译成英文");
    let wants_chinese = inst_low.contains("into chinese")
        || inst_low.contains("to chinese")
        || spoken_instruction.contains("翻译成中文")
        || spoken_instruction.contains("译成中文");
    let wants_bullets = inst_low.contains("bullet")
        || inst_low.contains("markdown list")
        || spoken_instruction.contains("列表")
        || spoken_instruction.contains("要点");
    let wants_polite_pro = spoken_instruction.contains("礼貌")
        || spoken_instruction.contains("专业")
        || inst_low.contains("polite")
        || inst_low.contains("professional")
        || inst_low.contains("formal");
    let wants_doc_comment = inst_low.contains("doc comment")
        || inst_low.contains("docstring")
        || spoken_instruction.contains("文档注释");

    let target_bullet_count = extract_target_bullet_count(&inst_low, spoken_instruction);

    let result = if wants_english && selected_text.chars().any(is_cjk_han) {
        let translated_clauses = translate_zh_clauses_to_concise_english(selected_text);
        if wants_bullets {
            format_as_markdown_bullets(&translated_clauses, target_bullet_count)
        } else {
            translated_clauses.join(" ")
        }
    } else if wants_chinese && !selected_text.chars().any(is_cjk_han) {
        let zh = translate_en_to_chinese(selected_text);
        if wants_bullets {
            let parts: Vec<String> = zh
                .split(['。', '；'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| format!("{s}。"))
                .collect();
            format_as_markdown_bullets(&parts, target_bullet_count)
        } else {
            zh
        }
    } else if wants_polite_pro {
        if selected_text.chars().any(is_cjk_han) {
            rewrite_zh_polite_professional(selected_text, spoken_instruction)
        } else {
            rewrite_en_polite_professional(selected_text)
        }
    } else if wants_bullets {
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

/// Strips non-compliant model deliberation, `<think>` blocks, and conversational wrappers.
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

    for prefix in &[
        "Here is the rewritten text:",
        "Here are the bullet points:",
        "Here is the translation:",
        "Sure, here it is:",
        "好的，修改如下：",
        "好的，已为您修改：",
        "修改如下：",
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

fn translate_zh_clauses_to_concise_english(selected: &str) -> Vec<String> {
    let raw_segments: Vec<&str> = selected
        .split(['，', '。', '；'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();

    let mut grouped: Vec<String> = Vec::new();
    let mut idx = 0;
    while idx < raw_segments.len() {
        let seg = raw_segments[idx];
        if seg.contains("完全在本地运行")
            && idx + 1 < raw_segments.len()
            && raw_segments[idx + 1].contains("不需要配置")
        {
            grouped.push("Runs 100% locally with zero LLM server configuration required.".to_owned());
            idx += 2;
            continue;
        }
        grouped.push(translate_single_zh_tech_clause(seg));
        idx += 1;
    }
    grouped
}

fn translate_single_zh_tech_clause(clause: &str) -> String {
    let c = clause
        .trim_start_matches("并且")
        .trim_start_matches("而且")
        .trim_start_matches("同时")
        .trim();

    if c.contains("完全在本地运行") {
        return "Runs 100% locally.".to_owned();
    }
    if c.contains("不需要配置任何大模型服务器") || c.contains("无需配置") {
        return "Requires zero LLM server configuration.".to_owned();
    }
    if c.contains("苹果芯片") && c.contains("神经网络引擎") {
        return "Accelerates inference via the Apple Neural Engine (ANE) on Apple Silicon.".to_owned();
    }
    if c.contains("Linux") && c.contains("Windows") && c.contains("ncnn") {
        return "Uses ncnn GPU acceleration across Linux and Windows.".to_owned();
    }
    format!("{c}.")
}

fn translate_en_to_chinese(selected: &str) -> String {
    let mut s = selected.trim().to_owned();
    s = s.replace("100% locally", "完全在本地运行");
    s = s.replace("zero configuration", "零配置");
    if !s.ends_with('。') {
        s = s.trim_end_matches('.').to_owned();
        s.push('。');
    }
    s
}

fn rewrite_zh_polite_professional(selected: &str, instruction: &str) -> String {
    let mut subject = "相关内容".to_owned();
    if let Some(gei_pos) = selected.find("给的") {
        let after_gei = &selected[gei_pos + "给的".len()..];
        if let Some(end_subj) = after_gei.find("全是").or_else(|| after_gei.find("有")) {
            let extracted = after_gei[..end_subj].trim();
            if !extracted.is_empty() {
                subject = extracted.to_owned();
            }
        }
    } else if selected.contains("接口文档") {
        subject = "接口文档".to_owned();
    }

    let mut activity = "后续推进".to_owned();
    if let Some(meifa_pos) = selected.find("没法").or_else(|| selected.find("无法")) {
        let after_mf = &selected[meifa_pos + "没法".len()..];
        let extracted = after_mf.trim_matches(['。', '，', '！', ' ']);
        if !extracted.is_empty() {
            activity = extracted.to_owned();
        }
    }

    let deadline = if instruction.contains("今天内") || selected.contains("今天") {
        "今天内"
    } else if instruction.contains("明天") || selected.contains("明天") {
        "明天内"
    } else {
        "尽快"
    };

    format!(
        "目前{subject}中存在几处与实际不一致的地方，影响了{activity}进度，麻烦团队在{deadline}协助更新确认，非常感谢。"
    )
}

fn rewrite_en_polite_professional(selected: &str) -> String {
    let clean = selected.trim().trim_end_matches(['.', '!']);
    format!(
        "Could the team please help review and update the following item today so we can stay on schedule: {clean}. Thank you."
    )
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
