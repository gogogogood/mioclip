//! Shared Chinese Pinyin search (Simplified + Traditional + heteronyms/多音字)
//! powered by `ib-matcher` with lazy initialization so idle startup memory is 0 bytes.

use std::sync::OnceLock;

use ib_matcher::matcher::{IbMatcher, PinyinMatchConfig};
use ib_matcher::pinyin::{PinyinData, PinyinNotation};

/// Maximum query length accepted from JS callers (bytes).
pub const MAX_QUERY_BYTES: usize = 1024;
/// Maximum single haystack length scanned from JS callers (bytes).
pub const MAX_TEXT_BYTES: usize = 200_000;
/// Maximum number of items accepted by `pinyinFilter` from JS callers.
pub const MAX_FILTER_ITEMS: usize = 10_000;

const NOTATIONS: PinyinNotation = PinyinNotation::Ascii.union(PinyinNotation::AsciiFirstLetter);

static PINYIN_DATA: OnceLock<PinyinData> = OnceLock::new();

fn pinyin_data() -> &'static PinyinData {
    PINYIN_DATA.get_or_init(|| PinyinData::new(NOTATIONS))
}

#[cfg(test)]
pub fn is_data_initialized() -> bool {
    PINYIN_DATA.get().is_some()
}

/// Fast ASCII case-insensitive substring check without allocating.
fn contains_ascii_case_insensitive(haystack: &str, needle_lower: &str) -> bool {
    let n = needle_lower.as_bytes();
    if n.is_empty() {
        return true;
    }
    let h = haystack.as_bytes();
    if n.len() > h.len() {
        return false;
    }
    h.windows(n.len()).any(|w| {
        w.iter()
            .zip(n.iter())
            .all(|(&hb, &nb)| hb.to_ascii_lowercase() == nb)
    })
}

fn contains_case_insensitive(haystack: &str, needle_lower: &str, needle_is_ascii: bool) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if needle_is_ascii {
        contains_ascii_case_insensitive(haystack, needle_lower)
    } else {
        haystack.to_lowercase().contains(needle_lower)
    }
}

/// Reusable compiled query for case-insensitive literal + Pinyin matching.
///
/// Initialization of the global [`PinyinData`] table is strictly lazy:
/// pure-ASCII haystacks and queries without ASCII letters never touch it.
pub struct PinyinQuery {
    query_lower: String,
    query_is_ascii: bool,
    has_ascii_alpha: bool,
    matcher: OnceLock<IbMatcher<'static>>,
}

impl PinyinQuery {
    /// Creates a new reusable query from raw user input.
    pub fn new(query: &str) -> Self {
        let trimmed = query.trim();
        let query_is_ascii = trimmed.is_ascii();
        let query_lower = if query_is_ascii {
            trimmed.to_ascii_lowercase()
        } else {
            trimmed.to_lowercase()
        };
        let has_ascii_alpha = query_lower.bytes().any(|b| b.is_ascii_alphabetic());
        Self {
            query_lower,
            query_is_ascii,
            has_ascii_alpha,
            matcher: OnceLock::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.query_lower.is_empty()
    }

    fn get_or_build_matcher(&self) -> &IbMatcher<'static> {
        self.matcher.get_or_init(|| {
            let config = PinyinMatchConfig::builder(NOTATIONS)
                .data(pinyin_data())
                .case_insensitive(true)
                .build();
            IbMatcher::builder(self.query_lower.as_str())
                .pinyin(config)
                .is_pattern_partial(true)
                .analyze(true)
                .build()
        })
    }

    /// Returns `true` if `text` matches literally (case-insensitive) or via Pinyin
    /// (Simplified + Traditional + heteronyms + full-pinyin / initials / partial).
    pub fn is_match(&self, text: &str) -> bool {
        if self.query_lower.is_empty() {
            return true;
        }
        if contains_case_insensitive(text, &self.query_lower, self.query_is_ascii) {
            return true;
        }
        if !self.has_ascii_alpha || text.is_ascii() {
            return false;
        }
        self.get_or_build_matcher().is_match(text)
    }

    /// Returns `true` if any item in `texts` matches.
    pub fn matches_any<'a>(&self, texts: impl IntoIterator<Item = &'a str>) -> bool {
        if self.query_lower.is_empty() {
            return true;
        }
        texts.into_iter().any(|t| self.is_match(t))
    }
}

/// One-shot match helper.
pub fn is_match(text: &str, query: &str) -> bool {
    let pq = PinyinQuery::new(query);
    pq.is_match(text)
}

/// Filters `items` against `query` and returns matching 0-based indices in order.
pub fn filter_indices<S: AsRef<str>>(items: &[S], query: &str) -> Vec<usize> {
    let pq = PinyinQuery::new(query);
    if pq.is_empty() {
        return (0..items.len()).collect();
    }
    items
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| pq.is_match(item.as_ref()).then_some(idx))
        .collect()
}

