#[path = "chinese_script_tables.rs"]
mod chinese_script_tables;

use voxflow_ctx::ChineseScriptVariant;
use voxflow_dict::is_cjk_han;

use chinese_script_tables::{SIMP_TO_TRAD_SORTED, TRAD_TO_SIMP_SORTED};

const PHRASE_SIMP_TO_TW: &[(&str, &str)] = &[
    ("专案", "專案"),
    ("记忆体", "記憶體"),
    ("测试报告", "測試報告"),
    ("客户", "客戶"),
    ("软体", "軟體"),
    ("硬体", "硬體"),
    ("网路", "網路"),
    ("语音笔记", "語音筆記"),
    ("精华卡片", "精華卡片"),
    ("丢进", "丟進"),
    ("里面", "裡面"),
    ("家里", "家裡"),
    ("这里", "這裡"),
    ("那里", "那裡"),
    ("哪里", "哪裡"),
    ("心里", "心裡"),
    ("手里", "手裡"),
    ("然后", "然後"),
    ("觉得", "覺得"),
    ("这个", "這個"),
    ("那个", "那個"),
    ("不过", "不過"),
    ("蛮好", "蠻好"),
    ("头发", "頭髮"),
    ("理发", "理髮"),
    ("台风", "颱風"),
    ("皇后", "皇后"),
    ("太后", "太后"),
    ("干部", "幹部"),
    ("骨干", "骨幹"),
    ("干活", "幹活"),
    ("干脆", "乾脆"),
    ("干净", "乾淨"),
    ("干燥", "乾燥"),
    ("复杂", "複雜"),
    ("复制", "複製"),
    ("重复", "重複"),
    ("恢复", "恢復"),
    ("制造", "製造"),
    ("制作", "製作"),
    ("制度", "制度"),
    ("限制", "限制"),
    ("控制", "控制"),
    ("发布", "發布"),
    ("公布", "公布"),
    ("分布", "分布"),
    ("手表", "手錶"),
    ("日历", "日曆"),
    ("公历", "公曆"),
    ("农历", "農曆"),
    ("面条", "麵條"),
    ("方便面", "方便麵"),
    ("面包", "麵包"),
];

fn lookup_char(table: &[(char, char)], key: char) -> char {
    match table.binary_search_by_key(&key, |&(k, _)| k) {
        Ok(idx) => table[idx].1,
        Err(_) => key,
    }
}

fn contains_japanese_kana(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(
            c,
            '\u{3040}'..='\u{309F}'
                | '\u{30A0}'..='\u{30FF}'
                | '\u{31F0}'..='\u{31FF}'
                | '\u{FF66}'..='\u{FF9F}'
        )
    })
}

/// Enforces locale-locked Chinese script variant (`Simplified`, `TraditionalTw`, `TraditionalHk`)
/// across Han spans without mutating Latin words, Japanese Kanji, or translating across languages.
pub fn enforce_chinese_script(text: &str, variant: ChineseScriptVariant) -> String {
    if !text.chars().any(is_cjk_han) || contains_japanese_kana(text) {
        return text.to_owned();
    }

    match variant {
        ChineseScriptVariant::TraditionalTw | ChineseScriptVariant::TraditionalHk => {
            let mut out = String::with_capacity(text.len());
            let mut rest = text;
            while !rest.is_empty() {
                let mut matched_phrase = None;
                for &(simp, tw) in PHRASE_SIMP_TO_TW {
                    if rest.starts_with(simp) {
                        matched_phrase = Some((simp.len(), tw));
                        break;
                    }
                }
                if let Some((advance, tw)) = matched_phrase {
                    out.push_str(tw);
                    rest = &rest[advance..];
                } else {
                    let ch = rest.chars().next().unwrap();
                    if is_cjk_han(ch) {
                        out.push(lookup_char(SIMP_TO_TRAD_SORTED, ch));
                    } else {
                        out.push(ch);
                    }
                    rest = &rest[ch.len_utf8()..];
                }
            }
            if variant == ChineseScriptVariant::TraditionalHk {
                out = out.replace('裡', "裏");
            }
            out
        }
        ChineseScriptVariant::Simplified => {
            let mut out = String::with_capacity(text.len());
            for ch in text.chars() {
                if is_cjk_han(ch) {
                    out.push(lookup_char(TRAD_TO_SIMP_SORTED, ch));
                } else {
                    out.push(ch);
                }
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_qwen3_asr_traditional_transcripts_to_simplified() {
        let raw = "開放時間：早上九點至下午五點。離線語音輸入法與神經網路推理引擎、伺服器、資料庫、執行緒、螢幕與滑鼠。";
        let simp = enforce_chinese_script(raw, ChineseScriptVariant::Simplified);
        assert_eq!(
            simp,
            "开放时间：早上九点至下午五点。离线语音输入法与神经网路推理引擎、伺服器、资料库、执行绪、萤幕与滑鼠。"
        );
    }

    #[test]
    fn preserves_polysemous_traditional_phrases_and_hk_variants() {
        let raw = "皇后在公里外的平台看头发和台风报告，顺便复制复杂资料放进家里里面。";
        let tw = enforce_chinese_script(raw, ChineseScriptVariant::TraditionalTw);
        assert!(tw.contains("皇后"));
        assert!(tw.contains("公里"));
        assert!(tw.contains("平台"));
        assert!(tw.contains("頭髮"));
        assert!(tw.contains("颱風"));
        assert!(tw.contains("複製複雜資料"));
        assert!(tw.contains("家裡裡面"));

        let hk = enforce_chinese_script(raw, ChineseScriptVariant::TraditionalHk);
        assert!(hk.contains("家裏裏面"));

        let back = enforce_chinese_script(&tw, ChineseScriptVariant::Simplified);
        assert_eq!(back, raw);
    }

    #[test]
    fn preserves_japanese_shinjitai_kanji_when_kana_is_present() {
        let ja = "うちの中学は便当性で持って気ない場合は五十円の額校半売のパンを買う。";
        assert_eq!(
            enforce_chinese_script(ja, ChineseScriptVariant::Simplified),
            ja
        );
        assert_eq!(
            enforce_chinese_script(ja, ChineseScriptVariant::TraditionalTw),
            ja
        );
    }
}
