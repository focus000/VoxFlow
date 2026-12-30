use voxflow_ctx::ChineseScriptVariant;
use voxflow_dict::is_cjk_han;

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
    ("然后", "然後"),
    ("觉得", "覺得"),
    ("这个", "這個"),
    ("那个", "那個"),
    ("不过", "不過"),
    ("蛮好", "蠻好"),
];

const CHAR_SIMP_TO_TRAD: &[(char, char)] = &[
    ('个', '個'),
    ('过', '過'),
    ('们', '們'),
    ('这', '這'),
    ('会', '會'),
    ('来', '來'),
    ('时', '時'),
    ('间', '間'),
    ('机', '機'),
    ('构', '構'),
    ('图', '圖'),
    ('审', '審'),
    ('盘', '盤'),
    ('点', '點'),
    ('启', '啟'),
    ('动', '動'),
    ('态', '態'),
    ('调', '調'),
    ('联', '聯'),
    ('总', '總'),
    ('预', '預'),
    ('题', '題'),
    ('烦', '煩'),
    ('谢', '謝'),
    ('张', '張'),
    ('伟', '偉'),
    ('线', '線'),
    ('块', '塊'),
    ('帮', '幫'),
    ('监', '監'),
    ('现', '現'),
    ('书', '書'),
    ('馆', '館'),
    ('儿', '兒'),
    ('链', '鏈'),
    ('检', '檢'),
    ('丢', '丟'),
    ('换', '換'),
    ('实', '實'),
    ('进', '進'),
    ('确', '確'),
    ('认', '認'),
    ('专', '專'),
    ('记', '記'),
    ('忆', '憶'),
    ('体', '體'),
    ('测', '測'),
    ('试', '試'),
    ('报', '報'),
    ('户', '戶'),
    ('语', '語'),
    ('笔', '筆'),
    ('华', '華'),
    ('觉', '覺'),
    ('蛮', '蠻'),
    ('给', '給'),
    ('发', '發'),
    ('后', '後'),
    ('里', '裡'),
    ('开', '開'),
    ('关', '關'),
    ('门', '門'),
    ('问', '問'),
    ('电', '電'),
    ('车', '車'),
    ('长', '長'),
    ('东', '東'),
    ('见', '見'),
    ('说', '說'),
    ('话', '話'),
    ('请', '請'),
    ('读', '讀'),
    ('写', '寫'),
    ('听', '聽'),
    ('欢', '歡'),
    ('学', '學'),
    ('习', '習'),
    ('国', '國'),
    ('网', '網'),
    ('络', '絡'),
    ('统', '統'),
    ('设', '設'),
    ('计', '計'),
    ('备', '備'),
    ('码', '碼'),
    ('软', '軟'),
    ('数', '數'),
    ('据', '據'),
    ('处', '處'),
    ('业', '業'),
    ('务', '務'),
    ('产', '產'),
    ('应', '應'),
    ('该', '該'),
    ('让', '讓'),
    ('对', '對'),
    ('错', '錯'),
    ('结', '結'),
    ('达', '達'),
    ('还', '還'),
    ('没', '沒'),
    ('无', '無'),
    ('为', '為'),
    ('与', '與'),
    ('从', '從'),
    ('两', '兩'),
    ('万', '萬'),
    ('亿', '億'),
];

/// Enforces locale-locked Chinese script variant (`Simplified`, `TraditionalTw`, `TraditionalHk`)
/// across Han spans without mutating Latin words or translating across languages.
pub fn enforce_chinese_script(text: &str, variant: ChineseScriptVariant) -> String {
    if !text.chars().any(is_cjk_han) {
        return text.to_owned();
    }

    match variant {
        ChineseScriptVariant::TraditionalTw | ChineseScriptVariant::TraditionalHk => {
            let mut working = text.to_owned();
            for &(simp, tw) in PHRASE_SIMP_TO_TW {
                if working.contains(simp) {
                    working = working.replace(simp, tw);
                }
            }
            let mut out = String::with_capacity(working.len());
            for ch in working.chars() {
                if let Some(&(_, trad)) = CHAR_SIMP_TO_TRAD.iter().find(|&&(s, _)| s == ch) {
                    out.push(trad);
                } else {
                    out.push(ch);
                }
            }
            if variant == ChineseScriptVariant::TraditionalHk {
                out = out.replace('裡', "裏");
            }
            out
        }
        ChineseScriptVariant::Simplified => {
            let mut working = text.to_owned();
            for &(simp, tw) in PHRASE_SIMP_TO_TW {
                if working.contains(tw) {
                    working = working.replace(tw, simp);
                }
            }
            let mut out = String::with_capacity(working.len());
            for ch in working.chars() {
                if ch == '裏' {
                    out.push('里');
                } else if let Some(&(simp, _)) = CHAR_SIMP_TO_TRAD.iter().find(|&&(_, t)| t == ch) {
                    out.push(simp);
                } else {
                    out.push(ch);
                }
            }
            out
        }
    }
}
