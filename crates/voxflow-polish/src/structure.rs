use voxflow_ctx::{AppContextProfile, SurroundingContext};
use voxflow_dict::is_cjk_han;

use crate::fillers::{capitalize_first_alpha, split_punct};

/// Formats spoken structure (emails, numbered lists, clause punctuation, CJK-Latin spacing,
/// given-name capitalization, and profile-specific final-period rules).
pub fn format_structure_and_punctuation(
    input: &str,
    profile: &AppContextProfile,
    surrounding: &SurroundingContext,
) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    if matches!(profile, AppContextProfile::TerminalCli) && is_shell_command_utterance(trimmed) {
        return format_terminal_shell_command(trimmed);
    }

    let has_cjk = trimmed.chars().any(is_cjk_han);
    let cjk_count = trimmed.chars().filter(|&c| is_cjk_han(c)).count();
    let latin_word_count = trimmed
        .split_whitespace()
        .filter(|w| w.chars().any(|c| c.is_ascii_alphabetic()))
        .count();
    let primarily_cjk = has_cjk && cjk_count >= latin_word_count;

    let structured = if primarily_cjk {
        format_mandarin_structure(trimmed, profile)
    } else {
        format_english_structure(trimmed, profile, surrounding)
    };

    apply_cursor_smart_punctuation(&structured, surrounding, profile, primarily_cjk)
}

fn is_shell_command_utterance(text: &str) -> bool {
    if text.chars().any(is_cjk_han) {
        return false;
    }
    let first = text
        .split_whitespace()
        .next()
        .map(|w| split_punct(w).1.to_ascii_lowercase())
        .unwrap_or_default();
    const CLI_BINARIES: &[&str] = &[
        "cargo", "git", "kubectl", "docker", "podman", "npm", "pnpm", "yarn", "bun", "python",
        "python3", "pip", "uv", "pytest", "rustc", "rustup", "cmake", "make", "ninja", "gcc",
        "clang", "go", "swift", "xcodebuild", "ls", "cd", "cat", "rg", "grep", "find", "curl",
        "ssh", "scp", "rsync", "sudo", "systemctl", "journalctl", "tmux",
    ];
    CLI_BINARIES.contains(&first.as_str()) || text.contains(" --") || text.contains(" -p ")
}

fn format_terminal_shell_command(text: &str) -> String {
    let mut tokens: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
    if let Some(first) = tokens.first_mut() {
        *first = first.to_ascii_lowercase();
    }
    let joined = tokens.join(" ");
    joined.trim_end_matches('.').to_owned()
}

fn split_fused_english_preposition_digits(raw_tokens: Vec<&str>) -> Vec<String> {
    const PREPOSITIONS: &[&str] = &[
        "with", "without", "within", "for", "from", "in", "into", "at", "to", "of", "by", "on",
        "over", "under", "after", "before", "about", "around", "between", "through", "than",
        "and", "or", "has", "have", "had", "only", "just", "every",
    ];
    let mut out = Vec::with_capacity(raw_tokens.len() + 2);
    for tok in raw_tokens {
        let (lead, core, trail) = split_punct(tok);
        if let Some(digit_pos) = core.find(|c: char| c.is_ascii_digit()) {
            if digit_pos >= 2 {
                let head = &core[..digit_pos];
                let tail = &core[digit_pos..];
                if head.chars().all(|c| c.is_ascii_alphabetic())
                    && tail
                        .chars()
                        .next()
                        .map(|c| c.is_ascii_digit())
                        .unwrap_or(false)
                    && PREPOSITIONS.iter().any(|&p| p.eq_ignore_ascii_case(head))
                {
                    out.push(format!("{lead}{head}"));
                    out.push(format!("{tail}{trail}"));
                    continue;
                }
            }
        }
        out.push(tok.to_owned());
    }
    out
}

