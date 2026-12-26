use voxflow_types::{AppContextProfile, ChineseScriptVariant, SurroundingContext};

/// Linux Fcitx5 password capability bit (`CapabilityFlag::Password = 1 << 3`).
pub const FCITX5_CAPABILITY_PASSWORD: u64 = 1 << 3;
/// Linux IBus password input purpose constant (`IBUS_INPUT_PURPOSE_PASSWORD = 8`).
pub const IBUS_PURPOSE_PASSWORD: u32 = 8;
/// Linux IBus PIN input purpose constant (`IBUS_INPUT_PURPOSE_PIN = 9`).
pub const IBUS_PURPOSE_PIN: u32 = 9;

/// Raw OS window, accessibility, browser URL, and IME capability signals collected at trigger press.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WindowSignals {
    pub window_class: String,
    pub executable_basename: String,
    pub bundle_id: String,
    pub app_name: String,
    pub window_title: String,
    pub browser_url: Option<String>,
    pub element_role: Option<String>,
    pub fcitx_capability_flags: u64,
    pub ibus_input_purpose: Option<u32>,
    pub os_secure_input_flag: bool,
}

impl WindowSignals {
    /// Constructs [`WindowSignals`] directly from a [`SurroundingContext`] snapshot.
    pub fn from_surrounding(ctx: &SurroundingContext) -> Self {
        Self {
            window_class: ctx.app_name.clone(),
            executable_basename: ctx.app_name.clone(),
            bundle_id: ctx.app_id.clone(),
            app_name: ctx.app_name.clone(),
            window_title: ctx.window_title.clone(),
            browser_url: extract_url_hint(&ctx.app_name)
                .or_else(|| extract_url_hint(&ctx.window_title))
                .map(str::to_owned),
            element_role: None,
            fcitx_capability_flags: 0,
            ibus_input_purpose: None,
            os_secure_input_flag: ctx.is_secure_field,
        }
    }
}

/// Infers the target [`ChineseScriptVariant`] from an explicit override or BCP-47/POSIX locale tag.
pub fn infer_chinese_script(
    locale: &str,
    explicit: Option<ChineseScriptVariant>,
) -> ChineseScriptVariant {
    if let Some(variant) = explicit {
        return variant;
    }
    let norm = locale.trim().to_ascii_lowercase().replace('_', "-");
    if norm.contains("zh-hk")
        || norm.contains("zh-mo")
        || norm.contains("hant-hk")
        || norm.starts_with("yue")
    {
        ChineseScriptVariant::TraditionalHk
    } else if norm.contains("zh-tw") || norm.contains("zh-hant") || norm.contains("hant-tw") {
        ChineseScriptVariant::TraditionalTw
    } else {
        ChineseScriptVariant::Simplified
    }
}

/// Detects password or secure text fields across Linux (Fcitx5/IBus/AT-SPI), Windows (UIA/Win32),
/// macOS (`AXSecureTextField` / `IsSecureEventInputEnabled`), iOS (`isSecureTextEntry`), and terminal prompts.
pub fn detect_secure_field(signals: &WindowSignals, surrounding: &SurroundingContext) -> bool {
    if signals.os_secure_input_flag || surrounding.is_secure_field {
        return true;
    }
    if (signals.fcitx_capability_flags & FCITX5_CAPABILITY_PASSWORD) != 0 {
        return true;
    }
    if matches!(
        signals.ibus_input_purpose,
        Some(IBUS_PURPOSE_PASSWORD | IBUS_PURPOSE_PIN)
    ) {
        return true;
    }

    if let Some(role) = &signals.element_role {
        let r = role.to_ascii_lowercase();
        if r.contains("securetextfield")
            || r.contains("password")
            || r.contains("issecuretextentry")
            || r.contains("uia_ispassword")
            || r.contains("es_password")
        {
            return true;
        }
    }

    let exec_low = signals.executable_basename.to_ascii_lowercase();
    let bundle_low = signals.bundle_id.to_ascii_lowercase();
    if exec_low == "credentialuibroker.exe"
        || bundle_low.contains("securityagent")
        || exec_low == "polkit-gnome-authentication-agent-1"
    {
        return true;
    }

    let before_trim = surrounding.cursor_before.trim_end();
    let before_low = before_trim.to_ascii_lowercase();
    if before_low.ends_with("password:")
        || before_low.ends_with("passphrase:")
        || before_low.ends_with("enter pin:")
        || (before_low.contains("[sudo] password for ") && before_low.ends_with(':'))
        || (before_low.contains("enter passphrase for key") && before_low.ends_with(':'))
    {
        return true;
    }

    false
}

