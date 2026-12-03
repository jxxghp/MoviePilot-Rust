use super::regex::Regex as FancyRegex;
use once_cell::sync::Lazy;
use regex::{Regex as LinearRegex, RegexBuilder as LinearRegexBuilder};
use std::borrow::Cow;

/// 剥离形如 Pure@HDSWEB、Nest@ADWeb 的子制作组标记，避免将组名前缀误判为内容变体。
static AT_GROUP_RE: Lazy<LinearRegex> = Lazy::new(|| {
    LinearRegex::new(r"[^\s.\-\[\]()【】（）/\\]+@[^\s.\-\[\]()【】（）/\\]+").unwrap()
});

/// 纯 ASCII 大小写不敏感预检（走 Teddy SIMD 多字面量快路径，普通标题约 40ns 直接短路）。
static EN_VARIANT_HINT_RE: Lazy<LinearRegex> = Lazy::new(|| {
    LinearRegexBuilder::new(
        r"plus|preview|pure|extra|immersive|gathering|viewing|warm|vlog|benefit|bonus|uncut",
    )
    .case_insensitive(true)
    .unicode(false)
    .build()
    .unwrap()
});

/// 定位首个季集标记（S01E01 / S10 / EP04 等），英文单词级变体仅在其后匹配以防误伤片名。
static SE_ANCHOR_RE: Lazy<LinearRegex> = Lazy::new(|| {
    LinearRegexBuilder::new(
        r"(?:^|[\s.\-_\[【(（])(S\d{1,3}(?:[\s._\-]?EP?\d{1,4})?|EP?\d{1,4})(?:$|[\s.\-_\]】)）A-Za-z])",
    )
    .case_insensitive(true)
    .build()
    .unwrap()
});

/// 匹配季集之后的英文内容变体词（纯 DFA 线性匹配，兼容 S01E04Preview 无点紧贴写法）。
static POST_SE_EN_VARIANT_RE: Lazy<LinearRegex> = Lazy::new(|| {
    LinearRegexBuilder::new(concat!(
        r"(?:^|[\s.\-_\[【(（])(?P<token>",
        r"Extra[\s._\-]+Version|",
        r"Plus[\s._\-]+Version|",
        r"Pure[\s._\-]+Version|",
        r"Advanced[\s._\-]+Bonus[\s._\-]+Scene|",
        r"Viewing[\s._\-]+Room|",
        r"Warm[\s._\-]?Up|",
        r"Immersive|",
        r"Gathering|",
        r"Preview|",
        r"Benefit|",
        r"Bonus|",
        r"Extra|",
        r"Uncut|",
        r"Plus|",
        r"Pure|",
        r"Vlog",
        r")(?:$|[\s.\-_\]】)）])"
    ))
    .case_insensitive(true)
    .build()
    .unwrap()
});

/// 位于季集之前的明确多词英文衍生短语（如 UBWEB 的 Extra.Version / Advanced.Bonus.Scene）。
static PHRASE_EN_VARIANT_RE: Lazy<LinearRegex> = Lazy::new(|| {
    LinearRegexBuilder::new(concat!(
        r"(?:^|[\s.\-_\[【(（])(?P<token>",
        r"Extra[\s._\-]+Version|",
        r"Plus[\s._\-]+Version|",
        r"Pure[\s._\-]+Version|",
        r"Advanced[\s._\-]+Bonus[\s._\-]+Scene|",
        r"Viewing[\s._\-]+Room",
        r")(?:$|[\s.\-_\]】)）])"
    ))
    .case_insensitive(true)
    .build()
    .unwrap()
});

/// 高确定性中文衍生词，使用无捕获组的线性 `find_iter()` 扫描（纯 ASCII 标题跳过该阶段）。
static ZH_VARIANT_RE: Lazy<LinearRegex> = Lazy::new(|| {
    LinearRegexBuilder::new(concat!(
        r"特别加更|会员\s*Plus\s*版?|加更版?|",
        r"抢[鲜先]版?|超前营业|超前彩蛋|",
        r"舞台纯享版?|纯享版?|",
        r"沉浸版?|",
        r"歌手集结|",
        r"预热直播|",
        r"观演区|陪看|",
        r"福利篇|",
        r"特辑|",
        r"花絮|番外|未播"
    ))
    .case_insensitive(true)
    .build()
    .unwrap()
});

