use super::custom_words::PreparedWords;
use super::parser::{build_customization_regex, build_release_group_regex};
use super::regex::Regex;
use super::variant::PreparedVariantRules;
use crate::support::cache::BoundedCache;
use once_cell::sync::Lazy;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

static PARSE_OPTIONS_CACHE: Lazy<Mutex<BoundedCache<ParseOptionsKey, Arc<ParseOptions>>>> =
    Lazy::new(|| Mutex::new(BoundedCache::new(64)));
static PARSE_OPTIONS_EXTERNAL_KEY_CACHE: Lazy<Mutex<BoundedCache<String, Arc<ParseOptions>>>> =
    Lazy::new(|| Mutex::new(BoundedCache::new(64)));

/// 构造 MetaInfo 解析选项的输入参数集合，避免多参数签名膨胀。
#[derive(Clone, Default)]
pub(crate) struct ParseOptionsInput {
    pub(crate) custom_words: Vec<String>,
    pub(crate) media_exts: Vec<String>,
    pub(crate) release_groups: String,
    pub(crate) customization_patterns: Vec<String>,
    pub(crate) content_variant_rules: Vec<String>,
    pub(crate) streaming_platforms: HashMap<String, String>,
}

/// 持有完整配置的不可变解析选项及整批编译规则，供各标题入口共享。
#[derive(Clone)]
pub(crate) struct ParseOptions {
    pub(super) custom_words: Arc<PreparedWords>,
    pub(super) media_exts: HashSet<String>,
    pub(super) release_group_regex: Option<Regex>,
    pub(super) customization_regex: Option<Regex>,
    pub(super) content_variant_rules: Arc<PreparedVariantRules>,
    pub(super) streaming_platforms: Arc<HashMap<String, String>>,
}

/// 按配置原值和规则顺序区分缓存条目，避免词表更新后复用旧规则。
#[derive(Clone, Eq, Hash, PartialEq)]
struct ParseOptionsKey {
    custom_words: Vec<String>,
    media_exts: Vec<String>,
    release_groups: String,
    customization_patterns: Vec<String>,
    content_variant_rules: Vec<String>,
    streaming_platforms: Vec<(String, String)>,
}

impl ParseOptions {
    /// 返回不包含任何调用方配置的默认解析选项。
    pub(crate) fn empty() -> Arc<Self> {
        Self::cached_from_input(ParseOptionsInput::default())
    }

    /// 按完整配置值缓存解析选项，避免摘要碰撞和无界缓存增长。
    #[cfg(test)]
    pub(crate) fn cached(
        custom_words: Vec<String>,
        media_exts: Vec<String>,
        release_groups: String,
        customization_patterns: Vec<String>,
        streaming_platforms: HashMap<String, String>,
    ) -> Arc<Self> {
        Self::cached_from_input(ParseOptionsInput {
            custom_words,
            media_exts,
            release_groups,
            customization_patterns,
            content_variant_rules: Vec::new(),
            streaming_platforms,
        })
    }

    /// 按结构化输入缓存解析选项，支持自定义内容变体规则。
    pub(crate) fn cached_from_input(input: ParseOptionsInput) -> Arc<Self> {
        let mut sorted_platforms = input
            .streaming_platforms
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<Vec<_>>();
        sorted_platforms.sort();
        let cache_key = ParseOptionsKey {
            custom_words: input.custom_words.clone(),
            media_exts: input.media_exts.clone(),
            release_groups: input.release_groups.clone(),
            customization_patterns: input.customization_patterns.clone(),
            content_variant_rules: input.content_variant_rules.clone(),
            streaming_platforms: sorted_platforms,
        };
        let mut cache = PARSE_OPTIONS_CACHE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(cached) = cache.get_cloned(&cache_key) {
            return cached;
        }
        let parsed = Self::build(input);
        cache.insert(cache_key, parsed.clone());
        parsed
    }

    /// 按调用方提供的稳定配置键读取已构建的解析选项。
    pub(crate) fn get_cached_by_external_key(cache_key: &str) -> Option<Arc<Self>> {
        if cache_key.is_empty() {
            return None;
        }
        let mut cache = PARSE_OPTIONS_EXTERNAL_KEY_CACHE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache.get_cloned(&cache_key.to_string())
    }

    /// 按调用方提供的稳定配置键缓存解析选项，跳过大配置值构造缓存键的成本。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn cached_by_external_key(
        cache_key: String,
        custom_words: Vec<String>,
        media_exts: Vec<String>,
        release_groups: String,
        customization_patterns: Vec<String>,
        streaming_platforms: HashMap<String, String>,
    ) -> Arc<Self> {
        Self::cached_by_external_key_from_input(
            cache_key,
            ParseOptionsInput {
                custom_words,
                media_exts,
                release_groups,
                customization_patterns,
                content_variant_rules: Vec::new(),
                streaming_platforms,
            },
        )
    }

    /// 按外部缓存键与结构化配置输入构造或复用解析选项。
    pub(crate) fn cached_by_external_key_from_input(
        cache_key: String,
        input: ParseOptionsInput,
    ) -> Arc<Self> {
        if cache_key.is_empty() {
            return Self::cached_from_input(input);
        }
        if let Some(cached) = Self::get_cached_by_external_key(&cache_key) {
            return cached;
        }
        let parsed = Self::build(input);
        let mut cache = PARSE_OPTIONS_EXTERNAL_KEY_CACHE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache.insert(cache_key, parsed.clone());
        parsed
    }

    /// 根据已解析的配置值构造可复用的 MetaInfo 解析选项。
    fn build(input: ParseOptionsInput) -> Arc<Self> {
        Arc::new(Self {
            custom_words: Arc::new(PreparedWords::new(&input.custom_words)),
            media_exts: input
                .media_exts
                .iter()
                .map(|item| item.to_lowercase())
                .collect(),
            release_group_regex: build_release_group_regex(&input.release_groups),
            customization_regex: build_customization_regex(&input.customization_patterns),
            content_variant_rules: Arc::new(PreparedVariantRules::new(
                &input.content_variant_rules,
            )),
            streaming_platforms: Arc::new(input.streaming_platforms),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::ParseOptions;
    use std::collections::HashMap;
    use std::sync::Arc;

    /// 验证外部配置键命中时会复用同一个解析选项实例。
    #[test]
    fn reuses_options_by_external_cache_key() {
        let cache_key = "metainfo-options-test-key".to_string();
        let first = ParseOptions::cached_by_external_key(
            cache_key.clone(),
            vec!["first".to_string()],
            vec!["mkv".to_string()],
            "GROUP".to_string(),
            Vec::new(),
            HashMap::new(),
        );
        let second = ParseOptions::cached_by_external_key(
            cache_key,
            vec!["second".to_string()],
            vec!["mp4".to_string()],
            String::new(),
            Vec::new(),
            HashMap::new(),
        );

        assert!(Arc::ptr_eq(&first, &second));
        assert!(second.media_exts.contains("mkv"));
        assert!(!second.media_exts.contains("mp4"));
    }
}
