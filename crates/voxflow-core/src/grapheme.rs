use serde::{Deserialize, Serialize};

/// Bounded two-line tail projection of a live streaming ghost transcript.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GhostTailPreview {
    pub text: String,
    pub has_top_fade: bool,
    pub visual_lines: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClusterClass {
    Cr,
    Lf,
    Control,
    Extend,
    Zwj,
    RegionalIndicator,
    Prepend,
    SpacingMark,
    HangulL,
    HangulV,
    HangulT,
    HangulLv,
    HangulLvt,
    ExtendedPictographic,
    Other,
}

fn classify_char(ch: char) -> ClusterClass {
    let cp = ch as u32;
    match cp {
        0x000D => ClusterClass::Cr,
        0x000A => ClusterClass::Lf,
        0x200D => ClusterClass::Zwj,
        0x0000..=0x001F
        | 0x007F..=0x009F
        | 0x00AD
        | 0x200B
        | 0x200E..=0x200F
        | 0x2028..=0x202E
        | 0x2060..=0x206F
        | 0xFEFF
        | 0xFFF9..=0xFFFB => ClusterClass::Control,
        0x1F1E6..=0x1F1FF => ClusterClass::RegionalIndicator,
        0x0600..=0x0605 | 0x06DD | 0x070F | 0x0890..=0x0891 | 0x08E2 => ClusterClass::Prepend,
        0x1100..=0x115F | 0xA960..=0xA97C => ClusterClass::HangulL,
        0x1160..=0x11A7 | 0xD7B0..=0xD7C6 => ClusterClass::HangulV,
        0x11A8..=0x11FF | 0xD7CB..=0xD7FB => ClusterClass::HangulT,
        0xAC00..=0xD7A3 => {
            if (cp - 0xAC00) % 28 == 0 {
                ClusterClass::HangulLv
            } else {
                ClusterClass::HangulLvt
            }
        }
        0x0300..=0x036F
        | 0x0483..=0x0489
        | 0x0591..=0x05BD
        | 0x05BF
        | 0x05C1..=0x05C2
        | 0x05C4..=0x05C5
        | 0x05C7
        | 0x0610..=0x061A
        | 0x064B..=0x065F
        | 0x0670
        | 0x06D6..=0x06DC
        | 0x06DF..=0x06E4
        | 0x06E7..=0x06E8
        | 0x06EA..=0x06ED
        | 0x0711
        | 0x0730..=0x074A
        | 0x07A6..=0x07B0
        | 0x07EB..=0x07F3
        | 0x0900..=0x0902
        | 0x093A
        | 0x093C
        | 0x0941..=0x0948
        | 0x094D
        | 0x0951..=0x0957
        | 0x0962..=0x0963
        | 0x0E31
        | 0x0E34..=0x0E3A
        | 0x0E47..=0x0E4E
        | 0x1AB0..=0x1AFF
        | 0x1DC0..=0x1DFF
        | 0x200C
        | 0x20D0..=0x20FF
        | 0xFE00..=0xFE0F
        | 0xFE20..=0xFE2F
        | 0x1F3FB..=0x1F3FF
        | 0xE0020..=0xE007F
        | 0xE0100..=0xE01EF => ClusterClass::Extend,
        0x0903
        | 0x093B
        | 0x093E..=0x0940
        | 0x0949..=0x094C
        | 0x094E..=0x094F
        | 0x0E33
        | 0x0E40..=0x0E44 => ClusterClass::SpacingMark,
        _ if is_extended_pictographic(cp) => ClusterClass::ExtendedPictographic,
        _ => ClusterClass::Other,
    }
}

const fn is_extended_pictographic(cp: u32) -> bool {
    matches!(
        cp,
        0x203C
            | 0x2049
            | 0x2122
            | 0x2139
            | 0x2194..=0x2199
            | 0x21A9..=0x21AA
            | 0x231A..=0x231B
            | 0x2328
            | 0x23CF
            | 0x23E9..=0x23F3
            | 0x23F8..=0x23FA
            | 0x24C2
            | 0x25AA..=0x25AB
            | 0x25B6
            | 0x25C0
            | 0x25FB..=0x25FE
            | 0x2600..=0x27BF
            | 0x2934..=0x2935
            | 0x2B05..=0x2B07
            | 0x2B1B..=0x2B1C
            | 0x2B50
            | 0x2B55
            | 0x3030
            | 0x303D
            | 0x3297
            | 0x3299
            | 0x1F000..=0x1FAFF
    )
}