/// 避免将 HDR10 Plus、Dolby Digital Plus、Disney Plus、WOW Presents Plus 等误判为 Plus 变体。
static PLUS_FALSE_PREFIX_RE: Lazy<LinearRegex> = Lazy::new(|| {
    LinearRegexBuilder::new(concat!(
        r"(?:HDR10|Digital|Disney|Apple[\s._\-]?TV|Paramount|Discovery|AMC|MGM|ESPN|MAX|",
        r"Presents|Peacock|Bet|Starz|Canal|Crunchyroll|YouTube|Google|Prime)$"
    ))
    .case_insensitive(true)
    .unicode(false)
    .build()
    .unwrap()
});

/// 避免将剧集压制说明中的「去头尾广告纯享版 / 去广告纯享版」误判为综艺纯享衍生。
static PURE_FALSE_PREFIX_RE: Lazy<LinearRegex> =
    Lazy::new(|| LinearRegex::new(r"(?:广告|头尾|片尾|片头|无广)$").unwrap());

const ZH_CANONICAL_MAP: &[(&str, &str)] = &[
    ("加更", "Plus"),
    ("plus", "Plus"),
    ("抢鲜", "Preview"),
    ("抢先", "Preview"),
    ("超前", "Preview"),
    ("纯享", "Pure"),
    ("沉浸", "Immersive"),
    ("歌手集结", "Gathering"),
    ("预热直播", "WarmUp"),
    ("观演区", "ViewingRoom"),
    ("陪看", "ViewingRoom"),
    ("福利篇", "Benefit"),
    ("特辑", "Special"),
    ("花絮", "Extra"),
    ("番外", "Extra"),
    ("未播", "Extra"),
];

/// 用户自定义内容变体正则引擎：优先线性 DFA，仅在需要环视/回溯时回退 fancy_regex。
enum CustomRuleRegex {
    Linear(LinearRegex),
    Fancy(FancyRegex),
}

struct CompiledCustomVariantRule {
    regex: CustomRuleRegex,
    label: Option<String>,
}

/// 随解析选项缓存的自定义内容变体规则，纯只读且满足自由线程（cp314t）并发共享安全。
#[derive(Default)]
pub(super) struct PreparedVariantRules {
    rules: Vec<CompiledCustomVariantRule>,
}

impl PreparedVariantRules {
    /// 编译用户自定义内容变体规则；空行、注释及畸形正则安全忽略，不触发 panic。
    pub(super) fn new(raw_rules: &[String]) -> Self {
        let mut rules = Vec::new();
        for raw in raw_rules {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let (pattern_text, label) = if let Some((left, right)) = trimmed.split_once(" => ") {
                let mapped = right.trim();
                (
                    left.trim(),
                    if mapped.is_empty() {
                        None
                    } else {
                        Some(mapped.to_string())
                    },
                )
            } else {
                (trimmed, None)
            };
            if pattern_text.is_empty() {
                continue;
            }
            let regex = if let Ok(linear) = LinearRegexBuilder::new(pattern_text)
                .case_insensitive(true)
                .build()
            {
                CustomRuleRegex::Linear(linear)
            } else if let Ok(fancy) = FancyRegex::new(&format!("(?i){pattern_text}")) {
                CustomRuleRegex::Fancy(fancy)
            } else {
                continue;
            };
            rules.push(CompiledCustomVariantRule { regex, label });
        }
        Self { rules }
    }

    /// 按配置顺序执行用户自定义规则，返回首个命中标签。
    fn match_first(&self, text: &str) -> Option<String> {
        for rule in &self.rules {
            match &rule.regex {
                CustomRuleRegex::Linear(re) => {
                    if let Some(cap) = re.captures(text) {
                        if let Some(label) = &rule.label {
                            return Some(label.clone());
                        }
                        let token = cap
                            .get(1)
                            .or_else(|| cap.get(0))
                            .map(|m| m.as_str().trim())
                            .unwrap_or_default();
                        if !token.is_empty() {
                            return Some(token.to_string());
                        }
                    }
                }
                CustomRuleRegex::Fancy(re) => {
                    if let Some(cap) = re.captures(text) {
                        if let Some(label) = &rule.label {
                            return Some(label.clone());
                        }
                        let token = cap
                            .get(1)
                            .or_else(|| cap.get(0))
                            .map(|m| m.as_str().trim())
                            .unwrap_or_default();
                        if !token.is_empty() {
                            return Some(token.to_string());
                        }
                    }
                }
            }
        }
        None
    }
}

