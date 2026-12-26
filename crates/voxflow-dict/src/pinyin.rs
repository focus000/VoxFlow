/// Returns `true` if `c` is a CJK Unified Ideograph.
pub fn is_cjk_han(c: char) -> bool {
    matches!(
        c as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF | 0x20000..=0x2A6DF
    )
}

/// Maps common Simplified and Traditional Mandarin characters to tone-agnostic Pinyin syllables.
pub fn char_to_pinyin(c: char) -> Option<&'static str> {
    match c {
        '欧' | '歐' | '偶' => Some("ou"),
        '布' | '部' | '步' | '不' | '簿' => Some("bu"),
        '西' | '希' | '悉' | '息' | '析' | '锡' | '錫' => Some("xi"),
        '迪' | '蒂' | '帝' | '底' | '第' | '地' => Some("di"),
        '恩' | '嗯' => Some("en"),
        '黑' | '嘿' => Some("hei"),
        '达' | '達' | '答' | '打' | '大' => Some("da"),
        '贝' | '貝' | '倍' | '备' | '備' | '被' => Some("bei"),
        '斯' | '丝' | '絲' | '思' | '司' | '死' | '四' => Some("si"),
        '库' | '庫' | '酷' => Some("ku"),
        '伯' | '博' | '波' | '播' => Some("bo"),
        '内' | '內' => Some("nei"),
        '普' | '谱' | '譜' => Some("pu"),
        '罗' | '羅' | '洛' | '逻' | '邏' => Some("luo"),
        '米' | '密' | '秘' => Some("mi"),
        '修' | '休' => Some("xiu"),
        '苏' | '蘇' => Some("su"),
        '帕' | '怕' => Some("pa"),
        '克' | '科' | '可' | '客' | '课' | '課' => Some("ke"),
        '兰' | '蘭' | '蓝' | '藍' => Some("lan"),
        '德' | '得' => Some("de"),
        '特' => Some("te"),
        '尔' | '爾' | '耳' | '二' => Some("er"),
        '亚' | '亞' | '雅' => Some("ya"),
        '阿' | '啊' => Some("a"),
        '拉' => Some("la"),
        '索' => Some("suo"),
        '菲' | '飞' | '飛' | '非' => Some("fei"),
        '尼' | '你' | '您' => Some("ni"),
        '古' | '谷' | '固' => Some("gu"),
        '托' | '脱' => Some("tuo"),
        '马' | '馬' | '码' | '碼' | '吗' | '嗎' => Some("ma"),
        '加' | '家' | '佳' | '架' => Some("jia"),
        '张' | '張' | '章' => Some("zhang"),
        '三' => Some("san"),
        '山' | '衫' | '珊' => Some("shan"),
        '李' | '理' | '里' | '裡' => Some("li"),
        '王' | '网' | '網' => Some("wang"),
        '陈' | '陳' => Some("chen"),
        '程' | '成' | '城' => Some("cheng"),
        '刘' | '劉' | '流' => Some("liu"),
        '林' | '临' | '臨' => Some("lin"),
        '凌' | '零' | '灵' | '靈' => Some("ling"),
        '黄' | '黃' => Some("huang"),
        '赵' | '趙' => Some("zhao"),
        '周' | '州' => Some("zhou"),
        '吴' | '吳' | '无' | '無' => Some("wu"),
        '微' | '威' | '维' | '維' => Some("wei"),
        '信' | '新' | '心' => Some("xin"),
        '书' | '書' | '输' | '輸' => Some("shu"),
        '钉' | '釘' | '丁' => Some("ding"),
        '沃' | '握' => Some("wo"),
        '弗' | '福' | '服' | '符' => Some("fu"),
        '劳' | '勞' | '老' => Some("lao"),
        '塔' | '他' | '她' | '它' => Some("ta"),
        '吉' | '级' | '級' | '集' => Some("ji"),
        '姆' | '母' | '木' => Some("mu"),
        '杰' | '傑' | '节' | '節' => Some("jie"),
        '瑞' => Some("rui"),
        '麦' | '麥' => Some("mai"),
        '安' | '按' => Some("an"),
        '娜' | '拿' => Some("na"),
        '凯' | '凱' | '开' | '開' => Some("kai"),
        '文' | '闻' | '聞' => Some("wen"),
        _ => None,
    }
}

