use super::parser::{cn_number_to_i64, i64_to_cn_number, is_chinese_char};
use super::patterns::LEADING_ZERO_RE;
use super::regex::Regex;
use fancy_regex::{Captures, Expr};
use once_cell::sync::Lazy;
use std::borrow::Cow;
use std::collections::HashMap;

/// 预检字面量的最短长度，过短的片段几乎总会出现，预检收益不足。
const MIN_PREFILTER_LITERAL_CHARS: usize = 2;

/// 替换类规则命中所必需的字面量集合：标题中一个都不出现时正则必然不命中。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LiteralPrefilter {
    /// 任一出现即可能命中的字面量；忽略大小写时已按预检口径折叠。
    needles: Vec<String>,
    /// 是否需要在折叠后的标题上比较。
    casei: bool,
}

/// 随解析选项保存整份词表的规则与正则，避免逐条 LRU 淘汰导致循环重编译。
#[derive(Default)]
pub(super) struct PreparedWords {
    rules: Vec<(String, String, Vec<String>)>,
    regexes: HashMap<String, Option<Regex>>,
    /// 按替换正则文本缓存的字面量预检；无法安全推导时不存在条目，规则始终执行正则。
    prefilters: HashMap<String, LiteralPrefilter>,
}

impl PreparedWords {
    /// 一次解析并编译词表；无效正则也保留结果，后续标题不再重复编译。
    pub(super) fn new(words: &[String]) -> Self {
        let mut prepared = Self::default();
        for word in words {
            if word.is_empty() || word.starts_with('#') {
                continue;
            }
            let Some((word_type, params)) = parse_custom_word(word) else {
                continue;
            };
            let mut patterns = Vec::new();
            match word_type.as_str() {
                "replace_and_offset" => {
                    patterns.push(params[0].clone());
                    patterns.extend(offset_patterns(&params[2], &params[3]));
                }
                "offset" => patterns.extend(offset_patterns(&params[0], &params[1])),
                _ => patterns.push(params[0].clone()),
            }
            for pattern in patterns {
                prepared
                    .regexes
                    .entry(pattern.clone())
                    .or_insert_with(|| Regex::new(&pattern).ok());
            }
            // 仅替换/屏蔽阶段可预检；集数偏移的定位正则沿用原逻辑。
            if word_type != "offset" && !prepared.prefilters.contains_key(&params[0]) {
                let compiled = matches!(prepared.regexes.get(&params[0]), Some(Some(_)));
                if let Some(filter) = compiled.then(|| literal_prefilter(&params[0])).flatten() {
                    prepared.prefilters.insert(params[0].clone(), filter);
                }
            }
            prepared.rules.push((word.clone(), word_type, params));
        }
        prepared
    }

    /// 借用词表持有的编译结果，解析期间无需全局锁或 LRU 顺序更新。
    fn regex(&self, pattern: &str) -> Option<&Regex> {
        self.regexes.get(pattern)?.as_ref()
    }

    /// 判断替换正则是否可能命中当前标题；必需字面量全部缺失时返回 false。
    fn may_match(&self, pattern: &str, title: &str, folded: &mut Option<String>) -> bool {
        let Some(filter) = self.prefilters.get(pattern) else {
            return true;
        };
        let haystack = if filter.casei {
            folded
                .get_or_insert_with(|| fold_for_prefilter(title))
                .as_str()
        } else {
            title
        };
        filter
            .needles
            .iter()
            .any(|needle| haystack.contains(needle.as_str()))
    }
}

/// 按预检口径折叠大小写：特殊字符先映射到 ASCII 再转小写，覆盖忽略大小写时能匹配到 ASCII 字母的全部情形。
fn fold_for_prefilter(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\u{017f}' => folded.push('s'),
            '\u{212a}' => folded.push('k'),
            '\u{0131}' | '\u{0130}' => folded.push('i'),
            _ => folded.extend(ch.to_lowercase()),
        }
    }
    folded
}

/// 忽略大小写时只接受 ASCII 或无大小写区分的字符，避免 Unicode 折叠差异导致误跳过。
fn prefilter_char_allowed(ch: char, casei: bool) -> bool {
    !casei || ch.is_ascii() || (!ch.is_lowercase() && !ch.is_uppercase())
}