/// 将命中的英文衍生词或短语归一化为稳定的规范短标签。
fn canonicalize_en_token(token: &str) -> String {
    let mut compact = String::with_capacity(token.len());
    for ch in token.chars() {
        if !matches!(ch, ' ' | '\t' | '.' | '_' | '-') {
            for lower in ch.to_lowercase() {
                compact.push(lower);
            }
        }
    }
    match compact.as_str() {
        "plus" | "plusversion" | "extraversion" => "Plus".to_string(),
        "preview" | "advancedbonusscene" => "Preview".to_string(),
        "pure" | "pureversion" => "Pure".to_string(),
        "extra" => "Extra".to_string(),
        "immersive" => "Immersive".to_string(),
        "gathering" => "Gathering".to_string(),
        "viewingroom" => "ViewingRoom".to_string(),
        "warmup" => "WarmUp".to_string(),
        "vlog" => "Vlog".to_string(),
        "benefit" => "Benefit".to_string(),
        "bonus" => "Bonus".to_string(),
        "uncut" => "Uncut".to_string(),
        _ => token.trim().to_string(),
    }
}

/// 将命中的中文衍生词映射为与英文变体对齐的规范短标签。
fn canonicalize_zh_token(token: &str) -> String {
    let lowered = token.to_lowercase();
    for (needle, label) in ZH_CANONICAL_MAP {
        if lowered.contains(needle) {
            return (*label).to_string();
        }
    }
    token.trim().to_string()
}

/// 过滤紧跟在流媒体平台名或 HDR10 之后的 Plus 误匹配。
fn is_false_plus_match(text: &str, match_start: usize, canonical: &str) -> bool {
    if canonical != "Plus" {
        return false;
    }
    let prefix = text[..match_start].trim_end_matches([
        ' ', '.', '_', '-', '[', ']', '(', ')', '【', '】', '（', '）',
    ]);
    !prefix.is_empty() && PLUS_FALSE_PREFIX_RE.is_match(prefix)
}

/// 过滤剧集压制说明中的「去头尾广告纯享版 / 去广告纯享版」误匹配。
fn is_false_pure_match(text: &str, match_start: usize, canonical: &str) -> bool {
    if canonical != "Pure" {
        return false;
    }
    let prefix = text[..match_start].trim_end_matches([
        ' ', '.', '_', '-', '[', ']', '(', ')', '【', '】', '（', '）',
    ]);
    !prefix.is_empty() && PURE_FALSE_PREFIX_RE.is_match(prefix)
}

