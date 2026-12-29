//! Cross-platform OS-native text segmentation helpers for JS extensions (`mioclip.text.segment`).
//!
//! - Windows: WinRT `Windows.Data.Text.WordsSegmenter` (zero extra crates, ICU-quality CJK/EN/JA/KO).
//! - macOS: CoreFoundation `CFStringTokenizer` (zero extra crates, native word & sentence units).
//! - Other platforms: lightweight pure-Rust fallback.

use serde::Serialize;

const MAX_INPUT_BYTES: usize = 200_000;
const MAX_SEGMENTS: usize = 20_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextSegmentItem {
    pub text: String,
    /// UTF-16 code unit start offset (matches JavaScript string indices).
    pub start: usize,
    /// UTF-16 code unit exclusive end offset.
    pub end: usize,
    /// Matches Web `Intl.Segmenter`'s `isWordLike` (true if the segment contains alphanumeric text).
    pub is_word_like: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SegmentOptions<'a> {
    pub lang: Option<&'a str>,
    pub granularity: Option<&'a str>,
    pub keep_punctuation: bool,
}

fn is_word_like_str(s: &str) -> bool {
    s.chars().any(char::is_alphanumeric)
}

fn resolve_lang(text: &str, lang: Option<&str>) -> String {
    if let Some(raw) = lang.map(str::trim).filter(|s| !s.is_empty()) {
        let normalized = raw.replace('_', "-");
        return match normalized.to_ascii_lowercase().as_str() {
            "zh" | "zh-cn" | "zh-sg" => "zh-Hans".to_string(),
            "zh-tw" | "zh-hk" | "zh-mo" => "zh-Hant".to_string(),
            _ => normalized,
        };
    }
    let mut has_han = false;
    for ch in text.chars() {
        if ('\u{3040}'..='\u{30FF}').contains(&ch) {
            return "ja".to_string();
        }
        if ('\u{AC00}'..='\u{D7AF}').contains(&ch) {
            return "ko".to_string();
        }
        if ('\u{4E00}'..='\u{9FFF}').contains(&ch) || ('\u{3400}'..='\u{4DBF}').contains(&ch) {
            has_han = true;
        }
    }
    if has_han {
        "zh-Hans".to_string()
    } else {
        "en-US".to_string()
    }
}

fn normalize_granularity(granularity: Option<&str>) -> Result<&'static str, String> {
    match granularity.map(str::trim).unwrap_or("") {
        "" | "word" => Ok("word"),
        "sentence" => Ok("sentence"),
        "grapheme" => Ok("grapheme"),
        other => Err(format!(
            "unsupported granularity {other:?}; expected \"word\", \"sentence\", or \"grapheme\""
        )),
    }
}

/// Splits `text` into word, sentence, or grapheme segments using the OS-native NLP tokenizer.
pub fn segment(
    text: &str,
    lang: Option<&str>,
    granularity: Option<&str>,
) -> Result<Vec<TextSegmentItem>, String> {
    segment_with_options(
        text,
        SegmentOptions {
            lang,
            granularity,
            keep_punctuation: false,
        },
    )
}

/// Splits `text` with full segmentation options (`lang`, `granularity`, `keep_punctuation`).
pub fn segment_with_options(
    text: &str,
    opts: SegmentOptions<'_>,
) -> Result<Vec<TextSegmentItem>, String> {
    if text.len() > MAX_INPUT_BYTES {
        return Err(format!(
            "text exceeds max length of {MAX_INPUT_BYTES} bytes"
        ));
    }
    let unit = normalize_granularity(opts.granularity)?;
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    if unit == "grapheme" {
        return Ok(segment_graphemes(text));
    }
    let bcp47 = resolve_lang(text, opts.lang);
    platform_segment(text, &bcp47, unit, opts.keep_punctuation)
}

fn is_regional_indicator(ch: char) -> bool {
    ('\u{1F1E6}'..='\u{1F1FF}').contains(&ch)
}

