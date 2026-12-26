use voxflow_ctx::{AppContextProfile, SurroundingContext};

use crate::fillers::split_punct;

/// Synthesizes spoken developer operators (`dash dash`, `dash`, `underscore`, `@file` tags,
/// literal `newline character` disambiguation) prior to backtracking and formatting.
pub fn synthesize_code_and_cli_tokens(
    input: &str,
    profile: &AppContextProfile,
    surrounding: &SurroundingContext,
) -> String {
    let is_code_or_term = matches!(
        profile,
        AppContextProfile::CodeIde { .. } | AppContextProfile::TerminalCli
    );

    let mut working = disambiguate_literal_newline(input);
    if !is_code_or_term {
        return restore_universal_technical_casing(&working, profile);
    }

    working = synthesize_spoken_cli_flags_and_underscores(&working);
    working = resolve_spoken_at_file_tags(&working, &surrounding.workspace_files);
    if matches!(profile, AppContextProfile::CodeIde { .. }) {
        working = synthesize_ide_prompt_identifiers(&working);
    }
    restore_universal_technical_casing(&working, profile)
}

fn disambiguate_literal_newline(input: &str) -> String {
    let tokens: Vec<&str> = input.split_whitespace().collect();
    if tokens.len() < 3 {
        return input.to_owned();
    }
    let mut out = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        if i + 2 < tokens.len()
            && split_punct(tokens[i]).1.eq_ignore_ascii_case("new")
            && split_punct(tokens[i + 1]).1.eq_ignore_ascii_case("line")
        {
            let next_noun = split_punct(tokens[i + 2]).1.to_ascii_lowercase();
            if matches!(
                next_noun.as_str(),
                "character"
                    | "characters"
                    | "char"
                    | "chars"
                    | "token"
                    | "tokens"
                    | "byte"
                    | "bytes"
                    | "delimiter"
                    | "escape"
                    | "sequence"
            ) {
                out.push("newline".to_owned());
                i += 2;
                continue;
            }
        }
        out.push(tokens[i].to_owned());
        i += 1;
    }
    out.join(" ")
}

fn synthesize_spoken_cli_flags_and_underscores(input: &str) -> String {
    let tokens: Vec<&str> = input.split_whitespace().collect();
    let mut stage1: Vec<String> = Vec::with_capacity(tokens.len());
    let mut i = 0;

    while i < tokens.len() {
        let w = split_punct(tokens[i]).1.to_ascii_lowercase();
        if w == "dash"
            && i + 2 < tokens.len()
            && split_punct(tokens[i + 1]).1.eq_ignore_ascii_case("dash")
        {
            let flag_name = split_punct(tokens[i + 2]).1.to_ascii_lowercase();
            stage1.push(format!("--{flag_name}"));
            i += 3;
            continue;
        }
        if w == "dash" && i + 1 < tokens.len() {
            let flag_name = split_punct(tokens[i + 1]).1;
            if !flag_name.is_empty() && flag_name.chars().all(|c| c.is_ascii_alphanumeric()) {
                stage1.push(format!("-{}", flag_name.to_ascii_lowercase()));
                i += 2;
                continue;
            }
        }
        if w == "double"
            && i + 1 < tokens.len()
            && split_punct(tokens[i + 1]).1.eq_ignore_ascii_case("colon")
        {
            stage1.push("::".to_owned());
            i += 2;
            continue;
        }
        if w == "fat"
            && i + 1 < tokens.len()
            && split_punct(tokens[i + 1]).1.eq_ignore_ascii_case("arrow")
        {
            stage1.push("=>".to_owned());
            i += 2;
            continue;
        }
        stage1.push(tokens[i].to_owned());
        i += 1;
    }

    let mut stage2: Vec<String> = Vec::with_capacity(stage1.len());
    let mut j = 0;
    while j < stage1.len() {
        if j + 1 < stage1.len()
            && stage1[j].eq_ignore_ascii_case("underscore")
            && !stage2.is_empty()
        {
            let prev = stage2.pop().unwrap();
            let next = &stage1[j + 1];
            stage2.push(format!("{prev}_{next}"));
            j += 2;
            continue;
        }
        stage2.push(stage1[j].clone());
        j += 1;
    }

    stage2.join(" ")
}