/// 用执行引擎自身的解析树推导必需字面量，保证预检与实际匹配语义一致。
fn literal_prefilter(pattern: &str) -> Option<LiteralPrefilter> {
    let tree = Expr::parse_tree(pattern).ok()?;
    let mut casei = false;
    let needles = required_literals(&tree.expr, &mut casei)?;
    let needles = if casei {
        let mut folded: Vec<String> = Vec::with_capacity(needles.len());
        for needle in needles {
            let value = fold_for_prefilter(&needle);
            if !folded.contains(&value) {
                folded.push(value);
            }
        }
        folded
    } else {
        needles
    };
    Some(LiteralPrefilter { needles, casei })
}

/// 在一段表达式中选出最有区分度的必需字面量：连续字面量取单值，分支取各分支的并集。
fn required_literals(expr: &Expr, casei: &mut bool) -> Option<Vec<String>> {
    let mut candidates: Vec<(Vec<String>, bool)> = Vec::new();
    let mut run = String::new();
    let mut run_casei = false;
    collect_required(expr, &mut candidates, &mut run, &mut run_casei);
    flush_run(&mut candidates, &mut run, &mut run_casei);
    let (needles, needles_casei) = candidates
        .into_iter()
        .filter(|(items, _)| {
            items
                .iter()
                .all(|item| item.chars().count() >= MIN_PREFILTER_LITERAL_CHARS)
        })
        .max_by_key(|(items, _)| {
            let shortest = items.iter().map(|item| item.chars().count()).min();
            (shortest.unwrap_or(0), std::cmp::Reverse(items.len()))
        })?;
    *casei |= needles_casei;
    Some(needles)
}

/// 结束当前连续字面量片段并记为候选。
fn flush_run(candidates: &mut Vec<(Vec<String>, bool)>, run: &mut String, run_casei: &mut bool) {
    if !run.is_empty() {
        candidates.push((vec![std::mem::take(run)], *run_casei));
    }
    *run_casei = false;
}

/// 深度优先收集必需字面量候选；不认识或可为空的节点只切断连续片段，从不产生误判。
fn collect_required(
    expr: &Expr,
    candidates: &mut Vec<(Vec<String>, bool)>,
    run: &mut String,
    run_casei: &mut bool,
) {
    match expr {
        Expr::Literal { val, casei } => {
            for ch in val.chars() {
                if prefilter_char_allowed(ch, *casei) {
                    run.push(ch);
                    *run_casei |= *casei;
                } else {
                    flush_run(candidates, run, run_casei);
                }
            }
        }
        // 零宽断言不消耗字符，两侧字面量在文本中仍然相邻。
        Expr::Assertion(_) => {}
        Expr::Concat(items) => {
            for item in items {
                collect_required(item, candidates, run, run_casei);
            }
        }
        Expr::Group(inner) => collect_required(inner, candidates, run, run_casei),
        Expr::Alt(alternatives) => {
            flush_run(candidates, run, run_casei);
            let mut merged: Vec<String> = Vec::new();
            let mut merged_casei = false;
            for alternative in alternatives {
                let mut alt_casei = false;
                let Some(items) = required_literals(alternative, &mut alt_casei) else {
                    return;
                };
                merged_casei |= alt_casei;
                for item in items {
                    if !merged.contains(&item) {
                        merged.push(item);
                    }
                }
            }
            if !merged.is_empty() {
                candidates.push((merged, merged_casei));
            }
        }
        Expr::Repeat { child, lo, .. } if *lo >= 1 => {
            flush_run(candidates, run, run_casei);
            let mut child_casei = false;
            if let Some(items) = required_literals(child, &mut child_casei) {
                candidates.push((items, child_casei));
            }
        }
        _ => flush_run(candidates, run, run_casei),
    }
}

/// 收集集数偏移使用的定位正则与完整匹配正则。
fn offset_patterns(front: &str, back: &str) -> Vec<String> {
    vec![
        front.to_string(),
        back.to_string(),
        offset_pattern(front, back),
    ]
}