/// Classifies raw OS window, URL, and selection context into one of VoxFlow's canonical
/// zero-config [`AppContextProfile`] variants.
pub fn classify_context(
    signals: &WindowSignals,
    surrounding: &SurroundingContext,
) -> AppContextProfile {
    if let Some(selected) = &surrounding.selected_text {
        if !selected.trim().is_empty() {
            return AppContextProfile::SelectedTextCommand {
                selected_text: selected.clone(),
            };
        }
    }

    if let Some(url) = signals
        .browser_url
        .as_deref()
        .or_else(|| extract_url_hint(&signals.app_name))
        .or_else(|| extract_url_hint(&signals.window_title))
    {
        if let Some(url_profile) = classify_browser_url(url, surrounding) {
            return url_profile;
        }
    }

    let combined = format!(
        "{} {} {} {}",
        signals.bundle_id, signals.window_class, signals.executable_basename, signals.app_name
    )
    .to_ascii_lowercase();
    let title_low = signals.window_title.to_ascii_lowercase();

    if is_terminal_match(&combined) {
        return AppContextProfile::TerminalCli;
    }

    if is_code_ide_match(&combined) {
        let language_hint = infer_code_language(&title_low, &surrounding.workspace_files);
        return AppContextProfile::CodeIde { language_hint };
    }

    if is_email_match(&combined, &title_low) {
        return AppContextProfile::Email;
    }

    if is_prose_docs_match(&combined, &title_low) {
        return AppContextProfile::ProseDocument;
    }

    if is_chat_messaging_match(&combined) {
        return AppContextProfile::ChatMessaging;
    }

    AppContextProfile::ProseDocument
}

fn classify_browser_url(url: &str, surrounding: &SurroundingContext) -> Option<AppContextProfile> {
    let low = url.to_ascii_lowercase();
    if low.contains("mail.google.com")
        || low.contains("outlook.live.com")
        || low.contains("outlook.office.com")
        || low.contains("mail.proton.me")
        || low.contains("fastmail.com")
        || low.contains("mail.yahoo.com")
        || low.contains("hey.com")
    {
        return Some(AppContextProfile::Email);
    }
    if low.contains("github.dev")
        || low.contains("vscode.dev")
        || low.contains("codespaces")
        || low.contains("replit.com")
        || low.contains("codepen.io")
    {
        let language_hint = infer_code_language(&low, &surrounding.workspace_files);
        return Some(AppContextProfile::CodeIde { language_hint });
    }
    if low.contains("app.slack.com")
        || low.contains("discord.com")
        || low.contains("web.whatsapp.com")
        || low.contains("web.telegram.org")
        || low.contains("teams.microsoft.com")
        || low.contains("wx.qq.com")
        || low.contains("messenger.com")
    {
        return Some(AppContextProfile::ChatMessaging);
    }
    if low.contains("docs.google.com")
        || low.contains("notion.so")
        || low.contains("linear.app")
        || low.contains("feishu.cn/docs")
        || low.contains("feishu.cn/docx")
        || low.contains("larksuite.com/docs")
        || low.contains("larksuite.com/docx")
        || low.contains("overleaf.com")
        || low.contains("coda.io")
    {
        return Some(AppContextProfile::ProseDocument);
    }
    None
}

fn extract_url_hint(text: &str) -> Option<&str> {
    for token in text.split(|c: char| c.is_whitespace() || c == '(' || c == ')') {
        let trimmed = token.trim_matches(|c: char| c == '\'' || c == '"' || c == ',' || c == ';');
        if trimmed.starts_with("https://")
            || trimmed.starts_with("http://")
            || trimmed.contains(".google.com")
            || trimmed.contains("notion.so")
            || trimmed.contains("outlook.office.com")
            || trimmed.contains("outlook.live.com")
            || trimmed.contains("app.slack.com")
            || trimmed.contains("github.dev")
            || trimmed.contains("vscode.dev")
        {
            return Some(trimmed);
        }
    }
    None
}