fn resolve_spoken_at_file_tags(input: &str, workspace_files: &[String]) -> String {
    let tokens: Vec<&str> = input.split_whitespace().collect();
    if tokens.len() < 4 {
        return input.to_owned();
    }
    let mut out: Vec<String> = Vec::with_capacity(tokens.len());
    let mut i = 0;

    while i < tokens.len() {
        if split_punct(tokens[i]).1.eq_ignore_ascii_case("at") {
            let mut dot_pos = None;
            for look in (i + 2)..(i + 7).min(tokens.len().saturating_sub(1)) {
                if split_punct(tokens[look]).1.eq_ignore_ascii_case("dot") {
                    let ext = split_punct(tokens[look + 1]).1.to_ascii_lowercase();
                    if matches!(
                        ext.as_str(),
                        "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "go" | "swift" | "cpp" | "cc"
                            | "c" | "h" | "hpp" | "json" | "toml" | "md" | "yaml" | "yml"
                    ) {
                        dot_pos = Some((look, ext));
                        break;
                    }
                }
            }

            if let Some((d_idx, ext)) = dot_pos {
                let stem_parts: Vec<String> = tokens[i + 1..d_idx]
                    .iter()
                    .map(|t| split_punct(t).1.to_ascii_lowercase())
                    .collect();
                let snake_basename = format!("{}.{ext}", stem_parts.join("_"));
                let flat_basename = format!("{}.{ext}", stem_parts.join(""));

                let matched_ws = workspace_files.iter().find(|wf| {
                    let wf_low = wf.to_ascii_lowercase();
                    let wf_flat: String = wf_low.chars().filter(|&c| c != '_' && c != '-').collect();
                    wf_low.ends_with(&snake_basename) || wf_flat.ends_with(&flat_basename)
                });

                let tag = match matched_ws {
                    Some(full_path) => format!("@{full_path},"),
                    None => format!("@{snake_basename},"),
                };
                out.push(tag);
                i = d_idx + 2;
                continue;
            }
        }
        out.push(tokens[i].to_owned());
        i += 1;
    }

    out.join(" ")
}

fn synthesize_ide_prompt_identifiers(input: &str) -> String {
    let tokens: Vec<&str> = input.split_whitespace().collect();
    let mut out: Vec<String> = Vec::with_capacity(tokens.len());
    let mut i = 0;

    while i < tokens.len() {
        let low = split_punct(tokens[i]).1.to_ascii_lowercase();

        if matches!(low.as_str(), "refactor" | "call" | "implement" | "rename") {
            out.push(tokens[i].to_owned());
            let mut end = i + 1;
            while end < tokens.len() && end <= i + 4 {
                let w = split_punct(tokens[end]).1.to_ascii_lowercase();
                if matches!(
                    w.as_str(),
                    "so" | "to" | "that" | "in" | "with" | "for" | "and" | "into"
                ) {
                    break;
                }
                end += 1;
            }
            if end >= i + 3 && end <= i + 4 {
                let parts: Vec<String> = tokens[i + 1..end]
                    .iter()
                    .map(|t| split_punct(t).1.to_ascii_lowercase())
                    .collect();
                out.push(format!("`{}`", parts.join("_")));
                i = end;
                continue;
            }
        }

        if matches!(low.as_str(), "a" | "an" | "the") {
            let mut kind_pos = None;
            for look in (i + 2)..=(i + 5).min(tokens.len().saturating_sub(1)) {
                let kw = split_punct(tokens[look]).1.to_ascii_lowercase();
                if matches!(kw.as_str(), "struct" | "enum" | "trait" | "interface") {
                    kind_pos = Some(look);
                    break;
                }
            }
            if let Some(k_idx) = kind_pos {
                if k_idx >= i + 3 {
                    out.push(tokens[i].to_owned());
                    let pascal: String = tokens[i + 1..k_idx]
                        .iter()
                        .map(|t| {
                            let s = split_punct(t).1.to_ascii_lowercase();
                            let mut chars = s.chars();
                            match chars.next() {
                                Some(first) => {
                                    format!("{}{}", first.to_ascii_uppercase(), chars.as_str())
                                }
                                None => String::new(),
                            }
                        })
                        .collect();
                    out.push(format!("`{pascal}`"));
                    out.push(tokens[k_idx].to_owned());
                    i = k_idx + 1;
                    continue;
                }
            }
        }

        if matches!(low.as_str(), "returns" | "return") && i + 2 < tokens.len() {
            let field_stem = split_punct(tokens[i + 1]).1.to_ascii_lowercase();
            let unit_suffix = split_punct(tokens[i + 2]).1.to_ascii_lowercase();
            if matches!(
                unit_suffix.as_str(),
                "ms" | "ns" | "us" | "id" | "bytes" | "count" | "len"
            ) {
                out.push(tokens[i].to_owned());
                out.push(format!("`{field_stem}_{unit_suffix}`"));
                i += 3;
                continue;
            }
        }

        out.push(tokens[i].to_owned());
        i += 1;
    }

    out.join(" ")
}

