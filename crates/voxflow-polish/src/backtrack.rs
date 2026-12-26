use voxflow_dict::is_cjk_han;

use crate::fillers::split_punct;

/// Result of self-correction, slot-override, and clause-abandonment resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BacktrackOutcome {
    pub text: String,
    pub resolved_any: bool,
}

/// Resolves mid-utterance self-corrections (`wait no`, `scratch that`, `actually sorry`,
/// `no make that`, `不对`, `改成`, `算了`) while strictly preserving rhetorical contrastive
/// negations (`"is not X; it's actually Y"`, `"not Tuesday, actually Wednesday"`, `"不是 A 而是 B"`).
pub fn resolve_self_corrections(input: &str) -> BacktrackOutcome {
    let mut resolved_any = false;
    let mut working = input.to_owned();

    if working.chars().any(is_cjk_han) {
        working = resolve_mandarin_repairs(&working, &mut resolved_any);
    }

    if working.chars().any(|c| c.is_ascii_alphabetic()) {
        working = resolve_english_repairs(&working, &mut resolved_any);
    }

    BacktrackOutcome {
        text: working,
        resolved_any,
    }
}

fn resolve_english_repairs(input: &str, resolved_any: &mut bool) -> String {
    let mut tokens: Vec<String> = input.split_whitespace().map(str::to_owned).collect();
    if tokens.is_empty() {
        return String::new();
    }

    apply_contrastive_cleft_semicolon(&mut tokens);

    const ABANDON_CUES: &[&[&str]] = &[
        &["oh", "scratch", "that"],
        &["actually", "scratch", "that"],
        &["scratch", "that"],
        &["never", "mind", "that"],
    ];

    if let Some((cue_start, cue_len)) = find_last_phrase(&tokens, ABANDON_CUES) {
        let clause_start = find_clause_boundary_left(&tokens, cue_start);
        tokens.drain(clause_start..cue_start + cue_len);
        *resolved_any = true;
    }

    const SLOT_CUES: &[&[&str]] = &[
        &["wait", "no", "just"],
        &["no", "make", "that"],
        &["actually", "make", "that"],
        &["actually", "sorry"],
        &["sorry", "i", "mean"],
        &["no", "sorry"],
        &["wait", "no"],
        &["no", "wait"],
        &["make", "that"],
        &["i", "mean"],
        &["or", "rather"],
    ];

    let mut search_from = 0_usize;
    while let Some((rel_pos, cue_len)) = find_first_phrase(&tokens[search_from..], SLOT_CUES) {
        let cue_idx = search_from + rel_pos;
        if cue_idx == 0 || cue_idx + cue_len >= tokens.len() {
            break;
        }

        if is_contrastive_negation_left(&tokens[..cue_idx]) {
            search_from = cue_idx + cue_len;
            continue;
        }

        let right_start = cue_idx + cue_len;
        let retract_start = compute_english_retract_start(&tokens[..cue_idx], &tokens[right_start..]);
        tokens.drain(retract_start..right_start);
        *resolved_any = true;
        search_from = retract_start;
    }

    tokens.join(" ")
}

fn apply_contrastive_cleft_semicolon(tokens: &mut [String]) {
    for i in 1..tokens.len().saturating_sub(2) {
        let cur_low = split_punct(&tokens[i]).1.to_ascii_lowercase();
        let next_low = split_punct(&tokens[i + 1]).1.to_ascii_lowercase();
        if matches!(cur_low.as_str(), "it's" | "its") && next_low == "actually" {
            let has_neg_before = tokens[..i].iter().any(|t| {
                let w = split_punct(t).1.to_ascii_lowercase();
                matches!(w.as_str(), "not" | "isn't" | "aren't" | "wasn't" | "weren't")
            });
            if has_neg_before && !tokens[i - 1].ends_with([';', ',', '.', '!', '?']) {
                tokens[i - 1].push(';');
            }
        }
    }
}

fn is_contrastive_negation_left(left: &[String]) -> bool {
    let start = left.len().saturating_sub(7);
    left[start..].iter().any(|t| {
        let w = split_punct(t).1.to_ascii_lowercase();
        matches!(w.as_str(), "not" | "isn't" | "aren't" | "wasn't" | "never")
    })
}

fn compute_english_retract_start(left: &[String], right: &[String]) -> usize {
    let r0 = split_punct(&right[0]).1;
    let r0_low = r0.to_ascii_lowercase();

    if r0.starts_with('-') {
        let mut idx = left.len();
        while idx > 0 && left[idx - 1].starts_with('-') {
            idx -= 1;
        }
        if idx < left.len() {
            return idx;
        }
    }

    if is_money_or_number_or_time(r0) {
        let mut idx = left.len();
        if idx >= 2
            && matches!(
                split_punct(&left[idx - 1]).1.to_ascii_lowercase().as_str(),
                "am" | "pm"
            )
            && is_money_or_number_or_time(split_punct(&left[idx - 2]).1)
        {
            return idx - 2;
        }
        while idx > 0 && is_money_or_number_or_time(split_punct(&left[idx - 1]).1) {
            idx -= 1;
        }
        if idx < left.len() {
            return idx;
        }
    }

    if is_weekday_or_month(&r0_low) {
        for back in (0..left.len()).rev().take(4) {
            let lw = split_punct(&left[back]).1.to_ascii_lowercase();
            if is_weekday_or_month(&lw) {
                return back;
            }
        }
    }

    if matches!(
        r0_low.as_str(),
        "to" | "at" | "on" | "in" | "for" | "from" | "with" | "use" | "using"
    ) {
        let floor = left.len().saturating_sub(6);
        for back in (floor..left.len()).rev() {
            if split_punct(&left[back]).1.eq_ignore_ascii_case(&r0_low) {
                return back;
            }
        }
    }

    let is_fresh_clause_starter = matches!(
        r0_low.as_str(),
        "ask" | "tell" | "send" | "drop" | "just" | "let's" | "can" | "could" | "please" | "check"
    );
    if is_fresh_clause_starter && left.len() <= 5 {
        return find_clause_boundary_left(left, left.len());
    }

    left.len().saturating_sub(1)
}