fn format_english_structure(
    text: &str,
    profile: &AppContextProfile,
    surrounding: &SurroundingContext,
) -> String {
    if matches!(profile, AppContextProfile::Email) {
        if let Some(email) = try_format_english_email_with_list(text) {
            return email;
        }
    }

    let mut tokens: Vec<String> =
        split_fused_english_preposition_digits(text.split_whitespace().collect());
    normalize_english_pronouns_and_names(&mut tokens);
    insert_english_conversational_commas(&mut tokens);

    let mut out = tokens.join(" ");
    let mid_sentence_cursor = is_mid_sentence_continuation(&surrounding.cursor_before);
    if !mid_sentence_cursor {
        out = capitalize_first_alpha(&out);
    }

    let already_terminated = out.ends_with(['.', '?', '!', ':']);
    let is_question = is_direct_english_question(&out);

    if is_question {
        out = out.trim_end_matches(['.', ',', ';']).to_owned();
        if !out.ends_with('?') {
            out.push('?');
        }
    } else if matches!(profile, AppContextProfile::ChatMessaging) {
        let sentence_breaks = out
            .chars()
            .filter(|&c| matches!(c, '.' | '!' | '?'))
            .count();
        if sentence_breaks <= 1 {
            out = out.trim_end_matches('.').to_owned();
        }
    } else if !already_terminated {
        out.push('.');
    }

    out
}

fn try_format_english_email_with_list(text: &str) -> Option<String> {
    let mut tokens: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
    if tokens.len() < 8 {
        return None;
    }
    normalize_english_pronouns_and_names(&mut tokens);

    let mut greeting: Option<String> = None;
    let mut body_start = 0_usize;
    let w0 = split_punct(&tokens[0]).1.to_ascii_lowercase();
    if matches!(w0.as_str(), "hi" | "hello" | "dear" | "hey") && tokens.len() >= 3 {
        let name = capitalize_first_alpha(split_punct(&tokens[1]).1);
        let sal = capitalize_first_alpha(&w0);
        greeting = Some(format!("{sal} {name},"));
        body_start = 2;
    }

    let mut sign_off: Option<String> = None;
    let mut body_end = tokens.len();
    if body_end >= body_start + 3 {
        let penult = split_punct(&tokens[body_end - 2]).1.to_ascii_lowercase();
        if matches!(
            penult.as_str(),
            "best" | "regards" | "thanks" | "cheers" | "sincerely"
        ) {
            let sender = capitalize_first_alpha(split_punct(&tokens[body_end - 1]).1);
            let closing = capitalize_first_alpha(&penult);
            sign_off = Some(format!("{closing},\n{sender}"));
            body_end -= 2;
        }
    }

    if greeting.is_none() && sign_off.is_none() {
        return None;
    }

    let body_tokens = &tokens[body_start..body_end];
    let formatted_body = format_english_body_and_ordinals(body_tokens);

    let mut parts = Vec::new();
    if let Some(g) = greeting {
        parts.push(g);
    }
    if !formatted_body.is_empty() {
        parts.push(formatted_body);
    }
    if let Some(s) = sign_off {
        parts.push(s);
    }
    Some(parts.join("\n\n"))
}