/// Restores canonical capitalization and formatting of well-known technical terms, frameworks,
/// protocols, and product identifiers without mutating surrounding prose.
pub fn restore_universal_technical_casing(input: &str, profile: &AppContextProfile) -> String {
    let mut s = input.to_owned();

    const PHRASE_REPLACEMENTS: &[(&str, &str)] = &[
        ("input method kit", "InputMethodKit"),
        ("oom killed", "OOMKilled"),
        ("OOM killed", "OOMKilled"),
        ("utf 8", "UTF-8"),
        ("UTF 8", "UTF-8"),
        ("utf-8", "UTF-8"),
        ("onnx runtime", "ONNX Runtime"),
        ("apple silicon", "Apple Silicon"),
        ("ubuntu linux", "Ubuntu Linux"),
    ];

    for &(pat, canon) in PHRASE_REPLACEMENTS {
        s = replace_ascii_phrase_case_insensitive(&s, pat, canon);
    }

    let has_cjk = s.chars().any(voxflow_dict::is_cjk_han);
    if has_cjk {
        s = replace_ascii_phrase_case_insensitive(&s, "pull request", "Pull Request");
    }

    let is_code_prompt_with_cjk = has_cjk
        && matches!(
            profile,
            AppContextProfile::CodeIde { .. } | AppContextProfile::TerminalCli
        );

    let has_k8s_context = s.to_ascii_lowercase().contains("kubernetes")
        || s.to_ascii_lowercase().contains("kubectl");

    let mut result = String::with_capacity(s.len() + 8);
    let mut idx = 0_usize;
    let bytes = s.as_bytes();

    while idx < bytes.len() {
        if bytes[idx] == b'`' {
            if let Some(close_rel) = s[idx + 1..].find('`') {
                let end = idx + 1 + close_rel + 1;
                result.push_str(&s[idx..end]);
                idx = end;
                continue;
            }
        }
        if bytes[idx] == b'@' {
            let start = idx;
            idx += 1;
            while idx < bytes.len() && !bytes[idx].is_ascii_whitespace() {
                idx += 1;
            }
            result.push_str(&s[start..idx]);
            continue;
        }
        if bytes[idx].is_ascii_alphabetic() {
            let start = idx;
            while idx < bytes.len()
                && (bytes[idx].is_ascii_alphanumeric() || bytes[idx] == b'_' || bytes[idx] == b'-')
            {
                idx += 1;
            }
            let word = &s[start..idx];
            let mapped = canonical_single_tech_token(word, has_k8s_context);
            if is_code_prompt_with_cjk && matches!(mapped, "InputMethodKit" | "NSPanel") {
                result.push('`');
                result.push_str(mapped);
                result.push('`');
            } else {
                result.push_str(mapped);
            }
            continue;
        }

        let ch = s[idx..].chars().next().unwrap();
        result.push(ch);
        idx += ch.len_utf8();
    }

    result
}

fn canonical_single_tech_token(word: &str, has_k8s_context: bool) -> &str {
    if word.contains('_') || word.starts_with('-') {
        return word;
    }
    let low = word.to_ascii_lowercase();
    match low.as_str() {
        "json" => "JSON",
        "api" => "API",
        "qa" => "QA",
        "vulkan" => "Vulkan",
        "figma" => "Figma",
        "kubernetes" => "Kubernetes",
        "prometheus" => "Prometheus",
        "linux" => "Linux",
        "ubuntu" => "Ubuntu",
        "macos" => "macOS",
        "ios" => "iOS",
        "fcitx5" => "Fcitx5",
        "ncnn" => "ncnn",
        "nspanel" => "NSPanel",
        "inputmethodkit" => "InputMethodKit",
        "oomkilled" => "OOMKilled",
        "utf-8" => "UTF-8",
        "pod" if has_k8s_context => "Pod",
        _ => word,
    }
}

fn replace_ascii_phrase_case_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    let h_low = haystack.to_ascii_lowercase();
    let n_low = needle.to_ascii_lowercase();
    if !h_low.contains(&n_low) {
        return haystack.to_owned();
    }

    let mut out = String::with_capacity(haystack.len());
    let mut cursor = 0_usize;

    while let Some(rel) = h_low[cursor..].find(&n_low) {
        let match_start = cursor + rel;
        let match_end = match_start + n_low.len();

        let prev_ok = match_start == 0
            || !haystack[..match_start]
                .chars()
                .last()
                .map(|c| c.is_ascii_alphanumeric())
                .unwrap_or(false);
        let next_ok = match_end == haystack.len()
            || !haystack[match_end..]
                .chars()
                .next()
                .map(|c| c.is_ascii_alphanumeric())
                .unwrap_or(false);

        if prev_ok && next_ok {
            out.push_str(&haystack[cursor..match_start]);
            out.push_str(replacement);
            cursor = match_end;
        } else {
            let step = haystack[match_start..].chars().next().unwrap().len_utf8();
            out.push_str(&haystack[cursor..match_start + step]);
            cursor = match_start + step;
        }
    }

    out.push_str(&haystack[cursor..]);
    out
}