/// Normalizes a Mandarin phrase into a fuzzy Pinyin syllable skeleton (`zh/z`, `ch/c`,
/// `sh/s`, `in/ing`, `en/eng`, `an/ang` merged) for homophone recovery.
pub fn pinyin_skeleton(text: &str) -> Option<String> {
    let mut parts = Vec::new();
    let mut saw_han = false;
    for ch in text.chars() {
        if !is_cjk_han(ch) {
            continue;
        }
        saw_han = true;
        let py = char_to_pinyin(ch)?;
        parts.push(normalize_fuzzy_syllable(py));
    }
    if saw_han && !parts.is_empty() {
        Some(parts.join("-"))
    } else {
        None
    }
}

fn normalize_fuzzy_syllable(py: &str) -> String {
    let mut s = if let Some(rest) = py.strip_prefix("zh") {
        format!("z{rest}")
    } else if let Some(rest) = py.strip_prefix("ch") {
        format!("c{rest}")
    } else if let Some(rest) = py.strip_prefix("sh") {
        format!("s{rest}")
    } else if let Some(rest) = py.strip_prefix('l') {
        format!("n{rest}")
    } else {
        py.to_owned()
    };

    if s.ends_with("ing") {
        s.pop();
    } else if s.ends_with("eng") || s.ends_with("ang") {
        s.pop();
    }
    s
}

/// Returns `true` if `c` is a common native Mandarin grammatical function character that
/// should not start or end an automatic foreign-name transliteration span.
pub fn is_mandarin_grammar_boundary(c: char) -> bool {
    matches!(
        c,
        '的' | '了'
            | '是'
            | '在'
            | '我'
            | '你'
            | '您'
            | '他'
            | '她'
            | '它'
            | '们'
            | '們'
            | '这'
            | '這'
            | '那'
            | '个'
            | '個'
            | '把'
            | '被'
            | '给'
            | '給'
            | '到'
            | '进'
            | '進'
            | '里'
            | '裡'
            | '面'
            | '上'
            | '下'
            | '中'
            | '然'
            | '后'
            | '後'
            | '先'
            | '再'
            | '会'
            | '會'
            | '要'
            | '真'
            | '快'
            | '很'
            | '多'
            | '少'
            | '好'
            | '吧'
            | '呢'
            | '吗'
            | '嗎'
            | '啊'
            | '哦'
            | '和'
            | '与'
            | '與'
            | '或'
            | '搭'
            | '配'
            | '整'
            | '丢'
            | '丟'
    )
}

/// Converts a slice of CJK characters into a cross-lingual loanword consonant skeleton
/// compatible with [`crate::phonetic::english_loanword_skeletons`].
pub fn cjk_loanword_skeleton(chars: &[char]) -> Option<String> {
    if chars.len() < 3 {
        return None;
    }
    if is_mandarin_grammar_boundary(chars[0])
        || is_mandarin_grammar_boundary(chars[chars.len() - 1])
    {
        return None;
    }

    let mut out = String::with_capacity(chars.len());
    for (idx, &ch) in chars.iter().enumerate() {
        let py = char_to_pinyin(ch)?;
        let code = pinyin_to_loanword_code(py, idx == 0)?;
        if out.chars().last() != Some(code) {
            out.push(code);
        }
    }
    if out.len() >= 3 {
        Some(out)
    } else {
        None
    }
}

fn pinyin_to_loanword_code(py: &str, is_first: bool) -> Option<char> {
    if py == "en" || py == "an" {
        return Some('N');
    }
    if py == "er" {
        return Some('R');
    }
    if py.starts_with("ou") || py.starts_with('a') || py.starts_with('o') {
        return if is_first { Some('O') } else { None };
    }
    if py.starts_with('e') {
        return if is_first { Some('E') } else { None };
    }
    if py.starts_with("zh") || py.starts_with("ch") || py.starts_with('j') || py.starts_with('q') {
        return Some('J');
    }
    if py.starts_with("sh") || py.starts_with('s') || py.starts_with('x') || py.starts_with('z') || py.starts_with('c') {
        return Some('S');
    }
    let first = py.chars().next()?;
    match first {
        'b' | 'p' => Some('P'),
        'd' | 't' => Some('T'),
        'g' | 'k' => Some('K'),
        'f' | 'w' => Some('F'),
        'h' => Some('H'),
        'l' | 'r' => Some('R'),
        'm' => Some('M'),
        'n' => Some('N'),
        'y' => if is_first { Some('E') } else { None },
        _ => None,
    }
}