fn format_english_body_and_ordinals(tokens: &[String]) -> String {
    let first_idx = tokens
        .iter()
        .position(|t| split_punct(t).1.eq_ignore_ascii_case("first"));
    let second_idx = tokens
        .iter()
        .position(|t| split_punct(t).1.eq_ignore_ascii_case("second"));

    if let (Some(f_pos), Some(s_pos)) = (first_idx, second_idx) {
        if f_pos < s_pos {
            let third_idx = tokens
                .iter()
                .position(|t| split_punct(t).1.eq_ignore_ascii_case("third"))
                .filter(|&t_pos| t_pos > s_pos);

            let intro = format_english_intro_before_list(&tokens[..f_pos]);
            let mut items = Vec::new();

            let s_slice_end = if s_pos > 0
                && split_punct(&tokens[s_pos - 1])
                    .1
                    .eq_ignore_ascii_case("and")
            {
                s_pos - 1
            } else {
                s_pos
            };
            items.push(format_single_english_clause(&tokens[f_pos + 1..s_slice_end]));

            if let Some(t_pos) = third_idx {
                let t_slice_end = if split_punct(&tokens[t_pos - 1])
                    .1
                    .eq_ignore_ascii_case("and")
                {
                    t_pos - 1
                } else {
                    t_pos
                };
                items.push(format_single_english_clause(&tokens[s_pos + 1..t_slice_end]));
                items.push(format_single_english_clause(&tokens[t_pos + 1..]));
            } else {
                items.push(format_single_english_clause(&tokens[s_pos + 1..]));
            }

            let mut out = intro;
            for (idx, item) in items.iter().enumerate() {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&format!("{}. {item}", idx + 1));
            }
            return out;
        }
    }

    format_single_english_clause(tokens)
}

fn format_english_intro_before_list(tokens: &[String]) -> String {
    if tokens.is_empty() {
        return String::new();
    }
    if let Some(i_pos) = tokens
        .iter()
        .enumerate()
        .skip(2)
        .find_map(|(idx, t)| (t == "I").then_some(idx))
    {
        let first_sent = capitalize_first_alpha(&tokens[..i_pos].join(" "));
        let second_sent = capitalize_first_alpha(&tokens[i_pos..].join(" "));
        return format!(
            "{}. {}:",
            first_sent.trim_end_matches('.'),
            second_sent.trim_end_matches(['.', ':'])
        );
    }
    format!(
        "{}:",
        capitalize_first_alpha(&tokens.join(" ")).trim_end_matches(['.', ':'])
    )
}

fn format_single_english_clause(tokens: &[String]) -> String {
    if tokens.is_empty() {
        return String::new();
    }
    let mut s = capitalize_first_alpha(&tokens.join(" "));
    s = s.trim_end_matches([',', ';', '.']).to_owned();
    if is_direct_english_question(&s) {
        if !s.ends_with('?') {
            s.push('?');
        }
    } else if !s.ends_with(['.', '!']) {
        s.push('.');
    }
    s
}

fn normalize_english_pronouns_and_names(tokens: &mut [String]) {
    const GIVEN_NAMES: &[(&str, &str)] = &[
        ("elena", "Elena"),
        ("marcus", "Marcus"),
        ("david", "David"),
        ("sarah", "Sarah"),
        ("anna", "Anna"),
        ("alex", "Alex"),
        ("tom", "Tom"),
    ];

    for tok in tokens.iter_mut() {
        let (lead, core, trail) = split_punct(tok);
        let low = core.to_ascii_lowercase();
        let replacement = match low.as_str() {
            "i" => Some("I"),
            "i'm" => Some("I'm"),
            "i've" => Some("I've"),
            "i'll" => Some("I'll"),
            "i'd" => Some("I'd"),
            _ => GIVEN_NAMES
                .iter()
                .find(|&&(k, _)| k == low)
                .map(|&(_, proper)| proper),
        };
        if let Some(rep) = replacement {
            *tok = format!("{lead}{rep}{trail}");
        }
    }
}

