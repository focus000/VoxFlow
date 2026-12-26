/// Computes primary and optional alternate Double Metaphone phonetic codes for a Latin word or phrase.
pub fn double_metaphone(input: &str) -> (String, Option<String>) {
    let chars: Vec<char> = input
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .map(|c| c.to_ascii_uppercase())
        .collect();

    if chars.is_empty() {
        return (String::new(), None);
    }

    let len = chars.len();
    let at = |idx: usize| -> Option<char> { chars.get(idx).copied() };
    let is_vowel = |c: char| matches!(c, 'A' | 'E' | 'I' | 'O' | 'U' | 'Y');
    let starts_with = |prefixes: &[&str]| -> bool {
        let s: String = chars.iter().collect();
        prefixes.iter().any(|p| s.starts_with(p))
    };

    let mut pri = String::with_capacity(8);
    let mut alt = String::with_capacity(8);
    let mut i = 0_usize;

    if starts_with(&["GN", "KN", "PN", "WR", "PS"]) {
        i += 1;
    }

    if at(0) == Some('X') {
        pri.push('S');
        alt.push('S');
        i += 1;
    }

    while i < len && (pri.len() < 8 || alt.len() < 8) {
        let ch = chars[i];
        match ch {
            'A' | 'E' | 'I' | 'O' | 'U' | 'Y' => {
                if i == 0 {
                    pri.push('A');
                    alt.push('A');
                }
                i += 1;
            }
            'B' => {
                pri.push('P');
                alt.push('P');
                i += if at(i + 1) == Some('B') { 2 } else { 1 };
            }
            'C' => {
                if at(i + 1) == Some('H') {
                    if i == 0
                        && len >= 5
                        && at(2) == Some('R')
                        && is_vowel(at(3).unwrap_or(' '))
                    {
                        pri.push('K');
                        alt.push('K');
                    } else {
                        pri.push('X');
                        alt.push('K');
                    }
                    i += 2;
                } else if at(i + 1) == Some('Z') {
                    pri.push('S');
                    alt.push('X');
                    i += 2;
                } else if matches!(at(i + 1), Some('I' | 'E' | 'Y')) {
                    pri.push('S');
                    alt.push('S');
                    i += 1;
                } else if at(i + 1) == Some('K') || at(i + 1) == Some('Q') {
                    pri.push('K');
                    alt.push('K');
                    i += 2;
                } else {
                    pri.push('K');
                    alt.push('K');
                    i += if at(i + 1) == Some('C') { 2 } else { 1 };
                }
            }
            'D' => {
                if at(i + 1) == Some('G') && matches!(at(i + 2), Some('E' | 'I' | 'Y')) {
                    pri.push('J');
                    alt.push('J');
                    i += 3;
                } else {
                    pri.push('T');
                    alt.push('T');
                    i += if matches!(at(i + 1), Some('D' | 'T')) { 2 } else { 1 };
                }
            }
            'F' => {
                pri.push('F');
                alt.push('F');
                i += if at(i + 1) == Some('F') { 2 } else { 1 };
            }
            'G' => {
                if at(i + 1) == Some('H') {
                    if i == 0 {
                        pri.push('K');
                        alt.push('K');
                    } else if !is_vowel(at(i.wrapping_sub(1)).unwrap_or('A')) {
                        pri.push('F');
                        alt.push('F');
                    }
                    i += 2;
                } else if at(i + 1) == Some('N') && i + 2 == len {
                    pri.push('N');
                    alt.push('K');
                    i += 2;
                } else if matches!(at(i + 1), Some('E' | 'I' | 'Y')) {
                    pri.push('J');
                    alt.push('K');
                    i += 1;
                } else {
                    pri.push('K');
                    alt.push('K');
                    i += if at(i + 1) == Some('G') { 2 } else { 1 };
                }
            }
            'H' => {
                let prev_vowel = i > 0 && is_vowel(chars[i - 1]);
                let next_vowel = at(i + 1).map(is_vowel).unwrap_or(false);
                if (i == 0 || !prev_vowel) && next_vowel {
                    pri.push('H');
                    alt.push('H');
                    i += 2;
                } else {
                    i += 1;
                }
            }
            'J' => {
                pri.push('J');
                alt.push('H');
                i += if at(i + 1) == Some('J') { 2 } else { 1 };
            }
            'K' => {
                pri.push('K');
                alt.push('K');
                i += if at(i + 1) == Some('K') { 2 } else { 1 };
            }
            'L' => {
                pri.push('L');
                alt.push('L');
                i += if at(i + 1) == Some('L') { 2 } else { 1 };
            }
            'M' => {
                pri.push('M');
                alt.push('M');
                i += if at(i + 1) == Some('M') { 2 } else { 1 };
            }
            'N' => {
                pri.push('N');
                alt.push('N');
                i += if at(i + 1) == Some('N') { 2 } else { 1 };
            }
            'P' => {
                if at(i + 1) == Some('H') {
                    pri.push('F');
                    alt.push('F');
                    i += 2;
                } else {
                    pri.push('P');
                    alt.push('P');
                    i += if matches!(at(i + 1), Some('P' | 'B')) { 2 } else { 1 };
                }
            }
            'Q' => {
                pri.push('K');
                alt.push('K');
                i += if at(i + 1) == Some('Q') { 2 } else { 1 };
            }
            'R' => {
                if at(i + 1) == Some('Z') {
                    pri.push('R');
                    pri.push('X');
                    alt.push('R');
                    i += 2;
                } else {
                    pri.push('R');
                    alt.push('R');
                    i += if at(i + 1) == Some('R') { 2 } else { 1 };
                }
            }
            'S' => {
                if at(i + 1) == Some('H') {
                    pri.push('X');
                    alt.push('X');
                    i += 2;
                } else if at(i + 1) == Some('Z') {
                    pri.push('X');
                    alt.push('S');
                    i += 2;
                } else if matches!(
                    (at(i + 1), at(i + 2)),
                    (Some('I'), Some('O' | 'A'))
                ) {
                    pri.push('X');
                    alt.push('S');
                    i += 3;
                } else {
                    pri.push('S');
                    alt.push('S');
                    i += if at(i + 1) == Some('S') { 2 } else { 1 };
                }
            }
            'T' => {
                if at(i + 1) == Some('H') {
                    pri.push('0');
                    alt.push('T');
                    i += 2;
                } else if matches!(
                    (at(i + 1), at(i + 2)),
                    (Some('I'), Some('O' | 'A'))
                ) {
                    pri.push('X');
                    alt.push('X');
                    i += 3;
                } else {
                    pri.push('T');
                    alt.push('T');
                    i += if matches!(at(i + 1), Some('T' | 'D')) { 2 } else { 1 };
                }
            }
            'V' => {
                pri.push('F');
                alt.push('F');
                i += if at(i + 1) == Some('V') { 2 } else { 1 };
            }
            'W' => {
                if at(i + 1) == Some('R') {
                    pri.push('R');
                    alt.push('R');
                    i += 2;
                } else if i == 0 && (at(1).map(is_vowel).unwrap_or(false) || at(1) == Some('H')) {
                    pri.push('A');
                    alt.push('F');
                    i += 1;
                } else {
                    i += 1;
                }
            }
            'X' => {
                pri.push('K');
                pri.push('S');
                alt.push('K');
                alt.push('S');
                i += if at(i + 1) == Some('X') { 2 } else { 1 };
            }
            'Z' => {
                pri.push('S');
                alt.push('J');
                i += if at(i + 1) == Some('Z') { 2 } else { 1 };
            }
            _ => {
                i += 1;
            }
        }
    }

    pri.truncate(8);
    alt.truncate(8);
    if alt == pri || alt.is_empty() {
        (pri, None)
    } else {
        (pri, Some(alt))
    }
}