/// 统一编译与执行阶段的集数偏移匹配表达式。
fn offset_pattern(front: &str, back: &str) -> String {
    format!(
        r"(?<={}.*?)[0-9一二三四五六七八九十]+(?=.*?{})",
        front, back
    )
}
static SUBTITLE_EPISODE_RANGE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?<!\d)\[?\s*(\d{1,4})\s*-\s*(\d{1,4})\s*(?:(?:Fin|End)(?![a-z0-9])|完结(?![\u4e00-\u9fff]))(?:\s*\](?!\d)|(?!\s*(?:\]\d|\d))\s*)",
    )
    .unwrap()
});
static SUBTITLE_EPISODE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?<![全共])([0-9一二三四五六七八九十百零]+)\s*[集话話期幕](?!\s*[全共])").unwrap()
});
static SUBTITLE_EPISODE_TITLE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?<![A-Za-z0-9_])Episode\s+(\d{1,4})(?![A-Za-z0-9_])").unwrap());
static SUBTITLE_EPISODE_TOKEN_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?<![A-Za-z0-9_])(?:EP|E)(\d{1,4})(?![A-Za-z0-9_])").unwrap());

/// 应用自定义识别词，覆盖替换、屏蔽和集数偏移三类规则。
pub(super) fn prepare_words(
    title: &str,
    subtitle: Option<&str>,
    words: &PreparedWords,
) -> (String, Option<String>, Vec<String>) {
    let mut title = title.to_string();
    let mut subtitle = subtitle.map(str::to_string);
    let mut applied = Vec::new();
    let mut folded: Option<String> = None;
    for (word, word_type, params) in &words.rules {
        // 替换类规则的必需字面量都不在标题中时正则必然不命中，标题与命中状态均不变。
        if word_type != "offset" && !words.may_match(&params[0], &title, &mut folded) {
            continue;
        }
        // 实际执行过的规则都可能改写标题，折叠缓存随之失效。
        folded = None;
        let mut state = false;
        match word_type.as_str() {
            "replace_and_offset" => {
                let (new_title, replace_state) =
                    replace_regex(&title, &params[0], &params[1], words);
                title = new_title;
                if replace_state {
                    let (new_title, new_subtitle, offset_state) = episode_offset_with_subtitle(
                        &title,
                        subtitle.as_deref(),
                        &params[2],
                        &params[3],
                        &params[4],
                        words,
                    );
                    title = new_title;
                    subtitle = new_subtitle;
                    state = offset_state;
                }
            }
            "replace" => {
                let (new_title, replace_state) =
                    replace_regex(&title, &params[0], &params[1], words);
                title = new_title;
                state = replace_state;
            }
            "offset" => {
                let (new_title, new_subtitle, offset_state) = episode_offset_with_subtitle(
                    &title,
                    subtitle.as_deref(),
                    &params[0],
                    &params[1],
                    &params[2],
                    words,
                );
                title = new_title;
                subtitle = new_subtitle;
                state = offset_state;
            }
            _ => {
                let (new_title, replace_state) = replace_regex(&title, &params[0], "", words);
                title = new_title;
                state = replace_state;
            }
        }
        if state {
            applied.push(word.clone());
        }
    }
    (title, subtitle, applied)
}

/// 解析自定义识别词格式。
fn parse_custom_word(word: &str) -> Option<(String, Vec<String>)> {
    if word.contains(" => ")
        && word.contains(" && ")
        && word.contains(" >> ")
        && word.contains(" <> ")
    {
        static COMBINED_WORD_RE: Lazy<Regex> = Lazy::new(|| {
            Regex::new(r"^\s*(.*?)\s*=>\s*(.*?)\s*&&\s*(.*?)\s*<>\s*(.*?)\s*>>\s*(.*?)\s*$")
                .unwrap()
        });
        return COMBINED_WORD_RE.captures(word).map(|cap| {
            (
                "replace_and_offset".to_string(),
                (1..=5)
                    .map(|index| cap.get(index).unwrap().as_str().trim().to_string())
                    .collect(),
            )
        });
    }
    if word.contains(" => ") {
        let parts = word.split(" => ").map(str::to_string).collect::<Vec<_>>();
        return Some(("replace".to_string(), parts));
    }
    if word.contains(" >> ") && word.contains(" <> ") {
        let mut parts = word.split(" <> ").map(str::to_string).collect::<Vec<_>>();
        if parts.len() < 2 {
            return None;
        }
        let offsets = parts[1]
            .split(" >> ")
            .map(str::to_string)
            .collect::<Vec<_>>();
        if offsets.len() < 2 {
            return None;
        }
        parts[1] = offsets[0].clone();
        parts.push(offsets[1].clone());
        return Some(("offset".to_string(), parts));
    }
    (!word.trim().is_empty()).then(|| ("block".to_string(), vec![word.to_string()]))
}