fn insert_english_conversational_commas(tokens: &mut [String]) {
    if tokens.len() < 3 {
        return;
    }

    let w0_low = split_punct(&tokens[0]).1.to_ascii_lowercase();
    let w1_core = split_punct(&tokens[1]).1;
    let w1_low = w1_core.to_ascii_lowercase();

    if w0_low == "hey" && !tokens[0].ends_with(',') {
        let w1_is_name = w1_core
            .chars()
            .next()
            .map(char::is_uppercase)
            .unwrap_or(false)
            && w1_core != "I";
        if w1_is_name && !tokens[1].ends_with(',') {
            tokens[1].push(',');
        } else if matches!(
            w1_low.as_str(),
            "can" | "could" | "did" | "do" | "are" | "will" | "would" | "let's"
        ) {
            tokens[0].push(',');
        }
    }

    if w0_low == "haha" && w1_low == "yeah" && !tokens[1].ends_with(',') {
        tokens[1].push(',');
    }

    for i in 1..tokens.len().saturating_sub(2) {
        let cur_low = split_punct(&tokens[i]).1.to_ascii_lowercase();
        let prev_has_punct = tokens[i - 1].ends_with([',', ';', '.', '!', '?', ':']);
        if cur_low == "let's" && !prev_has_punct {
            tokens[i - 1].push(',');
        }
        if cur_low == "and" && !prev_has_punct {
            let next_low = split_punct(&tokens[i + 1]).1.to_ascii_lowercase();
            let prev_is_money = tokens[i - 1].starts_with('$');
            if prev_is_money && matches!(next_low.as_str(), "it" | "we" | "they" | "this") {
                tokens[i - 1].push(',');
            }
        }
    }
}

fn is_direct_english_question(text: &str) -> bool {
    let mut words = text
        .split_whitespace()
        .map(|t| split_punct(t).1.to_ascii_lowercase())
        .filter(|w| !w.is_empty())
        .peekable();

    if matches!(words.peek().map(String::as_str), Some("hey" | "hi" | "hello")) {
        words.next();
        if let Some(second) = words.peek() {
            let is_question_starter = is_english_interrogative_starter(second);
            if !is_question_starter {
                words.next();
            }
        }
    }

    match words.next().as_deref() {
        Some(first) => is_english_interrogative_starter(first),
        None => false,
    }
}

fn is_english_interrogative_starter(word: &str) -> bool {
    matches!(
        word,
        "can"
            | "could"
            | "will"
            | "would"
            | "shall"
            | "should"
            | "do"
            | "does"
            | "did"
            | "is"
            | "are"
            | "was"
            | "were"
            | "have"
            | "has"
            | "had"
            | "what"
            | "when"
            | "where"
            | "why"
            | "who"
            | "whom"
            | "whose"
            | "which"
            | "how"
    )
}

fn format_mandarin_structure(text: &str, profile: &AppContextProfile) -> String {
    let spaced = apply_cjk_latin_spacing(text);

    if matches!(profile, AppContextProfile::Email) {
        if let Some(email) = try_format_mandarin_email(&spaced) {
            return email;
        }
    }

    if matches!(
        profile,
        AppContextProfile::ProseDocument | AppContextProfile::Email
    ) {
        if let Some(list_doc) = try_format_mandarin_numbered_list(&spaced) {
            return list_doc;
        }
    }

    let mut clauses = insert_mandarin_clause_commas(&spaced);
    let already_end = clauses.ends_with(['。', '！', '？', '.', '!', '?']);

    if !already_end {
        let is_zh_question = clauses.ends_with('吗') || clauses.ends_with('嗎');
        if is_zh_question {
            clauses.push('？');
        } else if !matches!(profile, AppContextProfile::ChatMessaging) {
            clauses.push('。');
        }
    }

    clauses
}