/// Returns all distinct non-empty Double Metaphone keys for `input`.
pub fn phonetic_keys_for(input: &str) -> Vec<String> {
    let (pri, alt) = double_metaphone(input);
    let mut out = Vec::new();
    if !pri.is_empty() {
        out.push(pri);
    }
    if let Some(a) = alt {
        if !a.is_empty() && !out.contains(&a) {
            out.push(a);
        }
    }
    out
}

/// Builds voiceless-merged cross-lingual loanword skeletons from an English term so
/// Mandarin phonetic transliterations (such as `"歐布西迪恩"` -> `"Obsidian"` and
/// `"黑達貝斯"` -> `"Heptabase"`) match deterministically.
pub fn english_loanword_skeletons(word: &str) -> Vec<String> {
    let chars: Vec<char> = word
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if chars.is_empty() {
        return Vec::new();
    }

    let is_vowel = |c: char| matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'y');
    let mut raw = String::new();
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if i == 0 && is_vowel(c) {
            raw.push(match c {
                'e' | 'i' => 'E',
                _ => 'O',
            });
            i += 1;
            continue;
        }
        if is_vowel(c) {
            i += 1;
            continue;
        }

        let mapped = match c {
            'b' | 'p' => {
                if c == 'p' && next == Some('h') {
                    i += 1;
                    Some('F')
                } else {
                    Some('P')
                }
            }
            'd' | 't' => {
                if c == 't' && next == Some('h') {
                    i += 1;
                }
                Some('T')
            }
            'g' | 'k' | 'q' => Some('K'),
            'c' => {
                if next == Some('h') {
                    i += 1;
                    Some('J')
                } else if matches!(next, Some('e' | 'i' | 'y')) {
                    Some('S')
                } else {
                    Some('K')
                }
            }
            'f' | 'v' | 'w' => Some('F'),
            's' | 'z' => {
                if c == 's' && next == Some('h') {
                    i += 1;
                }
                Some('S')
            }
            'x' => {
                raw.push('K');
                Some('S')
            }
            'j' => Some('J'),
            'h' => Some('H'),
            'l' => Some('R'),
            'r' => {
                let prev_vowel = i > 0 && is_vowel(chars[i - 1]);
                let next_vowel = next.map(is_vowel).unwrap_or(false);
                if prev_vowel && !next_vowel {
                    None
                } else {
                    Some('R')
                }
            }
            'm' => Some('M'),
            'n' => Some('N'),
            _ => None,
        };

        if let Some(code) = mapped {
            if raw.chars().last() != Some(code) {
                raw.push(code);
            }
        }
        i += 1;
    }

    let mut cluster_reduced = String::with_capacity(raw.len());
    let raw_chars: Vec<char> = raw.chars().collect();
    let mut k = 0;
    while k < raw_chars.len() {
        let cur = raw_chars[k];
        let nxt = raw_chars.get(k + 1).copied();
        if matches!((cur, nxt), ('P', Some('T')) | ('K', Some('T'))) {
            cluster_reduced.push('T');
            k += 2;
        } else {
            cluster_reduced.push(cur);
            k += 1;
        }
    }

    let mut out = vec![raw.clone()];
    if cluster_reduced != raw && !cluster_reduced.is_empty() {
        out.push(cluster_reduced);
    }
    out
}