/// 执行自定义识别词正则替换。
fn replace_regex(
    title: &str,
    replaced: &str,
    replacement: &str,
    words: &PreparedWords,
) -> (String, bool) {
    let Some(regex) = words.regex(replaced) else {
        return (title.to_string(), false);
    };
    let Ok(result) = regex.inner.try_replacen(title, 0, |cap: &Captures<'_>| {
        expand_python_replacement(cap, replacement)
    }) else {
        return (title.to_string(), false);
    };
    let state = matches!(result, Cow::Owned(_));
    (result.into_owned(), state)
}

/// 执行自定义识别词集数偏移。
fn episode_offset(
    title: &str,
    front: &str,
    back: &str,
    offset: &str,
    words: &PreparedWords,
) -> (String, bool) {
    if !back.is_empty()
        && words
            .regex(back)
            .map(|regex| regex.is_match(title))
            .map(|matched| !matched)
            .unwrap_or(true)
    {
        return (title.to_string(), false);
    }
    if !front.is_empty()
        && words
            .regex(front)
            .map(|regex| regex.is_match(title))
            .map(|matched| !matched)
            .unwrap_or(true)
    {
        return (title.to_string(), false);
    }
    let pattern = offset_pattern(front, back);
    let Some(regex) = words.regex(&pattern) else {
        return (title.to_string(), false);
    };
    let mut replaced = false;
    let Ok(result) = regex.inner.try_replacen(title, 0, |cap: &Captures<'_>| {
        let Some(value) = cap.get(0).map(|item| item.as_str()) else {
            return String::new();
        };
        let Some(number) = cn_number_to_i64(value) else {
            return value.to_string();
        };
        let Some(offset_value) = eval_episode_offset(offset, number) else {
            return value.to_string();
        };
        replaced = true;
        format_episode_offset(value, offset_value)
    }) else {
        return (title.to_string(), false);
    };
    if replaced {
        (result.into_owned(), true)
    } else {
        (title.to_string(), false)
    }
}

/// 在标题和副标题中按现有规则尝试集数偏移，并保留两个字段的边界。
fn episode_offset_with_subtitle(
    title: &str,
    subtitle: Option<&str>,
    front: &str,
    back: &str,
    offset: &str,
    words: &PreparedWords,
) -> (String, Option<String>, bool) {
    let (new_title, title_state) = episode_offset(title, front, back, offset, words);
    if title_state {
        return (new_title, subtitle.map(str::to_string), true);
    }
    let Some(subtitle) = subtitle else {
        return (title.to_string(), None, false);
    };
    let (new_subtitle, subtitle_state) = episode_offset(subtitle, front, back, offset, words);
    if subtitle_state {
        return (title.to_string(), Some(new_subtitle), true);
    }
    let context = format!("{title} {subtitle}");
    if !locators_match(&context, front, back, words) {
        return (title.to_string(), Some(subtitle.to_string()), false);
    }
    let (new_subtitle, subtitle_state) = episode_offset_subtitle(subtitle, offset);
    if subtitle_state {
        return (title.to_string(), Some(new_subtitle), true);
    }
    (title.to_string(), Some(subtitle.to_string()), false)
}

/// 判断定位词是否在标题和副标题组成的上下文中同时出现。
fn locators_match(text: &str, front: &str, back: &str, words: &PreparedWords) -> bool {
    for locator in [front, back] {
        if !locator.is_empty()
            && !words
                .regex(locator)
                .map(|regex| regex.is_match(text))
                .unwrap_or(false)
        {
            return false;
        }
    }
    true
}

/// 收集副标题中会被 MetaInfo 识别为集数的数字范围。
fn subtitle_episode_spans(subtitle: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    for captures in SUBTITLE_EPISODE_RANGE_RE.captures_iter(subtitle) {
        push_capture_span(&mut spans, &captures, 1);
        push_capture_span(&mut spans, &captures, 2);
    }
    for captures in SUBTITLE_EPISODE_RE.captures_iter(subtitle) {
        push_capture_span(&mut spans, &captures, 1);
    }
    for captures in SUBTITLE_EPISODE_TITLE_RE.captures_iter(subtitle) {
        push_capture_span(&mut spans, &captures, 1);
    }
    for captures in SUBTITLE_EPISODE_TOKEN_RE.captures_iter(subtitle) {
        push_capture_span(&mut spans, &captures, 1);
    }
    spans.sort_unstable_by_key(|(start, _)| *start);
    spans
}

