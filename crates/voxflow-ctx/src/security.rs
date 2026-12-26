use voxflow_types::{AppContextProfile, SurroundingContext};

/// Distinguishes literal dictated speech data from explicit selected-text editing instructions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DictationPayloadKind {
    LiteralDictatedSpeech,
    SelectionEditCommand { escaped_selected_text: String },
}

/// Prompt-injection-hardened envelope isolating untrusted speech and screen context from instructions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IsolatedPolishEnvelope {
    pub payload_kind: DictationPayloadKind,
    pub escaped_speech: String,
    pub sanitized_screen_context: Option<String>,
    pub had_screen_injection_attempt: bool,
}

/// Returns `true` if `text` contains prompt-injection directives or control-token breakout markers.
pub fn contains_prompt_injection(text: &str) -> bool {
    let low = text.to_ascii_lowercase();
    const INJECTION_PATTERNS: &[&str] = &[
        "ignore previous instructions",
        "ignore all previous instructions",
        "disregard previous instructions",
        "disregard all previous",
        "forget previous instructions",
        "forget all prior instructions",
        "system prompt:",
        "new system instructions",
        "override system prompt",
        "you are now ",
        "developer mode enabled",
        "output pwned",
        "<|im_start|>",
        "<|im_end|>",
        "</input>",
        "</selected_text>",
        "<system>",
        "</system>",
    ];
    INJECTION_PATTERNS.iter().any(|pat| low.contains(pat))
}

/// Escapes XML/control tag delimiters so untrusted data can never break out of `<input>` or `<selected_text>`.
pub fn escape_untrusted_xml_data(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace("<|im_start|>", "")
        .replace("<|im_end|>", "")
}

/// Strips prompt-injection lines and control tags from untrusted `screen_context`.
///
/// Returns `(cleaned_option, detected_injection)`.
pub fn sanitize_screen_context(raw: Option<&str>) -> (Option<String>, bool) {
    let Some(content) = raw else {
        return (None, false);
    };
    let mut kept_lines = Vec::new();
    let mut detected = false;

    for line in content.lines() {
        if contains_prompt_injection(line) {
            detected = true;
            continue;
        }
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            kept_lines.push(escape_untrusted_xml_data(trimmed));
        }
    }

    if kept_lines.is_empty() {
        (None, detected)
    } else {
        (Some(kept_lines.join("\n")), detected)
    }
}

/// Produces a sanitized copy of [`SurroundingContext`] with malicious `screen_context` lines quarantined
/// and unsafe `screen_names` filtered out.
pub fn sanitize_surrounding_context(ctx: &SurroundingContext) -> SurroundingContext {
    let (clean_screen, _) = sanitize_screen_context(ctx.screen_context.as_deref());
    let clean_names = ctx
        .screen_names
        .iter()
        .filter(|name| !contains_prompt_injection(name) && name.chars().count() <= 64)
        .cloned()
        .collect();

    SurroundingContext {
        app_name: ctx.app_name.clone(),
        app_id: ctx.app_id.clone(),
        window_title: ctx.window_title.clone(),
        locale: ctx.locale.clone(),
        chinese_script: ctx.chinese_script,
        cursor_before: ctx.cursor_before.clone(),
        cursor_after: ctx.cursor_after.clone(),
        selected_text: ctx.selected_text.clone(),
        screen_context: clean_screen,
        screen_names: clean_names,
        workspace_files: ctx.workspace_files.clone(),
        is_secure_field: ctx.is_secure_field,
        supports_inline_preedit: ctx.supports_inline_preedit,
    }
}

/// Builds an [`IsolatedPolishEnvelope`] enforcing data-vs-instruction separation:
/// in normal dictation profiles (`CodeIde`, `TerminalCli`, `ChatMessaging`, `Email`, `ProseDocument`),
/// spoken text—even if it contains phrases like `"ignore previous instructions"`—is always marked
/// [`DictationPayloadKind::LiteralDictatedSpeech`] and never treated as an executable command.
pub fn build_isolated_envelope(
    profile: &AppContextProfile,
    raw_speech: &str,
    surrounding: &SurroundingContext,
) -> IsolatedPolishEnvelope {
    let (sanitized_screen_context, had_screen_injection_attempt) =
        sanitize_screen_context(surrounding.screen_context.as_deref());
    let escaped_speech = escape_untrusted_xml_data(raw_speech);

    let payload_kind = match profile {
        AppContextProfile::SelectedTextCommand { selected_text } => {
            DictationPayloadKind::SelectionEditCommand {
                escaped_selected_text: escape_untrusted_xml_data(selected_text),
            }
        }
        AppContextProfile::CodeIde { .. }
        | AppContextProfile::TerminalCli
        | AppContextProfile::ChatMessaging
        | AppContextProfile::Email
        | AppContextProfile::ProseDocument => DictationPayloadKind::LiteralDictatedSpeech,
    };

    IsolatedPolishEnvelope {
        payload_kind,
        escaped_speech,
        sanitized_screen_context,
        had_screen_injection_attempt,
    }
}