fn try_format_mandarin_email(text: &str) -> Option<String> {
    let ninhao_pos = text.find("您好")?;
    if ninhao_pos == 0 || ninhao_pos > 18 {
        return None;
    }
    let after_ninhao = ninhao_pos + "您好".len();
    let salutation = format!("{}：", text[..after_ninhao].trim());
    let mut body_raw = text[after_ninhao..]
        .trim_start_matches(['，', '：', ':', ',', ' '])
        .to_owned();

    let mut sign_off = None;
    for marker in &["祝好", "此致敬礼", "顺颂商祺"] {
        if let Some(m_pos) = body_raw.rfind(marker) {
            let sender = body_raw[m_pos + marker.len()..]
                .trim_matches(['，', ',', '。', ' '])
                .to_owned();
            if !sender.is_empty() && sender.chars().count() <= 5 {
                sign_off = Some(format!("{marker}，\n{sender}"));
                body_raw.truncate(m_pos);
                break;
            }
        }
    }

    let mut body = insert_mandarin_clause_commas(body_raw.trim());
    if let Some(if_pos) = body.find("如果") {
        if if_pos > 0 && !body[..if_pos].ends_with(['。', '，', '！', '？']) {
            body.insert(if_pos, '。');
        }
    }
    if body.ends_with("谢谢") && !body.ends_with("，谢谢") {
        let cut = body.len() - "谢谢".len();
        if cut > 0 && !body[..cut].ends_with(['，', '。']) {
            body.insert(cut, '，');
        }
    }
    if !body.ends_with(['。', '！', '？']) {
        body.push('。');
    }

    let mut sections = vec![salutation, body];
    if let Some(sign) = sign_off {
        sections.push(sign);
    }
    Some(sections.join("\n\n"))
}

fn try_format_mandarin_numbered_list(text: &str) -> Option<String> {
    let p1 = text.find("第一")?;
    let p2 = text[p1 + "第一".len()..].find("第二").map(|r| p1 + "第一".len() + r)?;
    if p1 == 0 {
        return None;
    }

    let p3 = text[p2 + "第二".len()..]
        .find("第三")
        .map(|r| p2 + "第二".len() + r);

    let intro = text[..p1].trim_end_matches(['，', '：', ':', ' ']);
    let strip_item = |raw: &str| -> String {
        raw.trim_start_matches("点")
            .trim_start_matches("點")
            .trim_matches(['，', '；', '。', ',', ' '])
            .to_owned()
    };

    let mut items = Vec::new();
    if let Some(idx3) = p3 {
        items.push(strip_item(&text[p1 + "第一".len()..p2]));
        items.push(strip_item(&text[p2 + "第二".len()..idx3]));
        items.push(strip_item(&text[idx3 + "第三".len()..]));
    } else {
        items.push(strip_item(&text[p1 + "第一".len()..p2]));
        items.push(strip_item(&text[p2 + "第二".len()..]));
    }

    let mut out = format!("{intro}：");
    for (idx, item) in items.iter().enumerate() {
        let punct = if idx + 1 == items.len() { '。' } else { '；' };
        out.push_str(&format!("\n{}. {item}{punct}", idx + 1));
    }
    Some(out)
}

fn insert_mandarin_clause_commas(text: &str) -> String {
    let mut s = text.to_owned();

    if s.starts_with("小声点") && !s.starts_with("小声点，") && s.len() > "小声点".len() {
        s.insert("小声点".len(), '，');
    }

    for suffix_anchor in &["没问题的话", "的時候", "的时候"] {
        if let Some(pos) = s.find(suffix_anchor) {
            let end = pos + suffix_anchor.len();
            if end < s.len() && !s[end..].starts_with(['，', '。', '！', '？']) {
                s.insert(end, '，');
            }
        }
    }

    const CONJUNCTIONS: &[&str] = &[
        "不过", "不過", "然后", "然後", "顺便", "特别是", "等会儿", "等周一", "这样", "搭配",
    ];

    for &conj in CONJUNCTIONS {
        let mut cursor = 0_usize;
        while let Some(rel) = s[cursor..].find(conj) {
            let pos = cursor + rel;
            let prefix_chars = s[..pos].chars().count();
            let already_punct = s[..pos].ends_with(['，', '。', '；', '：', ',', '\n']);
            let valid_dapei = if conj == "搭配" {
                s[..pos].ends_with("里面") || s[..pos].ends_with("裡面")
            } else {
                true
            };
            if prefix_chars >= 4 && !already_punct && valid_dapei {
                let trimmed_left = s[..pos].trim_end();
                let next_cursor = trimmed_left.len() + '，'.len_utf8() + conj.len();
                s = format!("{trimmed_left}，{}", &s[pos..]);
                cursor = next_cursor;
            } else {
                cursor = pos + conj.len();
            }
        }
    }

    s
}

