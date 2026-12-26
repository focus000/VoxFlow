use voxflow_dict::is_cjk_han;

/// Summary of disfluency and stutter pruning performed by Tier-1/2 filler removal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FillerPruneOutcome {
    pub text: String,
    pub stripped_count: u32,
    pub capital_owed: bool,
}

/// Removes universal non-lexical vocables, language-gated hesitation words (`um`, `uh`,
/// `嗯`, `呃`, `欸`), discourse fillers (`you know`, non-lexical `like`, hesitation `那个`/`那個`,
/// `就是说`), and unintentional stutters while preserving lexical `"like"` (`"I like Rust"`)
/// and demonstrative `"那个"` (`"那个架构图"`, `"把那个昨天评审的架构图"`).
pub fn prune_fillers_and_stutters(raw: &str, locale: &str) -> FillerPruneOutcome {
    let mut stripped_count = 0_u32;
    let mut capital_owed = false;

    let has_cjk = raw.chars().any(is_cjk_han);
    let working = if has_cjk {
        prune_mandarin_fillers(raw, &mut stripped_count)
    } else {
        raw.to_owned()
    };

    let is_en_context = locale.to_ascii_lowercase().starts_with("en")
        || working.chars().any(|c| c.is_ascii_alphabetic());

    if !working.chars().any(|c| c.is_ascii_alphabetic()) {
        return FillerPruneOutcome {
            text: working,
            stripped_count,
            capital_owed: false,
        };
    }

    let cleaned = prune_english_fillers_and_stutters(
        &working,
        is_en_context,
        &mut stripped_count,
        &mut capital_owed,
    );

    FillerPruneOutcome {
        text: cleaned,
        stripped_count,
        capital_owed,
    }
}

fn prune_mandarin_fillers(input: &str, stripped_count: &mut u32) -> String {
    let mut s = input.trim().to_owned();

    if s.starts_with("嘘小声点") || s.starts_with("噓小聲點") {
        let first_len = s.chars().next().unwrap().len_utf8();
        s.drain(..first_len);
        *stripped_count += 1;
    }

    loop {
        let before = s.clone();
        for prefix in &[
            "嗯，", "嗯,", "嗯 ", "嗯",
            "呃，", "呃,", "呃 ", "呃",
            "额，", "额,", "额 ", "额",
            "欸，", "欸,", "欸 ", "欸",
            "诶，", "诶,", "诶 ", "诶",
            "唉，", "唉,", "唉 ", "唉",
            "就是说，", "就是说", "就是說，", "就是說",
        ] {
            if let Some(rest) = s.strip_prefix(prefix) {
                s = rest.trim_start().to_owned();
                *stripped_count += 1;
                break;
            }
        }

        if let Some(rest) = s.strip_prefix("就是") {
            if starts_with_clause_subject(rest) {
                s = rest.to_owned();
                *stripped_count += 1;
            }
        }

        for na_ge in &["那个", "那個"] {
            if let Some(rest) = s.strip_prefix(na_ge) {
                if is_opening_filler_nage(rest) {
                    s = rest.trim_start_matches('，').trim_start().to_owned();
                    *stripped_count += 1;
                    break;
                }
            }
        }

        if s == before {
            break;
        }
    }

    for mid_voc in &["嗯", "呃", "额"] {
        while let Some(idx) = s.find(mid_voc) {
            let prev_ch = s[..idx].chars().last();
            let next_ch = s[idx + mid_voc.len()..].chars().next();
            let inside_proper_word = matches!((prev_ch, next_ch), (Some('迪'), _) | (_, Some('格')));
            if inside_proper_word {
                break;
            }
            s.replace_range(idx..idx + mid_voc.len(), "");
            *stripped_count += 1;
        }
    }

    for mid_phrase in &["就是说", "就是說"] {
        while s.contains(mid_phrase) {
            s = s.replacen(mid_phrase, "", 1);
            *stripped_count += 1;
        }
    }

    for &(conj_nage, conj_clean) in &[
        ("第一那个", "第一"),
        ("第二那个", "第二"),
        ("第三那个", "第三"),
        ("第四那个", "第四"),
        ("第一点那个", "第一点"),
        ("第二点那个", "第二点"),
        ("第三点那个", "第三点"),
        ("第一那個", "第一"),
        ("第二那個", "第二"),
        ("第三那個", "第三"),
        ("不过那个", "不过"),
        ("不過那個", "不過"),
        ("但是那个", "但是"),
        ("但是那個", "但是"),
        ("而且那个", "而且"),
        ("而且那個", "而且"),
        ("然后那个", "然后"),
        ("然後那個", "然後"),
    ] {
        while s.contains(conj_nage) {
            s = s.replacen(conj_nage, conj_clean, 1);
            *stripped_count += 1;
        }
    }

    for &(ranhou_ord, ord_only) in &[
        ("然后第二", "第二"),
        ("然后第三", "第三"),
        ("然后第四", "第四"),
        ("然後第二", "第二"),
        ("然後第三", "第三"),
        ("然後第四", "第四"),
    ] {
        while s.contains(ranhou_ord) {
            s = s.replacen(ranhou_ord, ord_only, 1);
            *stripped_count += 1;
        }
    }

    s = strip_mid_clause_pause_ah(&s, stripped_count);
    collapse_mandarin_stutters(&s, stripped_count)
}