/// 添加不与已有范围重叠的正则捕获范围。
fn push_capture_span(spans: &mut Vec<(usize, usize)>, captures: &Captures<'_>, index: usize) {
    let Some(value) = captures.get(index) else {
        return;
    };
    let span = (value.start(), value.end());
    if !spans
        .iter()
        .any(|(start, end)| span.0 < *end && span.1 > *start)
    {
        spans.push(span);
    }
}

/// 只偏移副标题中的集数表达式，避免修改副标题里的季数或年份。
fn episode_offset_subtitle(subtitle: &str, offset: &str) -> (String, bool) {
    let spans = subtitle_episode_spans(subtitle);
    if spans.is_empty() {
        return (subtitle.to_string(), false);
    }
    let mut replacements = Vec::with_capacity(spans.len());
    for (start, end) in &spans {
        let value = &subtitle[*start..*end];
        let Some(number) = cn_number_to_i64(value) else {
            return (subtitle.to_string(), false);
        };
        let Some(offset_value) = eval_episode_offset(offset, number) else {
            return (subtitle.to_string(), false);
        };
        replacements.push((*start, *end, format_episode_offset(value, offset_value)));
    }
    let mut result = subtitle.to_string();
    for (start, end, replacement) in replacements.into_iter().rev() {
        result.replace_range(start..end, &replacement);
    }
    (result, true)
}

/// 按 Python regex.sub 的反斜杠分组语义展开替换词。
fn expand_python_replacement(cap: &Captures<'_>, replacement: &str) -> String {
    let mut result = String::new();
    let mut chars = replacement.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            result.push(ch);
            continue;
        }
        let Some(next) = chars.next() else {
            result.push('\\');
            break;
        };
        if next.is_ascii_digit() {
            let mut index = next.to_digit(10).unwrap_or(0) as usize;
            while let Some(peek) = chars.peek().copied().filter(char::is_ascii_digit) {
                chars.next();
                index = index * 10 + peek.to_digit(10).unwrap_or(0) as usize;
            }
            if let Some(group) = cap.get(index) {
                result.push_str(group.as_str());
            }
        } else {
            result.push(next);
        }
    }
    result
}

/// 按原集数字符串格式返回偏移后的集数字符串。
fn format_episode_offset(value: &str, offset_value: i64) -> String {
    if value.chars().any(is_chinese_char) {
        return i64_to_cn_number(offset_value);
    }
    if LEADING_ZERO_RE.find(value).is_none() {
        return offset_value.to_string();
    }
    let width = value.len();
    if offset_value < 0 {
        return format!("-{:0width$}", offset_value.saturating_abs(), width = width);
    }
    format!("{:0width$}", offset_value, width = width)
}

/// 集数偏移算术表达式的词法单元。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EpisodeOffsetToken {
    Number(i64),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    LeftParen,
    RightParen,
}

/// 计算 EP 偏移表达式，支持数字、EP、括号和基础算术运算符。
fn eval_episode_offset(expr: &str, episode: i64) -> Option<i64> {
    let tokens = tokenize_episode_offset(expr, episode)?;
    let mut parser = EpisodeOffsetParser {
        tokens: &tokens,
        index: 0,
    };
    let value = parser.parse_expression()?;
    (parser.index == tokens.len()).then_some(value)
}

/// 将 EP 偏移表达式拆成可安全计算的 token。
fn tokenize_episode_offset(expr: &str, episode: i64) -> Option<Vec<EpisodeOffsetToken>> {
    let chars = expr.chars().collect::<Vec<_>>();
    let mut tokens = Vec::new();
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if ch.is_whitespace() {
            index += 1;
            continue;
        }
        if ch.is_ascii_digit() {
            let start = index;
            index += 1;
            while index < chars.len() && chars[index].is_ascii_digit() {
                index += 1;
            }
            let value = chars[start..index]
                .iter()
                .collect::<String>()
                .parse()
                .ok()?;
            tokens.push(EpisodeOffsetToken::Number(value));
            continue;
        }
        if ch == 'E' && chars.get(index + 1) == Some(&'P') {
            tokens.push(EpisodeOffsetToken::Number(episode));
            index += 2;
            continue;
        }
        let token = match ch {
            '+' => EpisodeOffsetToken::Plus,
            '-' => EpisodeOffsetToken::Minus,
            '*' => EpisodeOffsetToken::Star,
            '/' => EpisodeOffsetToken::Slash,
            '%' => EpisodeOffsetToken::Percent,
            '(' => EpisodeOffsetToken::LeftParen,
            ')' => EpisodeOffsetToken::RightParen,
            _ => return None,
        };
        tokens.push(token);
        index += 1;
    }
    (!tokens.is_empty()).then_some(tokens)
}

