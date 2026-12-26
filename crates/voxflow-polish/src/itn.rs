use voxflow_dict::is_cjk_han;

use crate::fillers::split_punct;

/// Performs Inverse Text Normalization (ITN) across English and Mandarin spans:
/// spoken currencies (`$15,000`), times (`4:00 PM`, `10:30`), arithmetic (`2 + 2`),
/// percentages (`95%`), measurements (`200 毫秒`, `50MB`, `3 楼`), and thresholds (`under 80`).
pub fn apply_inverse_text_normalization(input: &str) -> String {
    let mut s = normalize_english_itn(input);
    if s.chars().any(is_cjk_han) {
        s = normalize_mandarin_itn(&s);
    }
    s
}

fn normalize_english_itn(input: &str) -> String {
    if !input.chars().any(|c| c.is_ascii_alphabetic() || c.is_ascii_digit()) {
        return input.to_owned();
    }

    let tokens: Vec<&str> = input.split_whitespace().collect();
    if tokens.is_empty() {
        return input.to_owned();
    }

    let mut out: Vec<String> = Vec::with_capacity(tokens.len());
    let mut i = 0_usize;

    while i < tokens.len() {
        if let Some((val, consumed)) = parse_english_number_words(&tokens[i..]) {
            let after_num = i + consumed;
            let next_word = tokens
                .get(after_num)
                .map(|t| split_punct(t).1.to_ascii_lowercase())
                .unwrap_or_default();
            let next_trail = tokens
                .get(after_num)
                .map(|t| split_punct(t).2)
                .unwrap_or("");

            if matches!(next_word.as_str(), "dollar" | "dollars") {
                out.push(format!("${}{next_trail}", format_with_commas(val)));
                i = after_num + 1;
                continue;
            }

            if next_word == "percent" {
                out.push(format!("{val}%{next_trail}"));
                i = after_num + 1;
                continue;
            }

            if matches!(next_word.as_str(), "am" | "pm") && val >= 1 && val <= 12 {
                let meridiem = next_word.to_ascii_uppercase();
                out.push(format!("{val}:00 {meridiem}{next_trail}"));
                i = after_num + 1;
                continue;
            }

            if matches!(next_word.as_str(), "plus" | "minus" | "times")
                && after_num + 1 < tokens.len()
            {
                if let Some((rhs, rhs_consumed)) =
                    parse_english_number_words(&tokens[after_num + 1..])
                {
                    let op = match next_word.as_str() {
                        "plus" => "+",
                        "minus" => "-",
                        _ => "*",
                    };
                    let rhs_trail = split_punct(tokens[after_num + rhs_consumed]).2;
                    out.push(format!("{val} {op} {rhs}{rhs_trail}"));
                    i = after_num + 1 + rhs_consumed;
                    continue;
                }
            }

            let prev_word = out
                .last()
                .map(|p| split_punct(p).1.to_ascii_lowercase())
                .unwrap_or_default();
            let numeric_context = val >= 10
                || matches!(
                    prev_word.as_str(),
                    "under" | "over" | "below" | "above" | "at" | "before" | "after" | "version" | "port"
                )
                || matches!(
                    next_word.as_str(),
                    "ms" | "milliseconds" | "seconds" | "mb" | "gb"
                );

            if numeric_context {
                let num_trail = split_punct(tokens[after_num - 1]).2;
                out.push(format!("{}{num_trail}", format_with_commas(val)));
                i = after_num;
                continue;
            }
        }

        let (lead, core, trail) = split_punct(tokens[i]);
        if !core.is_empty() && core.chars().all(|c| c.is_ascii_digit()) && i + 1 < tokens.len() {
            let (_, next_core, next_trail) = split_punct(tokens[i + 1]);
            if matches!(next_core.to_ascii_lowercase().as_str(), "am" | "pm") {
                if let Ok(h) = core.parse::<u32>() {
                    if (1..=12).contains(&h) {
                        out.push(format!(
                            "{lead}{h}:00 {}{trail}{next_trail}",
                            next_core.to_ascii_uppercase()
                        ));
                        i += 2;
                        continue;
                    }
                }
            }
        }

        out.push(tokens[i].to_owned());
        i += 1;
    }

    out.join(" ")
}