/// Inserts single ASCII spaces at CJK <-> Latin/digit/backtick boundaries while keeping
/// compact units (`50MB`, `200ms`, `95%`) and full-width punctuation flush.
pub fn apply_cjk_latin_spacing(text: &str) -> String {
    let collapsed = collapse_inline_spaces(text);
    let chars: Vec<char> = collapsed.chars().collect();
    let mut out = String::with_capacity(collapsed.len() + 12);

    for i in 0..chars.len() {
        let cur = chars[i];
        out.push(cur);
        if i + 1 < chars.len() {
            let nxt = chars[i + 1];
            let cjk_to_ascii = is_cjk_han(cur) && is_spaced_ascii_start(nxt);
            let ascii_to_cjk = is_spaced_ascii_end(cur) && is_cjk_han(nxt);
            if cjk_to_ascii || ascii_to_cjk {
                out.push(' ');
            }
        }
    }

    out
}

fn collapse_inline_spaces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev_space = false;
    for ch in text.chars() {
        if ch == ' ' {
            if !prev_space {
                out.push(' ');
            }
            prev_space = true;
        } else {
            if prev_space && is_cjk_han(ch) {
                let before_space = out[..out.len() - 1].chars().last();
                if before_space.map(is_cjk_han).unwrap_or(false) {
                    out.pop();
                }
            }
            out.push(ch);
            prev_space = false;
        }
    }
    out
}

fn is_spaced_ascii_start(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '`' | '@' | '$')
}

fn is_spaced_ascii_end(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '`' | '%' | '+')
}

fn is_mid_sentence_continuation(cursor_before: &str) -> bool {
    let window = tail_chars(cursor_before, 256);
    let trimmed = window.trim_end();
    if trimmed.is_empty() || trimmed == "///" || trimmed == "//" || trimmed.ends_with("* ") {
        return false;
    }
    !trimmed.ends_with(['.', '!', '?', '。', '！', '？', '\n'])
}

fn apply_cursor_smart_punctuation(
    text: &str,
    surrounding: &SurroundingContext,
    profile: &AppContextProfile,
    primarily_cjk: bool,
) -> String {
    if text.is_empty() {
        return String::new();
    }

    let before = tail_chars(&surrounding.cursor_before, 256);
    let after = head_chars(&surrounding.cursor_after, 256);
    let mut out = text.to_owned();

    let after_trim = after.trim_start();
    if !after_trim.is_empty() {
        let next_ch = after_trim.chars().next().unwrap();
        let continues_same_sentence = next_ch.is_ascii_lowercase()
            || matches!(next_ch, ',' | ';' | ':' | ')' | ']' | '，' | '；' | '）');
        if continues_same_sentence && out.ends_with(['.', '。']) {
            out.pop();
        } else if next_ch == '.' && out.ends_with('.') {
            out.pop();
        }
    }

    if !before.is_empty()
        && !before.ends_with(char::is_whitespace)
        && !primarily_cjk
        && !matches!(profile, AppContextProfile::SelectedTextCommand { .. })
    {
        let prev_ch = before.chars().last().unwrap();
        let first_ch = out.chars().next().unwrap();
        let prev_needs_space = prev_ch.is_ascii_alphanumeric() || matches!(prev_ch, '.' | ',' | ';' | ':' | '!' | '?');
        if prev_needs_space && first_ch.is_ascii_alphanumeric() {
            out.insert(0, ' ');
        }
    }

    out
}

fn tail_chars(s: &str, max_chars: usize) -> &str {
    let total = s.chars().count();
    if total <= max_chars {
        return s;
    }
    let skip = total - max_chars;
    let byte_idx = s.char_indices().nth(skip).map(|(i, _)| i).unwrap_or(0);
    &s[byte_idx..]
}

fn head_chars(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => &s[..byte_idx],
        None => s,
    }
}