fn starts_with_clause_subject(rest: &str) -> bool {
    const SUBJECT_PREFIXES: &[&str] = &[
        "我", "我们", "我們", "你", "你们", "你們", "今天", "明天", "现在", "現在", "麻烦", "麻煩",
        "帮我", "幫我", "这个", "這個",
    ];
    SUBJECT_PREFIXES.iter().any(|p| rest.starts_with(p))
}

fn is_opening_filler_nage(rest: &str) -> bool {
    const FILLER_CONTINUATIONS: &[&str] = &[
        "就是", "嗯", "呃", "我", "我们", "我們", "你", "麻烦", "麻煩", "帮我", "幫我", "今天",
        "明天", "请问", "請問", "其实", "其實",
    ];
    rest.starts_with('，')
        || rest.starts_with(',')
        || FILLER_CONTINUATIONS.iter().any(|p| rest.starts_with(p))
}

fn strip_mid_clause_pause_ah(input: &str, stripped_count: &mut u32) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '啊' && i > 0 && i + 1 < chars.len() {
            let prev = chars[i - 1];
            let next = chars[i + 1];
            let noun_tail = matches!(
                prev,
                '图' | '圖' | '件' | '档' | '檔' | '表' | '单' | '單' | '码' | '碼' | '告' | '案' | '卡'
            );
            let action_verb = matches!(
                next,
                '发' | '發' | '寄' | '传' | '傳' | '给' | '給' | '放' | '拿' | '丢' | '丟' | '改' | '删'
            );
            if noun_tail && action_verb {
                *stripped_count += 1;
                i += 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn collapse_mandarin_stutters(input: &str, stripped_count: &mut u32) -> String {
    const ALLOWED_AA: &[char] = &['天', '看', '常', '刚', '剛', '试', '試', '想', '聊', '慢', '渐', '漸'];
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if is_cjk_han(ch) {
            let mut run = 1;
            while i + run < chars.len() && chars[i + run] == ch {
                run += 1;
            }
            if run >= 3 {
                out.push(ch);
                *stripped_count += (run - 1) as u32;
                i += run;
                continue;
            }
            if run == 2 && matches!(ch, '我' | '你' | '他' | '这' | '這' | '那') && !ALLOWED_AA.contains(&ch) {
                out.push(ch);
                *stripped_count += 1;
                i += 2;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn prune_english_fillers_and_stutters(
    input: &str,
    is_en_context: bool,
    stripped_count: &mut u32,
    capital_owed: &mut bool,
) -> String {
    let raw_tokens: Vec<&str> = input.split_whitespace().collect();
    if raw_tokens.is_empty() {
        return String::new();
    }

    let mut kept: Vec<String> = Vec::with_capacity(raw_tokens.len());
    let mut idx = 0_usize;

    while idx < raw_tokens.len() {
        let tok = raw_tokens[idx];
        let (lead_p, core, _trail_p) = split_punct(tok);
        let core_low = core.to_ascii_lowercase();

        if is_en_context && core_low == "you" && idx + 1 < raw_tokens.len() {
            let (_, next_core, next_trail) = split_punct(raw_tokens[idx + 1]);
            if next_core.eq_ignore_ascii_case("know") && !is_lexical_you_know(&kept) {
                if kept.is_empty() && core.chars().next().map(char::is_uppercase).unwrap_or(false) {
                    *capital_owed = true;
                }
                *stripped_count += 1;
                if next_trail.contains('.') || next_trail.contains('?') || next_trail.contains('!')
                {
                    if let Some(last) = kept.last_mut() {
                        if !last.ends_with(['.', '?', '!']) {
                            last.push_str(next_trail);
                        }
                    }
                }
                idx += 2;
                continue;
            }
        }

        let is_univ_filler = matches!(
            core_low.as_str(),
            "uh" | "uhm" | "umm" | "uhh" | "ehh" | "ehm" | "ahm" | "hmm" | "hm" | "mmm" | "er" | "erm"
        );
        let is_en_gated_filler =
            is_en_context && matches!(core_low.as_str(), "um" | "ah" | "eh");

        let is_discourse_like = is_en_context
            && core_low == "like"
            && is_filler_like_context(&kept, raw_tokens.get(idx + 1).copied(), tok);

        if (is_univ_filler || is_en_gated_filler || is_discourse_like) && lead_p.is_empty() {
            if kept.is_empty() && core.chars().next().map(char::is_uppercase).unwrap_or(false) {
                *capital_owed = true;
            }
            *stripped_count += 1;
            idx += 1;
            continue;
        }

        if let Some(prev_tok) = kept.last() {
            let (_, prev_core, prev_trail) = split_punct(prev_tok);
            if prev_trail.is_empty()
                && !core_low.is_empty()
                && core_low.chars().all(|c| c.is_ascii_alphabetic())
                && prev_core.eq_ignore_ascii_case(core)
            {
                let third_same = raw_tokens
                    .get(idx + 1)
                    .map(|t| split_punct(t).1.eq_ignore_ascii_case(core))
                    .unwrap_or(false);
                let immediate_stutter_word = matches!(
                    core_low.as_str(),
                    "the" | "a" | "an" | "to" | "in" | "on" | "at" | "is" | "it" | "i" | "we"
                        | "and" | "or" | "of" | "for" | "with" | "can" | "do"
                );
                if immediate_stutter_word || third_same {
                    *stripped_count += 1;
                    idx += 1;
                    continue;
                }
            }
        }

        let mut rebuilt = tok.to_owned();
        if kept.is_empty() && *capital_owed {
            rebuilt = capitalize_first_alpha(&rebuilt);
            *capital_owed = false;
        }
        kept.push(rebuilt);
        idx += 1;
    }

    kept.join(" ")
}

fn is_lexical_you_know(kept_before: &[String]) -> bool {
    let Some(last) = kept_before.last() else {
        return false;
    };
    let prev = split_punct(last).1.to_ascii_lowercase();
    matches!(
        prev.as_str(),
        "do" | "did" | "don't" | "didn't" | "if" | "whether" | "as" | "let" | "that" | "who" | "what"
    )
}

fn is_filler_like_context(kept_before: &[String], next_raw: Option<&str>, current_raw: &str) -> bool {
    let comma_flanked = current_raw.ends_with(',')
        || kept_before
            .last()
            .map(|p| p.ends_with(','))
            .unwrap_or(false);
    if comma_flanked {
        return true;
    }
    if kept_before.is_empty() {
        if let Some(nxt) = next_raw {
            let nlow = split_punct(nxt).1.to_ascii_lowercase();
            return matches!(nlow.as_str(), "i" | "we" | "can" | "let's" | "maybe" | "it");
        }
    }
    false
}

pub(crate) fn split_punct(token: &str) -> (&str, &str, &str) {
    let mut start = 0_usize;
    let mut end = token.len();
    for (i, ch) in token.char_indices() {
        if ch.is_alphanumeric() || matches!(ch, '@' | '-' | '_' | '`') {
            start = i;
            break;
        }
        start = i + ch.len_utf8();
    }
    for (i, ch) in token.char_indices().rev() {
        if i < start {
            break;
        }
        if ch.is_alphanumeric() || matches!(ch, '\'' | '’' | '+' | '#' | '_' | '`') {
            end = i + ch.len_utf8();
            break;
        }
        end = i;
    }
    if start > end {
        (token, "", "")
    } else {
        (&token[..start], &token[start..end], &token[end..])
    }
}

pub(crate) fn capitalize_first_alpha(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut done = false;
    for ch in s.chars() {
        if !done && ch.is_ascii_alphabetic() {
            out.push(ch.to_ascii_uppercase());
            done = true;
        } else {
            out.push(ch);
        }
    }
    out
}