fn is_money_or_number_or_time(tok: &str) -> bool {
    if tok.is_empty() {
        return false;
    }
    if tok.starts_with('$') {
        return true;
    }
    tok.chars()
        .all(|c| c.is_ascii_digit() || matches!(c, ',' | ':' | '.'))
        && tok.chars().any(|c| c.is_ascii_digit())
}

fn is_weekday_or_month(w: &str) -> bool {
    matches!(
        w,
        "monday"
            | "tuesday"
            | "wednesday"
            | "thursday"
            | "friday"
            | "saturday"
            | "sunday"
            | "january"
            | "february"
            | "march"
            | "april"
            | "may"
            | "june"
            | "july"
            | "august"
            | "september"
            | "october"
            | "november"
            | "december"
    )
}

fn find_clause_boundary_left(tokens: &[String], before_idx: usize) -> usize {
    for i in (0..before_idx).rev() {
        if tokens[i].ends_with(['.', '!', '?', ';']) {
            return i + 1;
        }
    }
    0
}

fn find_first_phrase(tokens: &[String], cues: &[&[&str]]) -> Option<(usize, usize)> {
    for i in 0..tokens.len() {
        for &cue in cues {
            if i + cue.len() <= tokens.len()
                && cue
                    .iter()
                    .enumerate()
                    .all(|(k, &cw)| split_punct(&tokens[i + k]).1.eq_ignore_ascii_case(cw))
            {
                return Some((i, cue.len()));
            }
        }
    }
    None
}

fn find_last_phrase(tokens: &[String], cues: &[&[&str]]) -> Option<(usize, usize)> {
    let mut found = None;
    for i in 0..tokens.len() {
        for &cue in cues {
            if i + cue.len() <= tokens.len()
                && cue
                    .iter()
                    .enumerate()
                    .all(|(k, &cw)| split_punct(&tokens[i + k]).1.eq_ignore_ascii_case(cw))
            {
                found = Some((i, cue.len()));
                break;
            }
        }
    }
    found
}

fn resolve_mandarin_repairs(input: &str, resolved_any: &mut bool) -> String {
    if input.contains("不是") && input.contains("而是") {
        return input.to_owned();
    }

    let mut s = input.to_owned();

    if let Some(idx) = s.find("算了") {
        let after = s[idx + "算了".len()..].trim_start_matches(['，', ',', ' ']);
        if !after.is_empty() {
            let before = &s[..idx];
            let clause_start = before
                .rfind(['。', '！', '？', '\n'])
                .map(|p| p + 3)
                .unwrap_or(0);
            let mut rebuilt = String::from(&before[..clause_start]);
            rebuilt.push_str(after);
            s = rebuilt;
            *resolved_any = true;
        }
    }

    const ZH_CUES: &[&str] = &[
        "啊不对改成",
        "不对改成",
        "啊不对应该是",
        "不对应该是",
        "说错了应该是",
        "啊不对",
        "说错了",
        "不对",
    ];

    for &cue in ZH_CUES {
        while let Some(cue_byte) = s.find(cue) {
            let left = &s[..cue_byte];
            let right = s[cue_byte + cue.len()..].trim_start_matches(['，', ',', ' ']);
            if left.is_empty() || right.is_empty() {
                break;
            }
            let keep_left_end = compute_mandarin_keep_prefix_end(left, right);
            let mut rebuilt = String::with_capacity(s.len());
            rebuilt.push_str(left[..keep_left_end].trim_end());
            rebuilt.push_str(right);
            s = rebuilt;
            *resolved_any = true;
        }
    }

    s
}

fn compute_mandarin_keep_prefix_end(left: &str, right: &str) -> usize {
    const TIME_MARKERS: &[&str] = &[
        "周一", "周二", "周三", "周四", "周五", "周六", "周日", "周天", "星期", "明天", "后天",
        "今天", "上午", "下午", "早上", "晚上",
    ];

    if TIME_MARKERS.iter().any(|m| right.starts_with(m)) {
        let mut earliest = None;
        for marker in TIME_MARKERS {
            if let Some(pos) = left.rfind(marker) {
                earliest = Some(earliest.map_or(pos, |e: usize| e.min(pos)));
            }
        }
        if let Some(cut) = earliest {
            return cut;
        }
    }

    const PREDICATE_STARTERS: &[&str] = &[
        "还是", "直接用", "改用", "换成", "是发给", "发给", "走", "用",
    ];

    if PREDICATE_STARTERS.iter().any(|p| right.starts_with(p)) {
        for anchor in &["默认走", "默认用", "先走", "先用", "发给", "走 ", "用 "] {
            if let Some(pos) = left.rfind(anchor) {
                return pos;
            }
        }
        if let Some(loc_pos) = left.rfind("上") {
            let after_shang = loc_pos + '上'.len_utf8();
            if after_shang < left.len() {
                return after_shang;
            }
        }
    }

    let trimmed = left.trim_end();
    if let Some(last_space) = trimmed.rfind(' ') {
        return last_space;
    }

    let chars: Vec<(usize, char)> = trimmed.char_indices().collect();
    let drop_n = 2.min(chars.len());
    chars[chars.len() - drop_n].0
}