const fn is_east_asian_wide(cp: u32) -> bool {
    matches!(
        cp,
        0x1100..=0x115F
            | 0x2329..=0x232A
            | 0x2E80..=0x303E
            | 0x3040..=0x33BF
            | 0x3400..=0x4DBF
            | 0x4E00..=0xA4CF
            | 0xA960..=0xA97C
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6B
            | 0xFF01..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x3FFFD
    )
}

/// Estimates display column width (`1` or `2`) for a single extended grapheme cluster.
pub fn cluster_visual_columns(cluster: &str) -> usize {
    let mut cols = 0usize;
    for ch in cluster.chars() {
        let cp = ch as u32;
        if cp == 0xFE0F || is_extended_pictographic(cp) || is_east_asian_wide(cp) {
            return 2;
        }
        if matches!(
            classify_char(ch),
            ClusterClass::RegionalIndicator
        ) {
            return 2;
        }
        if !matches!(
            classify_char(ch),
            ClusterClass::Extend | ClusterClass::Zwj | ClusterClass::Control
        ) {
            cols = 1;
        }
    }
    cols.max(1)
}

/// Segments `text` into Unicode UAX #29 extended grapheme cluster slices (`(byte_start, slice)`).
///
/// Reference: Unicode Standard Annex #29 (`https://www.unicode.org/reports/tr29/`).
pub fn grapheme_indices(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    if text.is_empty() {
        return out;
    }

    let mut chars = text.char_indices().peekable();
    let Some((first_idx, first_ch)) = chars.next() else {
        return out;
    };

    let mut cluster_start = first_idx;
    let mut prev_class = classify_char(first_ch);
    let mut picto_ready_for_zwj = prev_class == ClusterClass::ExtendedPictographic;
    let mut ri_run_len: usize = usize::from(prev_class == ClusterClass::RegionalIndicator);

    for (idx, ch) in chars {
        let next_class = classify_char(ch);
        let join = should_join(
            prev_class,
            next_class,
            picto_ready_for_zwj,
            ri_run_len,
        );

        if !join {
            out.push((cluster_start, &text[cluster_start..idx]));
            cluster_start = idx;
            picto_ready_for_zwj = next_class == ClusterClass::ExtendedPictographic;
            ri_run_len = usize::from(next_class == ClusterClass::RegionalIndicator);
        } else {
            picto_ready_for_zwj = match next_class {
                ClusterClass::ExtendedPictographic => true,
                ClusterClass::Extend | ClusterClass::Zwj => picto_ready_for_zwj,
                _ => false,
            };
            if next_class == ClusterClass::RegionalIndicator {
                ri_run_len += 1;
            } else {
                ri_run_len = 0;
            }
        }
        prev_class = next_class;
    }

    out.push((cluster_start, &text[cluster_start..]));
    out
}