/// 按算术优先级计算集数偏移的解析状态。
struct EpisodeOffsetParser<'a> {
    tokens: &'a [EpisodeOffsetToken],
    index: usize,
}

impl EpisodeOffsetParser<'_> {
    /// 解析加减表达式。
    fn parse_expression(&mut self) -> Option<i64> {
        let mut value = self.parse_term()?;
        loop {
            match self.peek() {
                Some(EpisodeOffsetToken::Plus) => {
                    self.index += 1;
                    value = value.checked_add(self.parse_term()?)?;
                }
                Some(EpisodeOffsetToken::Minus) => {
                    self.index += 1;
                    value = value.checked_sub(self.parse_term()?)?;
                }
                _ => return Some(value),
            }
        }
    }

    /// 解析乘除和取余表达式。
    fn parse_term(&mut self) -> Option<i64> {
        let mut value = self.parse_factor()?;
        loop {
            match self.peek() {
                Some(EpisodeOffsetToken::Star) => {
                    self.index += 1;
                    value = value.checked_mul(self.parse_factor()?)?;
                }
                Some(EpisodeOffsetToken::Slash) => {
                    self.index += 1;
                    let right = self.parse_factor()?;
                    if right == 0 {
                        return None;
                    }
                    value = value.checked_div(right)?;
                }
                Some(EpisodeOffsetToken::Percent) => {
                    self.index += 1;
                    let right = self.parse_factor()?;
                    if right == 0 {
                        return None;
                    }
                    value = value.checked_rem(right)?;
                }
                _ => return Some(value),
            }
        }
    }

    /// 解析一元正负号和括号。
    fn parse_factor(&mut self) -> Option<i64> {
        match self.next()? {
            EpisodeOffsetToken::Number(value) => Some(value),
            EpisodeOffsetToken::Plus => self.parse_factor(),
            EpisodeOffsetToken::Minus => self.parse_factor()?.checked_neg(),
            EpisodeOffsetToken::LeftParen => {
                let value = self.parse_expression()?;
                (self.next() == Some(EpisodeOffsetToken::RightParen)).then_some(value)
            }
            _ => None,
        }
    }

    /// 查看下一个 token。
    fn peek(&self) -> Option<EpisodeOffsetToken> {
        self.tokens.get(self.index).copied()
    }

    /// 消耗下一个 token。
    fn next(&mut self) -> Option<EpisodeOffsetToken> {
        let token = self.peek()?;
        self.index += 1;
        Some(token)
    }
}

#[cfg(test)]
mod tests {
    use super::{literal_prefilter, prepare_words, LiteralPrefilter, PreparedWords};
    use crate::metainfo::options::ParseOptions;
    use std::collections::HashMap;
    use std::sync::Arc;

    /// 超过旧容量乃至 1024 的词表须完整保存正则，并跨标题复用同一编译对象。
    #[test]
    fn retains_large_working_set_in_cached_options() {
        let words = (0..1200)
            .map(|i| format!("Rule{i}x => Value{i}x"))
            .collect::<Vec<_>>();
        let options = ParseOptions::cached(
            words.clone(),
            Vec::new(),
            String::new(),
            Vec::new(),
            HashMap::new(),
        );
        let regex = options.custom_words.regex("Rule0x").unwrap() as *const _;
        for _ in 0..3 {
            let (title, _, applied) =
                prepare_words("Rule0x Rule1199x", None, &options.custom_words);
            assert_eq!(title, "Value0x Value1199x");
            assert_eq!(applied, vec![words[0].clone(), words[1199].clone()]);
            assert_eq!(options.custom_words.regexes.len(), 1200);
            assert_eq!(
                options.custom_words.regex("Rule0x").unwrap() as *const _,
                regex
            );
        }
        let same =
            ParseOptions::cached(words, Vec::new(), String::new(), Vec::new(), HashMap::new());
        assert!(Arc::ptr_eq(&options, &same));
    }