fn is_grapheme_extend(ch: char) -> bool {
    matches!(ch, '\u{200D}' | '\u{20E3}')
        || ('\u{0300}'..='\u{036F}').contains(&ch)
        || ('\u{1AB0}'..='\u{1AFF}').contains(&ch)
        || ('\u{1DC0}'..='\u{1DFF}').contains(&ch)
        || ('\u{20D0}'..='\u{20FF}').contains(&ch)
        || ('\u{FE00}'..='\u{FE0F}').contains(&ch)
        || ('\u{FE20}'..='\u{FE2F}').contains(&ch)
        || ('\u{1F3FB}'..='\u{1F3FF}').contains(&ch)
        || ('\u{E0020}'..='\u{E007F}').contains(&ch)
        || ('\u{E0100}'..='\u{E01EF}').contains(&ch)
}

fn segment_graphemes(text: &str) -> Vec<TextSegmentItem> {
    let mut out = Vec::new();
    let mut chars = text.char_indices().peekable();
    let mut utf16_pos = 0usize;

    while let Some((start_b, first_ch)) = chars.next() {
        let cluster_start_u16 = utf16_pos;
        let mut end_b = start_b + first_ch.len_utf8();
        utf16_pos += first_ch.len_utf16();

        let mut prev_ch = first_ch;
        let mut ri_count = usize::from(is_regional_indicator(first_ch));

        if first_ch == '\r' && chars.peek().is_some_and(|(_, c)| *c == '\n') {
            if let Some((_, nl)) = chars.next() {
                end_b += nl.len_utf8();
                utf16_pos += nl.len_utf16();
            }
        } else {
            while let Some(&(_, next_ch)) = chars.peek() {
                if next_ch == '\r' || next_ch == '\n' {
                    break;
                }
                let join = if prev_ch == '\u{200D}' || is_grapheme_extend(next_ch) {
                    true
                } else if is_regional_indicator(next_ch) && ri_count % 2 == 1 {
                    ri_count += 1;
                    true
                } else {
                    false
                };
                if !join {
                    break;
                }
                end_b += next_ch.len_utf8();
                utf16_pos += next_ch.len_utf16();
                prev_ch = next_ch;
                chars.next();
            }
        }

        let slice = &text[start_b..end_b];
        if slice.trim().is_empty() {
            continue;
        }
        out.push(TextSegmentItem {
            text: slice.to_string(),
            start: cluster_start_u16,
            end: utf16_pos,
            is_word_like: is_word_like_str(slice),
        });
        if out.len() >= MAX_SEGMENTS {
            break;
        }
    }
    out
}

#[cfg(any(windows, not(target_os = "macos")))]
fn push_trimmed_utf16(out: &mut Vec<TextSegmentItem>, raw: &str, base_utf16: usize) -> bool {
    let lead_ws = raw.len() - raw.trim_start().len();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return true;
    }
    let start = base_utf16 + raw[..lead_ws].encode_utf16().count();
    let end = start + trimmed.encode_utf16().count();
    out.push(TextSegmentItem {
        text: trimmed.to_string(),
        start,
        end,
        is_word_like: is_word_like_str(trimmed),
    });
    out.len() < MAX_SEGMENTS
}

#[cfg(any(windows, not(target_os = "macos")))]
fn segment_sentences(text: &str) -> Vec<TextSegmentItem> {
    let mut out = Vec::new();
    let mut utf16_offset = 0usize;
    let mut line_start = 0usize;

    let bytes = text.as_bytes();
    while line_start < bytes.len() && out.len() < MAX_SEGMENTS {
        let mut line_end = line_start;
        while line_end < bytes.len() && bytes[line_end] != b'\n' && bytes[line_end] != b'\r' {
            line_end += 1;
        }
        let line = &text[line_start..line_end];
        let mut seg_start = 0usize;
        let mut iter = line.char_indices().peekable();
        while let Some((idx, ch)) = iter.next() {
            let is_cjk_end = matches!(ch, '。' | '！' | '？' | '；');
            let is_ascii_end = matches!(ch, '.' | '!' | '?' | ';')
                && iter.peek().is_none_or(|(_, next)| next.is_whitespace());
            if is_cjk_end || is_ascii_end {
                let seg_end = idx + ch.len_utf8();
                let seg_utf16_start = utf16_offset + line[..seg_start].encode_utf16().count();
                if !push_trimmed_utf16(&mut out, &line[seg_start..seg_end], seg_utf16_start) {
                    return out;
                }
                seg_start = seg_end;
            }
        }
        if seg_start < line.len() {
            let seg_utf16_start = utf16_offset + line[..seg_start].encode_utf16().count();
            if !push_trimmed_utf16(&mut out, &line[seg_start..], seg_utf16_start) {
                return out;
            }
        }
        utf16_offset += line.encode_utf16().count();
        if line_end < bytes.len() {
            if bytes[line_end] == b'\r'
                && line_end + 1 < bytes.len()
                && bytes[line_end + 1] == b'\n'
            {
                utf16_offset += 2;
                line_start = line_end + 2;
            } else {
                utf16_offset += 1;
                line_start = line_end + 1;
            }
        } else {
            break;
        }
    }
    out
}