const fn should_join(
    prev: ClusterClass,
    next: ClusterClass,
    picto_chain: bool,
    ri_run_len: usize,
) -> bool {
    if matches!(prev, ClusterClass::Cr) && matches!(next, ClusterClass::Lf) {
        return true;
    }
    if matches!(prev, ClusterClass::Control | ClusterClass::Cr | ClusterClass::Lf)
        || matches!(next, ClusterClass::Control | ClusterClass::Cr | ClusterClass::Lf)
    {
        return false;
    }
    if matches!(prev, ClusterClass::HangulL)
        && matches!(
            next,
            ClusterClass::HangulL
                | ClusterClass::HangulV
                | ClusterClass::HangulLv
                | ClusterClass::HangulLvt
        )
    {
        return true;
    }
    if matches!(prev, ClusterClass::HangulLv | ClusterClass::HangulV)
        && matches!(next, ClusterClass::HangulV | ClusterClass::HangulT)
    {
        return true;
    }
    if matches!(prev, ClusterClass::HangulLvt | ClusterClass::HangulT)
        && matches!(next, ClusterClass::HangulT)
    {
        return true;
    }
    if matches!(
        next,
        ClusterClass::Extend | ClusterClass::Zwj | ClusterClass::SpacingMark
    ) {
        return true;
    }
    if matches!(prev, ClusterClass::Prepend) {
        return true;
    }
    if matches!(prev, ClusterClass::Zwj)
        && matches!(next, ClusterClass::ExtendedPictographic)
        && picto_chain
    {
        return true;
    }
    if matches!(prev, ClusterClass::RegionalIndicator)
        && matches!(next, ClusterClass::RegionalIndicator)
        && ri_run_len % 2 == 1
    {
        return true;
    }
    false
}

/// Truncates `text` from the end so its UTF-8 byte length is `<= max_bytes` without splitting
/// any UTF-8 codepoint or extended grapheme cluster.
pub fn truncate_utf8_grapheme_safe(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    if max_bytes == 0 {
        return "";
    }
    let mut safe_end = 0usize;
    for (start, cluster) in grapheme_indices(text) {
        let end = start + cluster.len();
        if end > max_bytes {
            break;
        }
        safe_end = end;
    }
    &text[..safe_end]
}

/// Computes an `O(1)` tail-sliced preview bounded to `max_lines` visual lines of
/// `max_cols_per_line` columns, preserving exact Unicode grapheme clusters (`break-ui` #1 & #4).
pub fn tail_slice_ghost_preview(
    text: &str,
    max_lines: usize,
    max_cols_per_line: usize,
) -> GhostTailPreview {
    if text.is_empty() || max_lines == 0 || max_cols_per_line == 0 {
        return GhostTailPreview::default();
    }

    let max_window_bytes = max_lines
        .saturating_mul(max_cols_per_line)
        .saturating_mul(16)
        .max(256);

    let (window_offset, suffix) = if text.len() <= max_window_bytes {
        (0usize, text)
    } else {
        let mut idx = text.len() - max_window_bytes;
        while idx < text.len() && !text.is_char_boundary(idx) {
            idx += 1;
        }
        for (rel, ch) in text[idx..].char_indices() {
            if !matches!(
                classify_char(ch),
                ClusterClass::Extend
                    | ClusterClass::Zwj
                    | ClusterClass::SpacingMark
                    | ClusterClass::RegionalIndicator
            ) {
                idx += rel;
                break;
            }
        }
        (idx, &text[idx..])
    };

    let clusters = grapheme_indices(suffix);
    if clusters.is_empty() {
        return GhostTailPreview::default();
    }

    let mut lines_used = 1usize;
    let mut cols_on_current_line = 0usize;
    let mut chosen_cluster_idx = clusters.len();

    for (i, &(_, cluster)) in clusters.iter().enumerate().rev() {
        if cluster == "\n" || cluster == "\r\n" || cluster == "\r" {
            if lines_used >= max_lines {
                break;
            }
            lines_used += 1;
            cols_on_current_line = 0;
            chosen_cluster_idx = i + 1;
            continue;
        }

        let width = cluster_visual_columns(cluster).min(max_cols_per_line);
        if cols_on_current_line + width > max_cols_per_line {
            if lines_used >= max_lines {
                break;
            }
            lines_used += 1;
            cols_on_current_line = width;
        } else {
            cols_on_current_line += width;
        }
        chosen_cluster_idx = i;
    }

    if chosen_cluster_idx >= clusters.len() {
        chosen_cluster_idx = clusters.len() - 1;
    }

    let rel_byte_start = clusters[chosen_cluster_idx].0;
    let abs_byte_start = window_offset + rel_byte_start;
    let sliced = &text[abs_byte_start..];

    GhostTailPreview {
        text: sliced.to_owned(),
        has_top_fade: abs_byte_start > 0,
        visual_lines: lines_used,
    }
}