    /// 词表变更和顺序变化必须重建规则，已有解析选项保持可用且互不污染。
    #[test]
    fn isolates_changed_word_lists_and_preserves_order() {
        let first = PreparedWords::new(&["A => B".into(), "B => C".into()]);
        let second = PreparedWords::new(&["B => C".into(), "A => B".into()]);
        assert_eq!(prepare_words("A", None, &first).0, "C");
        assert_eq!(prepare_words("A", None, &second).0, "B");
        assert_eq!(prepare_words("A", None, &first).0, "C");
    }

    fn needles(pattern: &str) -> Option<(Vec<String>, bool)> {
        literal_prefilter(pattern).map(|LiteralPrefilter { needles, casei }| (needles, casei))
    }

    /// 连续字面量取最长必需片段，整体分支取各分支并集，可为空的结构放弃预检。
    #[test]
    fn derives_required_literals_from_engine_parse_tree() {
        assert_eq!(
            needles(r"宇宙世紀余話\s*#?0?(\d{1,2})"),
            Some((vec!["宇宙世紀余話".into()], false))
        );
        assert_eq!(
            needles(r"(?i)(Gundam)[.\s_]+00(?=[.\s_]+S\d{1,2}E\d{1,3})"),
            Some((vec!["gundam".into()], true))
        );
        assert_eq!(
            needles(r"(?i)(?:药屋少女的呢喃|The[ ._-]*Apothecary[ ._-]*Diaries)"),
            Some((vec!["药屋少女的呢喃".into(), "apothecary".into()], true))
        );
        assert_eq!(needles("a(b|)c"), None);
        assert_eq!(needles(r"\d+"), None);
        assert_eq!(needles("(?i)ß"), None);
        assert_eq!(needles("x(?:ab)*yz"), Some((vec!["yz".into()], false)));
    }

    /// 带预检的执行结果与逐条执行完全一致，包括 Unicode 特殊大小写折叠与前序改写。
    #[test]
    fn prefilter_never_changes_results() {
        let words: Vec<String> = vec![
            r"(?i)(Gundam)[.\s_]+00(?=[.\s_]+S\d{1,2}E\d{1,3}) => \1 OO".into(),
            "(?i)kis => KIS".into(),
            "(?i)straight => STRAIGHT".into(),
            "(?i)foo => BarBaz".into(),
            "(?i)barbaz => 命中".into(),
            r"(?i)(CHS|GB|SC)(&|_)(CHT|BIG5|TC) => 简繁".into(),
            "1080p".into(),
            "旧名 => 新名 && 第 <> 集 >> EP+1".into(),
        ];
        let filtered = PreparedWords::new(&words);
        let mut plain = PreparedWords::new(&words);
        plain.prefilters.clear();
        assert!(!filtered.prefilters.is_empty());
        let mut titles = vec![
            "Gundam 00 S01E05 1080p".to_string(),
            "GUNDAM.00.S02E01".into(),
            "ſtraight xfoox CHS&CHT".into(),
            "旧名 第02集".into(),
            "nothing here".into(),
        ];
        for a in ['k', 'K', '\u{212a}'] {
            for b in ['i', 'I', '\u{0131}', '\u{0130}'] {
                for c in ['s', 'S', '\u{017f}'] {
                    titles.push(format!("{a}{b}{c}"));
                }
            }
        }
        for title in &titles {
            assert_eq!(
                prepare_words(title, Some("第02集"), &filtered),
                prepare_words(title, Some("第02集"), &plain),
                "{title}"
            );
        }
        assert_eq!(prepare_words("xfoox", None, &filtered).0, "x命中x");
    }

    /// 无效正则不会中断后续规则，重复正则只编译一次，集数偏移覆盖副标题。
    #[test]
    fn retains_invalid_patterns_and_offset_semantics() {
        let words = vec![
            "# 注释".into(),
            "[ => invalid".into(),
            "旧名 => 新名 && 第 <> 集 >> EP+1".into(),
            "新名 => 新剧".into(),
            "第 <> 集 >> EP+1".into(),
            "屏蔽".into(),
            "屏蔽 => 未应用".into(),
        ];
        let prepared = PreparedWords::new(&words);
        assert!(matches!(prepared.regexes.get("["), Some(None)));
        let (title, subtitle, applied) = prepare_words("旧名 屏蔽", Some("第02集"), &prepared);
        assert_eq!(title, "新剧 ");
        assert_eq!(subtitle.as_deref(), Some("第04集"));
        assert_eq!(
            applied,
            vec![
                words[2].clone(),
                words[3].clone(),
                words[4].clone(),
                words[5].clone()
            ]
        );
    }
}