/// 识别标题或文件名中的独立内容变体标识；正片返回 None。
pub(super) fn match_content_variant(
    title: &str,
    custom_rules: &PreparedVariantRules,
) -> Option<String> {
    if title.is_empty() {
        return None;
    }
    let cleaned: Cow<'_, str> = if title.contains('@') {
        AT_GROUP_RE.replace_all(title, "")
    } else {
        Cow::Borrowed(title)
    };
    let text = cleaned.as_ref();

    if !custom_rules.rules.is_empty() {
        if let Some(hit) = custom_rules.match_first(text) {
            return Some(hit);
        }
    }

    // 快速 SIMD 预检：普通影视标题不含任何英文变体关键词时直接跳过全部英文边界扫描。
    if EN_VARIANT_HINT_RE.is_match(text) {
        // 1. 季集之后的英文内容变体词（线性 DFA 扫描，兼容 S01E04Preview 无点写法）。
        if let Some(se_cap) = SE_ANCHOR_RE.captures(text) {
            if let Some(se_token) = se_cap.get(1) {
                let tail_start = se_token.end();
                let tail = &text[tail_start..];
                let mut offset = 0;
                while let Some(cap) = POST_SE_EN_VARIANT_RE.captures_at(tail, offset) {
                    if let Some(tok) = cap.name("token") {
                        let canonical = canonicalize_en_token(tok.as_str());
                        if !is_false_plus_match(text, tail_start + tok.start(), &canonical) {
                            return Some(canonical);
                        }
                        offset = tok.end();
                    } else {
                        break;
                    }
                }
            }
        }

        // 2. 季集之前的明确多词英文短语。
        if let Some(cap) = PHRASE_EN_VARIANT_RE.captures(text) {
            if let Some(tok) = cap.name("token") {
                let canonical = canonicalize_en_token(tok.as_str());
                if !is_false_plus_match(text, tok.start(), &canonical) {
                    return Some(canonical);
                }
            }
        }
    }

    // 3. 纯 ASCII 标题快速短路，跳过中文衍生词扫描；中文使用无捕获组的 `find_iter()`。
    if !text.is_ascii() {
        for hit in ZH_VARIANT_RE.find_iter(text) {
            let canonical = canonicalize_zh_token(hit.as_str());
            if !is_false_pure_match(text, hit.start(), &canonical) {
                return Some(canonical);
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::{match_content_variant, PreparedVariantRules};

    #[test]
    fn matches_variety_variants_and_avoids_false_positives() {
        let empty = PreparedVariantRules::default();
        let positives = [
            (
                "奔跑吧.加更.Keep.Running.S10E01.Plus.2026.2160p.WEB-DL-ADWeb.mkv",
                "Plus",
            ),
            (
                "奔跑吧.纯享.Keep.Running.S10E01.Pure.2026.2160p.WEB-DL-ADWeb.mkv",
                "Pure",
            ),
            (
                "奔跑吧.跑男的料.Keep.Running.S10E01.Extra.2026.2160p.WEB-DL-ADWeb.mkv",
                "Extra",
            ),
            (
                "后会友期抢鲜.I.Miss.You.S01E04Preview.2026.1080p.MGTV.WEB-DL-ADWeb.mkv",
                "Preview",
            ),
            (
                "[20261023][后会友期 加更版 第01期].I.Miss.You.Extra.Version.2026.S01E01.mp4",
                "Plus",
            ),
            (
                "音乐缘计划.歌手集结.Melody.Journey.S03E03.Gathering.2026.2160p-ADWeb.mkv",
                "Gathering",
            ),
            (
                "Call Me By Fire S06E06 Viewing Room 2026 2160p WEB-DL-ADWeb",
                "ViewingRoom",
            ),
            (
                "Call Me By Fire 2026 S06E14 Warm-Up 2160p WEB-DL-ADWeb",
                "WarmUp",
            ),
            (
                "奔跑吧 S14E01 2160p.WEB-DL.x265.DDP 2.0.Plus-ADWeb.mkv",
                "Plus",
            ),
        ];
        for (title, expected) in positives {
            assert_eq!(
                match_content_variant(title, &empty).as_deref(),
                Some(expected),
                "title={title}"
            );
        }

        let negatives = [
            "奔跑吧.Keep.Running.S10E01.2026.2160p.WEB-DL.H265.DDP2.0-ADWeb.mkv",
            "Special.Ops.Lioness.S01E01.2160p.WEB-DL-NTb.mkv",
            "Pure.2019.S01E01.1080p.WEB-DL-GROUP.mkv",
            "River.of.No.Return.S01E01.2026.2160p.IQ.WEB-DL-Pure@UBWEB.mkv",
            "Lanterns.S01E04.2160p.HBOMax.WEB-DL.HDR10Plus.H.265-CHDWEB.mkv",
            "Andor.S02E01.2160p.Disney.Plus.WEB-DL.H.265-FLUX.mkv",
        ];
        for title in negatives {
            assert_eq!(match_content_variant(title, &empty), None, "title={title}");
        }
    }

    #[test]
    fn custom_rules_support_mapping_and_ignore_invalid_regex() {
        let custom = PreparedVariantRules::new(&[
            "[unclosed(".to_string(),
            "万事屋 => House".to_string(),
            r"(?<=\.)SpinOff(?=\.)".to_string(),
        ]);
        assert_eq!(
            match_content_variant("开始推理吧.万事屋.The.Truth.S03E03.mkv", &custom).as_deref(),
            Some("House")
        );
        assert_eq!(
            match_content_variant("Show.S01E01.SpinOff.2026.mkv", &custom).as_deref(),
            Some("SpinOff")
        );
    }
}