/// Clamps a UTF-8 string slice to at most `max_bytes` on a valid char boundary.
pub(crate) fn clamp_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lazy_init_not_triggered_by_ascii_or_hanzi_only_queries() {
        // NOTE: Run in isolation if testing strict false->true transition.
        let already_inited = is_data_initialized();
        assert!(is_match("hello world", "WORLD"));
        assert!(!is_match("hello world", "xyz"));
        assert!(is_match("剪贴板历史", "剪贴"));
        assert!(!is_match("剪贴板历史", "历史书"));
        assert_eq!(is_data_initialized(), already_inited);

        assert!(is_match("剪贴板历史", "jtb"));
        assert!(is_data_initialized());
    }

    #[test]
    fn simplified_traditional_heteronym_and_mixed_matching() {
        // Simplified initials (note: 剪=j, 贴=t, 板=b -> "jtb")
        assert!(is_match("剪贴板历史", "jtb"));
        assert!(is_match("剪贴板历史", "jtbls"));
        assert!(is_match("翻译", "fy"));

        // Traditional initials
        assert!(is_match("剪貼簿", "jtb"));
        assert!(is_match("翻譯", "fy"));
        assert!(is_match("轉換", "zh"));

        // Full pinyin (Simplified & Traditional) & partial incremental typing
        assert!(is_match("翻译", "fanyi"));
        assert!(is_match("翻譯", "fanyi"));
        assert!(is_match("剪贴板", "jiantieban"));
        assert!(is_match("翻译", "fany"));

        // Mixed pinyin + initials + ASCII
        assert!(is_match("拼音搜索Everything", "pysousuoeve"));
        assert!(is_match("AI改写助手", "aigx"));
        assert!(is_match("AI改写助手", "AIGX"));

        // Heteronyms (多音字)
        assert!(is_match("重庆", "cq"));
        assert!(is_match("重要", "zy"));
        assert!(is_match("银行", "yh"));
        assert!(is_match("行走", "xz"));

        // Case-insensitive ASCII
        assert!(is_match("https://example.com", "HTTP"));
        assert!(is_match("Everything", "eve"));

        // Non-matches
        assert!(!is_match("剪贴板", "xyz"));
        assert!(!is_match("重庆", "ab"));
    }

    #[test]
    fn filter_indices_returns_matching_positions() {
        let items = [
            "剪贴板历史",
            "https://example.com",
            "AI改写助手",
            "翻譯工具",
            "重庆火锅",
        ];
        assert_eq!(filter_indices(&items, ""), vec![0, 1, 2, 3, 4]);
        assert_eq!(filter_indices(&items, "fy"), vec![3]);
        assert_eq!(filter_indices(&items, "jtb"), vec![0]);
        assert_eq!(filter_indices(&items, "cq"), vec![4]);
        assert_eq!(filter_indices(&items, "aigx"), vec![2]);
        assert_eq!(filter_indices(&items, "example"), vec![1]);
    }

    #[cfg(windows)]
    #[test]
    #[ignore]
    fn measure_pinyin_memory_and_latency() {
        #[repr(C)]
        #[derive(Default)]
        struct ProcessMemoryCountersEx {
            cb: u32,
            page_fault_count: u32,
            peak_working_set_size: usize,
            working_set_size: usize,
            quota_peak_paged_pool_usage: usize,
            quota_paged_pool_usage: usize,
            quota_peak_non_paged_pool_usage: usize,
            quota_non_paged_pool_usage: usize,
            pagefile_usage: usize,
            peak_pagefile_usage: usize,
            private_usage: usize,
        }

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcess() -> *mut core::ffi::c_void;
            fn K32GetProcessMemoryInfo(
                process: *mut core::ffi::c_void,
                ppsmem_counters: *mut ProcessMemoryCountersEx,
                cb: u32,
            ) -> i32;
        }

        let read_mem = || -> (usize, usize) {
            let mut c = ProcessMemoryCountersEx {
                cb: core::mem::size_of::<ProcessMemoryCountersEx>() as u32,
                ..Default::default()
            };
            let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
            assert_ne!(ok, 0, "K32GetProcessMemoryInfo failed");
            (c.private_usage, c.working_set_size)
        };

        let (priv_before, ws_before) = read_mem();
        let before_inited = is_data_initialized();
        let _ = pinyin_data();
        let (priv_after, ws_after) = read_mem();
        println!(
            "PINYIN_INIT_BEFORE={before_inited} AFTER={}",
            is_data_initialized()
        );
        println!(
            "PRIVATE_BEFORE_BYTES={priv_before} PRIVATE_AFTER_BYTES={priv_after} DELTA_BYTES={}",
            priv_after.saturating_sub(priv_before)
        );
        println!(
            "WS_BEFORE_BYTES={ws_before} WS_AFTER_BYTES={ws_after} DELTA_BYTES={}",
            ws_after.saturating_sub(ws_before)
        );

        let seed = [
            "剪贴板历史管理器，支持快速粘贴与搜索",
            "翻譯工具：支援簡體與繁體中文互譯",
            "AI改写助手 - OpenAI / DeepSeek / Ollama",
            "重庆火锅与重要通知：银行营业时间调整",
            "https://github.com/mioclip/mioclip/issues/15",
            "D:\\program\\rust\\mioclip\\crates\\mioclip-exec\\src\\lib.rs",
            "螢幕截圖辨識文字 OCR 並自動複製結果",
            "代码片段 Snippet: cargo test --workspace",
            "Everything 快速文件搜索工具拼音匹配",
            "轉換大小寫、去除多餘空格與合併換行",
        ];
        let corpus: Vec<String> = (0..1000)
            .map(|i| format!("{i}: {}", seed[i % seed.len()]))
            .collect();

        for q in ["fy", "jtb", "cq", "aigx", "pysousuo", "zh"] {
            let t0 = std::time::Instant::now();
            let hits = filter_indices(&corpus, q);
            let elapsed = t0.elapsed();
            println!(
                "BENCH query={q:?} items=1000 hits={} elapsed_us={}",
                hits.len(),
                elapsed.as_micros()
            );
        }
    }
}