fn parse_english_number_words(slice: &[&str]) -> Option<(u64, usize)> {
    let mut total = 0_u64;
    let mut current = 0_u64;
    let mut consumed = 0_usize;

    for &raw_tok in slice {
        let (lead, core, trail) = split_punct(raw_tok);
        if !lead.is_empty() {
            break;
        }
        let w = core.to_ascii_lowercase();
        let val = match w.as_str() {
            "zero" => Some((0, false)),
            "one" => Some((1, false)),
            "two" => Some((2, false)),
            "three" => Some((3, false)),
            "four" => Some((4, false)),
            "five" => Some((5, false)),
            "six" => Some((6, false)),
            "seven" => Some((7, false)),
            "eight" => Some((8, false)),
            "nine" => Some((9, false)),
            "ten" => Some((10, false)),
            "eleven" => Some((11, false)),
            "twelve" => Some((12, false)),
            "thirteen" => Some((13, false)),
            "fourteen" => Some((14, false)),
            "fifteen" => Some((15, false)),
            "sixteen" => Some((16, false)),
            "seventeen" => Some((17, false)),
            "eighteen" => Some((18, false)),
            "nineteen" => Some((19, false)),
            "twenty" => Some((20, false)),
            "thirty" => Some((30, false)),
            "forty" => Some((40, false)),
            "fifty" => Some((50, false)),
            "sixty" => Some((60, false)),
            "seventy" => Some((70, false)),
            "eighty" => Some((80, false)),
            "ninety" => Some((90, false)),
            "hundred" => Some((100, true)),
            "thousand" => Some((1_000, true)),
            "million" => Some((1_000_000, true)),
            _ => None,
        };

        let Some((n, is_scale)) = val else {
            break;
        };

        if is_scale {
            if current == 0 && consumed == 0 {
                break;
            }
            let base = if current == 0 { 1 } else { current };
            if n == 100 {
                current = base * 100;
            } else {
                total += base * n;
                current = 0;
            }
        } else {
            if consumed > 0 && current > 0 && !(current >= 20 && current % 10 == 0 && n < 10) && current < 100 {
                break;
            }
            current += n;
        }

        consumed += 1;
        if !trail.is_empty() {
            break;
        }
    }

    if consumed > 0 {
        Some((total + current, consumed))
    } else {
        None
    }
}

fn format_with_commas(n: u64) -> String {
    let s = n.to_string();
    if s.len() <= 3 {
        return s;
    }
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().enumerate() {
        if idx > 0 && (s.len() - idx) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn normalize_mandarin_itn(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0_usize;

    while i < chars.len() {
        if chars[i..].starts_with(&['百', '分', '之']) {
            if let Some((num, used)) = parse_chinese_number(&chars[i + 3..]) {
                out.push_str(&format!("{num}%"));
                i += 3 + used;
                continue;
            }
        }

        if let Some((num, used)) = parse_chinese_number(&chars[i..]) {
            let prev = if i > 0 { Some(chars[i - 1]) } else { None };
            let after_idx = i + used;
            let next1 = chars.get(after_idx).copied();
            let next2 = chars.get(after_idx + 1).copied();

            let ordinal_or_weekday = matches!(prev, Some('第' | '周' | '週' | '期'));
            let list_intro_dian = matches!(prev, Some('有')) && next1 == Some('点');
            let protected_yi_idiom = used == 1
                && chars[i] == '一'
                && matches!(
                    next1,
                    Some('块' | '塊' | '下' | '点' | '點' | '直' | '起' | '般' | '样' | '樣' | '致' | '定')
                );

            if !ordinal_or_weekday && !list_intro_dian && !protected_yi_idiom {
                if matches!(next1, Some('点' | '點')) && next2 == Some('半') && num <= 24 {
                    out.push_str(&format!("{num}:30"));
                    i = after_idx + 2;
                    continue;
                }

                if matches!((next1, next2), (Some('毫'), Some('秒'))) {
                    out.push_str(&format!("{num} 毫秒"));
                    i = after_idx + 2;
                    continue;
                }

                if next1 == Some('兆') {
                    let mem_context = input.contains("内存")
                        || input.contains("記憶體")
                        || input.contains("文件")
                        || input.contains("体积")
                        || input.contains("包");
                    if mem_context {
                        out.push_str(&format!("{num}MB"));
                    } else {
                        out.push_str(&format!("{num} 兆"));
                    }
                    i = after_idx + 1;
                    continue;
                }

                if matches!(next1, Some('楼' | '樓' | '层' | '層')) {
                    out.push_str(&format!("{num}{}", next1.unwrap()));
                    i = after_idx + 1;
                    continue;
                }
            }
        }

        out.push(chars[i]);
        i += 1;
    }

    out
}

fn parse_chinese_number(chars: &[char]) -> Option<(u64, usize)> {
    let mut total = 0_u64;
    let mut current_digit: Option<u64> = None;
    let mut consumed = 0_usize;

    for &ch in chars {
        let digit = match ch {
            '零' => Some(0),
            '一' => Some(1),
            '二' | '两' | '兩' => Some(2),
            '三' => Some(3),
            '四' => Some(4),
            '五' => Some(5),
            '六' => Some(6),
            '七' => Some(7),
            '八' => Some(8),
            '九' => Some(9),
            _ => None,
        };

        if let Some(d) = digit {
            current_digit = Some(d);
            consumed += 1;
            continue;
        }

        let mult = match ch {
            '十' => Some(10),
            '百' => Some(100),
            '千' => Some(1_000),
            _ => None,
        };

        if let Some(m) = mult {
            let base = current_digit.take().unwrap_or(if m == 10 { 1 } else { 0 });
            if base == 0 && consumed == 0 {
                break;
            }
            total += base * m;
            consumed += 1;
            continue;
        }

        break;
    }

    if let Some(rem) = current_digit {
        total += rem;
    }

    if consumed > 0 {
        Some((total, consumed))
    } else {
        None
    }
}