#[cfg(any(windows, target_os = "macos"))]
fn fill_utf16_gaps(text: &str, items: Vec<TextSegmentItem>) -> Vec<TextSegmentItem> {
    let utf16: Vec<u16> = text.encode_utf16().collect();
    let mut out = Vec::with_capacity(items.len());
    let mut cursor = 0usize;

    let push_gap = |out: &mut Vec<TextSegmentItem>, s: usize, e: usize| {
        if s >= e || e > utf16.len() || out.len() >= MAX_SEGMENTS {
            return;
        }
        let raw = String::from_utf16_lossy(&utf16[s..e]);
        let lead_ws = raw.len() - raw.trim_start().len();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        let start = s + raw[..lead_ws].encode_utf16().count();
        let end = start + trimmed.encode_utf16().count();
        out.push(TextSegmentItem {
            text: trimmed.to_string(),
            start,
            end,
            is_word_like: is_word_like_str(trimmed),
        });
    };

    for item in items {
        if item.start > cursor {
            push_gap(&mut out, cursor, item.start);
        }
        cursor = cursor.max(item.end);
        if out.len() < MAX_SEGMENTS {
            out.push(item);
        }
    }
    if cursor < utf16.len() {
        push_gap(&mut out, cursor, utf16.len());
    }
    out
}

#[cfg(windows)]
fn platform_segment(
    text: &str,
    bcp47: &str,
    unit: &str,
    keep_punctuation: bool,
) -> Result<Vec<TextSegmentItem>, String> {
    if unit == "sentence" {
        return Ok(segment_sentences(text));
    }

    use std::collections::HashMap;
    use std::sync::{OnceLock, mpsc};
    use windows::Data::Text::WordsSegmenter;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
    use windows::core::HSTRING;

    struct WinSegmentReq {
        text: String,
        bcp47: String,
        keep_punctuation: bool,
        reply: mpsc::SyncSender<Result<Vec<TextSegmentItem>, String>>,
    }

    fn run_on_segmenter(
        cache: &mut HashMap<String, WordsSegmenter>,
        text: &str,
        bcp47: &str,
        keep_punctuation: bool,
    ) -> Result<Vec<TextSegmentItem>, String> {
        let segmenter = match cache.get(bcp47) {
            Some(s) => s,
            None => {
                let created = WordsSegmenter::CreateWithLanguage(&HSTRING::from(bcp47))
                    .or_else(|_| WordsSegmenter::CreateWithLanguage(&HSTRING::from("und")))
                    .map_err(|e| format!("WordsSegmenter init failed: {e}"))?;
                cache.entry(bcp47.to_string()).or_insert(created)
            }
        };

        let tokens = segmenter
            .GetTokens(&HSTRING::from(text))
            .map_err(|e| format!("WordsSegmenter::GetTokens failed: {e}"))?;

        let mut out = Vec::new();
        for seg in tokens {
            let word = seg
                .Text()
                .map_err(|e| format!("WordSegment::Text failed: {e}"))?
                .to_string_lossy();
            if word.trim().is_empty() {
                continue;
            }
            let is_word_like = is_word_like_str(&word);
            if !keep_punctuation && !is_word_like {
                continue;
            }
            let span = seg
                .SourceTextSegment()
                .map_err(|e| format!("WordSegment::SourceTextSegment failed: {e}"))?;
            let start = span.StartPosition as usize;
            let end = start + span.Length as usize;
            out.push(TextSegmentItem {
                text: word,
                start,
                end,
                is_word_like,
            });
            if out.len() >= MAX_SEGMENTS {
                break;
            }
        }
        if keep_punctuation {
            return Ok(fill_utf16_gaps(text, out));
        }
        Ok(out)
    }

    static WORKER: OnceLock<mpsc::Sender<WinSegmentReq>> = OnceLock::new();
    let tx = WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<WinSegmentReq>();
        let _ = std::thread::Builder::new()
            .name("mioclip-word-seg".into())
            .spawn(move || {
                // Keep a single permanent MTA alive for WinRT WordsSegmenter across ephemeral callers.
                let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                let mut cache: HashMap<String, WordsSegmenter> = HashMap::new();
                while let Ok(req) = rx.recv() {
                    let res =
                        run_on_segmenter(&mut cache, &req.text, &req.bcp47, req.keep_punctuation);
                    let _ = req.reply.send(res);
                }
            });
        tx
    });

    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    tx.send(WinSegmentReq {
        text: text.to_string(),
        bcp47: bcp47.to_string(),
        keep_punctuation,
        reply: reply_tx,
    })
    .map_err(|_| "WordsSegmenter worker stopped".to_string())?;
    reply_rx
        .recv()
        .map_err(|_| "WordsSegmenter worker dropped reply".to_string())?
}