fn is_terminal_match(combined: &str) -> bool {
    const TERMINAL_NEEDLES: &[&str] = &[
        "ghostty",
        "kitty",
        "alacritty",
        "wezterm",
        "iterm2",
        "com.googlecode.iterm2",
        "com.apple.terminal",
        "gnome-terminal",
        "org.gnome.terminal",
        "org.gnome.console",
        "konsole",
        "windowsterminal",
        "windows terminal",
        "wt.exe",
        "powershell",
        "pwsh",
        "cmd.exe",
        "dev.warp.warp",
        "warp-terminal",
        "foot",
        "xterm",
        "urxvt",
        "tilix",
        "terminator",
    ];
    TERMINAL_NEEDLES.iter().any(|n| combined.contains(n))
}

fn is_code_ide_match(combined: &str) -> bool {
    const IDE_NEEDLES: &[&str] = &[
        "vscode",
        "vs code",
        "vscodium",
        "code.exe",
        "cursor",
        "com.todesktop.230313mzl4w4u92",
        "windsurf",
        "dev.zed.zed",
        "zed",
        "com.apple.dt.xcode",
        "xcode",
        "jetbrains",
        "rustrover",
        "intellij",
        "pycharm",
        "clion",
        "goland",
        "webstorm",
        "android studio",
        "neovim",
        "nvim",
        "gvim",
        "emacs",
        "sublime_text",
        "sublime text",
        "fleet",
    ];
    IDE_NEEDLES.iter().any(|n| combined.contains(n))
}

fn is_email_match(combined: &str, title_low: &str) -> bool {
    const EMAIL_NEEDLES: &[&str] = &[
        "com.apple.mail",
        "com.apple.mobilemail",
        "apple mail",
        "com.microsoft.outlook",
        "outlook",
        "olk.exe",
        "thunderbird",
        "superhuman",
        "protonmail",
        "proton mail",
        "com.readdle.smartemail",
        "mimestream",
        "geary",
        "evolution",
        "com.google.chrome.gmail",
        "gmail",
    ];
    EMAIL_NEEDLES
        .iter()
        .any(|n| combined.contains(n) || title_low.contains("gmail"))
}

fn is_prose_docs_match(combined: &str, title_low: &str) -> bool {
    const DOCS_NEEDLES: &[&str] = &[
        "notion.id",
        "notion",
        "md.obsidian",
        "obsidian",
        "heptabase",
        "com.google.chrome.docs",
        "google docs",
        "com.bytedance.feishu.docs",
        "feishu docs",
        "lark docs",
        "com.linear",
        "linear",
        "com.microsoft.word",
        "winword.exe",
        "com.apple.iwork.pages",
        "com.apple.notes",
        "apple notes",
        "net.shinyfrog.bear",
        "com.lukilabs.lukiapp",
        "libreoffice",
        "soffice",
        "typora",
        "logseq",
        "ulysses",
    ];
    DOCS_NEEDLES
        .iter()
        .any(|n| combined.contains(n) || title_low.contains("google docs"))
}

fn is_chat_messaging_match(combined: &str) -> bool {
    const CHAT_NEEDLES: &[&str] = &[
        "slack",
        "com.tinyspeck.slackmacgap",
        "discord",
        "wechat",
        "xinwechat",
        "telegram",
        "whatsapp",
        "mobilesms",
        "imessage",
        "com.microsoft.teams",
        "microsoft teams",
        "teams.exe",
        "dingtalk",
        "feishu",
        "lark",
        "signal",
        "jp.naver.line",
        "mattermost",
        "zulip",
        "element",
    ];
    CHAT_NEEDLES.iter().any(|n| combined.contains(n))
}

fn infer_code_language(title_low: &str, workspace_files: &[String]) -> Option<String> {
    let candidates = core::iter::once(title_low).chain(workspace_files.iter().map(String::as_str));
    for item in candidates {
        let low = item.to_ascii_lowercase();
        if low.ends_with(".rs") || low.contains(".rs ") {
            return Some("rust".to_owned());
        }
        if low.ends_with(".swift") || low.contains(".swift ") {
            return Some("swift".to_owned());
        }
        if low.ends_with(".ts") || low.ends_with(".tsx") {
            return Some("typescript".to_owned());
        }
        if low.ends_with(".js") || low.ends_with(".jsx") {
            return Some("javascript".to_owned());
        }
        if low.ends_with(".py") {
            return Some("python".to_owned());
        }
        if low.ends_with(".go") {
            return Some("go".to_owned());
        }
        if low.ends_with(".cpp")
            || low.ends_with(".cc")
            || low.ends_with(".c")
            || low.ends_with(".h")
            || low.ends_with(".hpp")
        {
            return Some("cpp".to_owned());
        }
    }
    None
}