#[cfg(target_os = "macos")]
fn platform_segment(
    text: &str,
    bcp47: &str,
    unit: &str,
    keep_punctuation: bool,
) -> Result<Vec<TextSegmentItem>, String> {
    use std::ffi::c_void;
    use std::ptr;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CFRange {
        location: isize,
        length: isize,
    }

    struct CfRef(*const c_void);
    impl Drop for CfRef {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_CF_STRING_TOKENIZER_UNIT_WORD: usize = 0;
    const K_CF_STRING_TOKENIZER_UNIT_SENTENCE: usize = 1;
    const K_CF_STRING_TOKENIZER_UNIT_WORD_BOUNDARY: usize = 4;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
        fn CFStringCreateWithBytes(
            alloc: *const c_void,
            bytes: *const u8,
            num_bytes: isize,
            encoding: u32,
            is_external_representation: bool,
        ) -> *const c_void;
        fn CFStringGetLength(the_string: *const c_void) -> isize;
        fn CFLocaleCreate(alloc: *const c_void, locale_identifier: *const c_void) -> *const c_void;
        fn CFStringTokenizerCreate(
            alloc: *const c_void,
            string: *const c_void,
            range: CFRange,
            options: usize,
            locale: *const c_void,
        ) -> *const c_void;
        fn CFStringTokenizerAdvanceToNextToken(tokenizer: *const c_void) -> usize;
        fn CFStringTokenizerGetCurrentTokenRange(tokenizer: *const c_void) -> CFRange;
    }

    let utf16: Vec<u16> = text.encode_utf16().collect();
    let cf_str = CfRef(unsafe {
        CFStringCreateWithBytes(
            ptr::null(),
            text.as_ptr(),
            text.len() as isize,
            K_CF_STRING_ENCODING_UTF8,
            false,
        )
    });
    if cf_str.0.is_null() {
        return Err("CFStringCreateWithBytes failed".to_string());
    }

    let locale_id = bcp47.replace('-', "_");
    let cf_locale_id = CfRef(unsafe {
        CFStringCreateWithBytes(
            ptr::null(),
            locale_id.as_ptr(),
            locale_id.len() as isize,
            K_CF_STRING_ENCODING_UTF8,
            false,
        )
    });
    let cf_locale = if !cf_locale_id.0.is_null() {
        CfRef(unsafe { CFLocaleCreate(ptr::null(), cf_locale_id.0) })
    } else {
        CfRef(ptr::null())
    };

    let cf_len = unsafe { CFStringGetLength(cf_str.0) };
    let options = if unit == "sentence" {
        K_CF_STRING_TOKENIZER_UNIT_SENTENCE
    } else if keep_punctuation {
        K_CF_STRING_TOKENIZER_UNIT_WORD_BOUNDARY
    } else {
        K_CF_STRING_TOKENIZER_UNIT_WORD
    };

    let tokenizer = CfRef(unsafe {
        CFStringTokenizerCreate(
            ptr::null(),
            cf_str.0,
            CFRange {
                location: 0,
                length: cf_len,
            },
            options,
            cf_locale.0,
        )
    });
    if tokenizer.0.is_null() {
        return Err("CFStringTokenizerCreate failed".to_string());
    }

    let mut out = Vec::new();
    while unsafe { CFStringTokenizerAdvanceToNextToken(tokenizer.0) } != 0 {
        let range = unsafe { CFStringTokenizerGetCurrentTokenRange(tokenizer.0) };
        if range.location < 0 || range.length <= 0 {
            continue;
        }
        let start = range.location as usize;
        let end = start.saturating_add(range.length as usize).min(utf16.len());
        if start >= end {
            continue;
        }
        let slice = String::from_utf16_lossy(&utf16[start..end]);
        let lead_ws = slice.len() - slice.trim_start().len();
        let trimmed = slice.trim();
        if trimmed.is_empty() {
            continue;
        }
        let adj_start = start + slice[..lead_ws].encode_utf16().count();
        let adj_end = adj_start + trimmed.encode_utf16().count();
        let is_word_like = is_word_like_str(trimmed);
        if unit == "word" && !keep_punctuation && !is_word_like {
            continue;
        }
        out.push(TextSegmentItem {
            text: trimmed.to_string(),
            start: adj_start,
            end: adj_end,
            is_word_like,
        });
        if out.len() >= MAX_SEGMENTS {
            break;
        }
    }
    if unit == "word" && keep_punctuation {
        return Ok(fill_utf16_gaps(text, out));
    }
    Ok(out)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn platform_segment(
    text: &str,
    _bcp47: &str,
    unit: &str,
    keep_punctuation: bool,
) -> Result<Vec<TextSegmentItem>, String> {
    if unit == "sentence" {
        return Ok(segment_sentences(text));
    }

    fn is_cjk(ch: char) -> bool {
        ('\u{3040}'..='\u{30FF}').contains(&ch)
            || ('\u{3400}'..='\u{4DBF}').contains(&ch)
            || ('\u{4E00}'..='\u{9FFF}').contains(&ch)
            || ('\u{AC00}'..='\u{D7AF}').contains(&ch)
    }

    let mut out = Vec::new();
    let mut chars = text.char_indices().peekable();
    let mut utf16_pos = 0usize;
    while let Some((start_b, ch)) = chars.next() {
        let ch_u16 = ch.len_utf16();
        if ch.is_whitespace() {
            utf16_pos += ch_u16;
            continue;
        }
        let seg_u16_start = utf16_pos;
        let mut end_b = start_b + ch.len_utf8();
        utf16_pos += ch_u16;
        if is_cjk(ch) {
            while let Some(&(_, next_ch)) = chars.peek() {
                if !is_cjk(next_ch) {
                    break;
                }
                end_b += next_ch.len_utf8();
                utf16_pos += next_ch.len_utf16();
                chars.next();
            }
        } else if ch.is_ascii_alphanumeric() || ch == '_' {
            while let Some(&(_, next_ch)) = chars.peek() {
                if !(next_ch.is_ascii_alphanumeric() || next_ch == '_') {
                    break;
                }
                end_b += next_ch.len_utf8();
                utf16_pos += next_ch.len_utf16();
                chars.next();
            }
        }
        let slice = &text[start_b..end_b];
        let is_word_like = is_word_like_str(slice);
        if !keep_punctuation && !is_word_like {
            continue;
        }
        out.push(TextSegmentItem {
            text: slice.to_string(),
            start: seg_u16_start,
            end: utf16_pos,
            is_word_like,
        });
        if out.len() >= MAX_SEGMENTS {
            break;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn chinese_word_segmentation() {
        let items = segment("并已核实发布成功", None, None).unwrap();
        let words: Vec<&str> = items.iter().map(|i| i.text.as_str()).collect();
        assert!(!items.is_empty());
        assert_eq!(words.concat(), "并已核实发布成功");
        assert!(
            items.iter().all(|i| i.start < i.end && i.is_word_like),
            "items={items:?}"
        );
        // English Windows runners lack the optional Chinese word-breaker lexicon
        // and fall back to single-character tokens.
        if words
            .iter()
            .any(|w| w.chars().count() > 1 && w.chars().all(|c| !c.is_ascii()))
        {
            assert!(words.contains(&"核实"), "words={words:?}");
            assert!(words.contains(&"发布"), "words={words:?}");
            assert!(words.contains(&"成功"), "words={words:?}");
            assert!(!words.contains(&"并已核实发"), "words={words:?}");
            assert!(!words.contains(&"布成功"), "words={words:?}");
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn mixed_chinese_english_segmentation() {
        let items = segment(
            "两条回复均已通过对应楼层的回复按钮发出，post_id 372218",
            None,
            None,
        )
        .unwrap();
        let words: Vec<&str> = items.iter().map(|i| i.text.as_str()).collect();
        assert!(
            words.contains(&"post_id") || (words.contains(&"post") && words.contains(&"id")),
            "words={words:?}"
        );
        assert!(words.contains(&"372218"), "words={words:?}");
        assert!(!words.contains(&"，"), "words={words:?}");
        assert!(
            words
                .concat()
                .contains("两条回复均已通过对应楼层的回复按钮发出"),
            "words={words:?}"
        );
        if words
            .iter()
            .any(|w| w.chars().count() > 1 && w.chars().all(|c| !c.is_ascii()))
        {
            assert!(words.contains(&"回复"), "words={words:?}");
            assert!(words.contains(&"楼层"), "words={words:?}");
            assert!(words.contains(&"按钮"), "words={words:?}");
        }
    }

    #[test]
    fn sentence_segmentation() {
        let items = segment(
            "第一句。第二句！Hello world. Next one?",
            None,
            Some("sentence"),
        )
        .unwrap();
        assert_eq!(items.len(), 4, "items={items:?}");
        for item in &items {
            assert!(item.start < item.end, "item={item:?}");
        }
        assert!(items[0].text.contains("第一句"));
        assert!(items[1].text.contains("第二句"));
        assert!(items[2].text.contains("Hello world"));
        assert!(items[3].text.contains("Next one"));
    }

    #[test]
    fn empty_and_limit_checks() {
        assert_eq!(segment("   \n\t ", None, None).unwrap(), Vec::new());
        let big = "a".repeat(MAX_INPUT_BYTES + 1);
        assert!(segment(&big, None, None).is_err());
        assert!(segment("hello", None, Some("paragraph")).is_err());
    }

    #[test]
    fn grapheme_segmentation_preserves_emoji_and_combining() {
        let items = segment("Hi 👨‍👩‍👧‍👦 🇨🇳 e\u{0301} 中文", None, Some("grapheme")).unwrap();
        let gs: Vec<&str> = items.iter().map(|i| i.text.as_str()).collect();
        assert_eq!(gs, vec!["H", "i", "👨‍👩‍👧‍👦", "🇨🇳", "e\u{0301}", "中", "文"]);
        for item in &items {
            assert!(item.start < item.end, "item={item:?}");
        }
        assert!(
            items
                .iter()
                .find(|i| i.text == "e\u{0301}")
                .unwrap()
                .is_word_like
        );
        assert!(!items.iter().find(|i| i.text == "👨‍👩‍👧‍👦").unwrap().is_word_like);
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn word_keep_punctuation_toggle() {
        let clean = segment_with_options(
            "你好，世界！",
            SegmentOptions {
                keep_punctuation: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!clean.is_empty());
        assert!(clean.iter().all(|i| i.is_word_like), "clean={clean:?}");
        assert!(!clean.iter().any(|i| i.text == "，" || i.text == "！"));

        let with_punct = segment_with_options(
            "你好，世界！",
            SegmentOptions {
                keep_punctuation: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            with_punct
                .iter()
                .any(|i| !i.is_word_like && (i.text.contains('，') || i.text.contains('！'))),
            "with_punct={with_punct:?}"
        );
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn ephemeral_threads_segment_repeatedly() {
        for _ in 0..3 {
            let handle = std::thread::spawn(|| {
                let items = segment("并已核实发布成功", None, None).unwrap();
                let words: Vec<String> = items.into_iter().map(|i| i.text).collect();
                assert!(!words.is_empty());
                assert_eq!(words.concat(), "并已核实发布成功");
                if words
                    .iter()
                    .any(|w| w.chars().count() > 1 && w.chars().all(|c| !c.is_ascii()))
                {
                    assert!(words.iter().any(|w| w == "核实"), "words={words:?}");
                    assert!(words.iter().any(|w| w == "发布"), "words={words:?}");
                    assert!(words.iter().any(|w| w == "成功"), "words={words:?}");
                }
            });
            handle.join().unwrap();
        }
    }
}
