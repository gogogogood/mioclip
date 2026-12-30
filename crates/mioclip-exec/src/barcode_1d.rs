//! Zero-dependency pure-Rust 1D barcode scanner (`CODE_128`, `EAN_13`, `EAN_8`, `UPC_A`, `CODE_39`).
//!
//! Designed for sharp screenshots, web images, and clean photos with strict
//! start/stop guard and checksum validation to avoid false positives.

use std::collections::HashMap;

use image::GrayImage;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Barcode1dFormat {
    Code128,
    Ean13,
    Ean8,
    UpcA,
    Code39,
}

impl Barcode1dFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Code128 => "CODE_128",
            Self::Ean13 => "EAN_13",
            Self::Ean8 => "EAN_8",
            Self::UpcA => "UPC_A",
            Self::Code39 => "CODE_39",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Barcode1dHit {
    pub text: String,
    pub format: Barcode1dFormat,
    pub y: f32,
    pub x_start: f32,
    pub x_end: f32,
}

/// ISO/IEC 15417 Code 128 bar/space module widths for symbols 0..=105 (6 runs, sum = 11).
const CODE128_PATTERNS: [[u8; 6]; 106] = [
    [2, 1, 2, 2, 2, 2],
    [2, 2, 2, 1, 2, 2],
    [2, 2, 2, 2, 2, 1],
    [1, 2, 1, 2, 2, 3],
    [1, 2, 1, 3, 2, 2],
    [1, 3, 1, 2, 2, 2],
    [1, 2, 2, 2, 1, 3],
    [1, 2, 2, 3, 1, 2],
    [1, 3, 2, 2, 1, 2],
    [2, 2, 1, 2, 1, 3],
    [2, 2, 1, 3, 1, 2],
    [2, 3, 1, 2, 1, 2],
    [1, 1, 2, 2, 3, 2],
    [1, 2, 2, 1, 3, 2],
    [1, 2, 2, 2, 3, 1],
    [1, 1, 3, 2, 2, 2],
    [1, 2, 3, 1, 2, 2],
    [1, 2, 3, 2, 2, 1],
    [2, 2, 3, 2, 1, 1],
    [2, 2, 1, 1, 3, 2],
    [2, 2, 1, 2, 3, 1],
    [2, 1, 3, 2, 1, 2],
    [2, 2, 3, 1, 1, 2],
    [3, 1, 2, 1, 3, 1],
    [3, 1, 1, 2, 2, 2],
    [3, 2, 1, 1, 2, 2],
    [3, 2, 1, 2, 2, 1],
    [3, 1, 2, 2, 1, 2],
    [3, 2, 2, 1, 1, 2],
    [3, 2, 2, 2, 1, 1],
    [2, 1, 2, 1, 2, 3],
    [2, 1, 2, 3, 2, 1],
    [2, 3, 2, 1, 2, 1],
    [1, 1, 1, 3, 2, 3],
    [1, 3, 1, 1, 2, 3],
    [1, 3, 1, 3, 2, 1],
    [1, 1, 2, 3, 1, 3],
    [1, 3, 2, 1, 1, 3],
    [1, 3, 2, 3, 1, 1],
    [2, 1, 1, 3, 1, 3],
    [2, 3, 1, 1, 1, 3],
    [2, 3, 1, 3, 1, 1],
    [1, 1, 2, 1, 3, 3],
    [1, 1, 2, 3, 3, 1],
    [1, 3, 2, 1, 3, 1],
    [1, 1, 3, 1, 2, 3],
    [1, 1, 3, 3, 2, 1],
    [1, 3, 3, 1, 2, 1],
    [3, 1, 3, 1, 2, 1],
    [2, 1, 1, 3, 3, 1],
    [2, 3, 1, 1, 3, 1],
    [2, 1, 3, 1, 1, 3],
    [2, 1, 3, 3, 1, 1],
    [2, 1, 3, 1, 3, 1],
    [3, 1, 1, 1, 2, 3],
    [3, 1, 1, 3, 2, 1],
    [3, 3, 1, 1, 2, 1],
    [3, 1, 2, 1, 1, 3],
    [3, 1, 2, 3, 1, 1],
    [3, 3, 2, 1, 1, 1],
    [3, 1, 4, 1, 1, 1],
    [2, 2, 1, 4, 1, 1],
    [4, 3, 1, 1, 1, 1],
    [1, 1, 1, 2, 2, 4],
    [1, 1, 1, 4, 2, 2],
    [1, 2, 1, 1, 2, 4],
    [1, 2, 1, 4, 2, 1],
    [1, 4, 1, 1, 2, 2],
    [1, 4, 1, 2, 2, 1],
    [1, 1, 2, 2, 1, 4],
    [1, 1, 2, 4, 1, 2],
    [1, 2, 2, 1, 1, 4],
    [1, 2, 2, 4, 1, 1],
    [1, 4, 2, 1, 1, 2],
    [1, 4, 2, 2, 1, 1],
    [2, 4, 1, 2, 1, 1],
    [2, 2, 1, 1, 1, 4],
    [4, 1, 3, 1, 1, 1],
    [2, 4, 1, 1, 1, 2],
    [1, 3, 4, 1, 1, 1],
    [1, 1, 1, 2, 4, 2],
    [1, 2, 1, 1, 4, 2],
    [1, 2, 1, 2, 4, 1],
    [1, 1, 4, 2, 1, 2],
    [1, 2, 4, 1, 1, 2],
    [1, 2, 4, 2, 1, 1],
    [4, 1, 1, 2, 1, 2],
    [4, 2, 1, 1, 1, 2],
    [4, 2, 1, 2, 1, 1],
    [2, 1, 2, 1, 4, 1],
    [2, 1, 4, 1, 2, 1],
    [4, 1, 2, 1, 2, 1],
    [1, 1, 1, 1, 4, 3],
    [1, 1, 1, 3, 4, 1],
    [1, 3, 1, 1, 4, 1],
    [1, 1, 4, 1, 1, 3],
    [1, 1, 4, 3, 1, 1],
    [4, 1, 1, 1, 1, 3],
    [4, 1, 1, 3, 1, 1],
    [1, 1, 3, 1, 4, 1],
    [1, 1, 4, 1, 3, 1],
    [3, 1, 1, 1, 4, 1],
    [4, 1, 1, 1, 3, 1],
    [2, 1, 1, 4, 1, 2],
    [2, 1, 1, 2, 1, 4],
    [2, 1, 1, 2, 3, 2],
];

const CODE128_STOP: [u8; 7] = [2, 3, 3, 1, 1, 1, 2];

/// EAN/UPC L-code (odd parity) widths (sum = 7). R-code uses identical widths on opposite polarity.
const EAN_L: [[u8; 4]; 10] = [
    [3, 2, 1, 1],
    [2, 2, 2, 1],
    [2, 1, 2, 2],
    [1, 4, 1, 1],
    [1, 1, 3, 2],
    [1, 2, 3, 1],
    [1, 1, 1, 4],
    [1, 3, 1, 2],
    [1, 2, 1, 3],
    [3, 1, 1, 2],
];

/// EAN-13 first-digit parity bitmask for digits 1..=6 (`0` = L, `1` = G).
const EAN13_PARITY: [u8; 10] = [
    0b000000, // 0: LLLLLL
    0b001011, // 1: LLGLGG
    0b001101, // 2: LLGGLG
    0b001110, // 3: LLGGGL
    0b010011, // 4: LGLLGG
    0b011001, // 5: LGGLLG
    0b011100, // 6: LGGGLL
    0b010101, // 7: LGLGLG
    0b010110, // 8: LGLGGL
    0b011010, // 9: LGGLGL
];

/// Code 39 9-bit wide/narrow patterns (bit 8 = first bar, bit 0 = last bar; `1` = wide, `0` = narrow).
const CODE39_TABLE: &[(char, u16)] = &[
    ('0', 0b000110100),
    ('1', 0b100100001),
    ('2', 0b001100001),
    ('3', 0b101100000),
    ('4', 0b000110001),
    ('5', 0b100110000),
    ('6', 0b001110000),
    ('7', 0b000100101),
    ('8', 0b100100100),
    ('9', 0b001100100),
    ('A', 0b100001001),
    ('B', 0b001001001),
    ('C', 0b101001000),
    ('D', 0b000011001),
    ('E', 0b100011000),
    ('F', 0b001011000),
    ('G', 0b000001101),
    ('H', 0b100001100),
    ('I', 0b001001100),
    ('J', 0b000011100),
    ('K', 0b100000011),
    ('L', 0b001000011),
    ('M', 0b101000010),
    ('N', 0b000010011),
    ('O', 0b100010010),
    ('P', 0b001010010),
    ('Q', 0b000000111),
    ('R', 0b100000110),
    ('S', 0b001000110),
    ('T', 0b000010110),
    ('U', 0b110000001),
    ('V', 0b011000001),
    ('W', 0b111000000),
    ('X', 0b010010001),
    ('Y', 0b110010000),
    ('Z', 0b011010000),
    ('-', 0b010000101),
    ('.', 0b110000100),
    (' ', 0b011000100),
    ('$', 0b010101000),
    ('/', 0b010100010),
    ('+', 0b010001010),
    ('%', 0b000101010),
    ('*', 0b010010100),
];

#[derive(Clone, Copy)]
struct Run {
    dark: bool,
    start: u32,
    len: u32,
}

fn extract_runs(row: &[u8]) -> Option<Vec<Run>> {
    if row.len() < 16 {
        return None;
    }
    let mut min_v = 255u8;
    let mut max_v = 0u8;
    for &p in row {
        if p < min_v {
            min_v = p;
        }
        if p > max_v {
            max_v = p;
        }
    }
    if max_v.saturating_sub(min_v) < 40 {
        return None;
    }
    let threshold = ((u16::from(min_v) + u16::from(max_v)) / 2) as u8;
    let mut runs = Vec::with_capacity(128);
    let mut cur_dark = row[0] < threshold;
    let mut cur_start = 0u32;
    for (i, &p) in row.iter().enumerate().skip(1) {
        let dark = p < threshold;
        if dark != cur_dark {
            runs.push(Run {
                dark: cur_dark,
                start: cur_start,
                len: i as u32 - cur_start,
            });
            cur_dark = dark;
            cur_start = i as u32;
        }
    }
    runs.push(Run {
        dark: cur_dark,
        start: cur_start,
        len: row.len() as u32 - cur_start,
    });
    (runs.len() >= 18).then_some(runs)
}

fn pattern_variance(runs: &[Run], pattern: &[u8]) -> Option<f32> {
    let mut total_px = 0u32;
    let mut total_mod = 0u32;
    for (r, &m) in runs.iter().zip(pattern.iter()) {
        total_px = total_px.saturating_add(r.len);
        total_mod = total_mod.saturating_add(u32::from(m));
    }
    if total_px < total_mod || total_mod == 0 {
        return None;
    }
    let unit = total_px as f32 / total_mod as f32;
    let max_ind_var = 0.65 * unit;
    let mut total_var = 0.0f32;
    for (r, &m) in runs.iter().zip(pattern.iter()) {
        let expected = u32::from(m) as f32 * unit;
        let diff = (r.len as f32 - expected).abs();
        if diff > max_ind_var {
            return None;
        }
        total_var += diff / expected;
    }
    Some(total_var / pattern.len() as f32)
}

fn match_code128_symbol(runs: &[Run]) -> Option<usize> {
    let mut best_idx = None;
    let mut best_var = 0.34f32;
    for (idx, pat) in CODE128_PATTERNS.iter().enumerate() {
        if let Some(v) = pattern_variance(runs, pat)
            && v < best_var
        {
            best_var = v;
            best_idx = Some(idx);
        }
    }
    best_idx
}

fn decode_code128_line(runs: &[Run]) -> Vec<(String, u32, u32)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 19 < runs.len() {
        if !runs[i].dark {
            i += 1;
            continue;
        }
        let start_sym = match_code128_symbol(&runs[i..i + 6]);
        let Some(mut set) = (match start_sym {
            Some(103) => Some('A'),
            Some(104) => Some('B'),
            Some(105) => Some('C'),
            _ => None,
        }) else {
            i += 2;
            continue;
        };
        let x_start = runs[i].start;
        let start_val = start_sym.unwrap_or(0) as u32;
        let mut symbols = Vec::new();
        let mut pos = i + 6;
        let mut found_stop = false;
        let mut x_end = x_start;
        while pos + 7 <= runs.len() {
            if pattern_variance(&runs[pos..pos + 7], &CODE128_STOP).is_some() {
                found_stop = true;
                x_end = runs[pos + 6].start + runs[pos + 6].len;
                break;
            }
            let Some(sym) = match_code128_symbol(&runs[pos..pos + 6]) else {
                break;
            };
            symbols.push(sym);
            pos += 6;
            if symbols.len() > 160 {
                break;
            }
        }
        if !found_stop || symbols.len() < 2 {
            i += 2;
            continue;
        }
        let check = symbols.pop().unwrap_or(0) as u32;
        let mut sum = start_val;
        for (idx, &s) in symbols.iter().enumerate() {
            sum += (idx as u32 + 1) * s as u32;
        }
        if sum % 103 != check {
            i += 2;
            continue;
        }
        let mut text = String::new();
        let mut shift_once = false;
        for &s in &symbols {
            let cur_set = if shift_once {
                shift_once = false;
                if set == 'A' { 'B' } else { 'A' }
            } else {
                set
            };
            match (cur_set, s) {
                ('A', 100) | ('C', 100) => set = 'B',
                ('A', 99) | ('B', 99) => set = 'C',
                ('B', 101) | ('C', 101) => set = 'A',
                ('A', 98) | ('B', 98) => shift_once = true,
                (_, 96..=102) => {}
                ('C', 0..=99) => {
                    use std::fmt::Write as _;
                    let _ = write!(text, "{s:02}");
                }
                ('A', 0..=63) => text.push((s as u8 + 32) as char),
                ('A', 64..=95) => text.push((s as u8 - 64) as char),
                ('B', 0..=95) => text.push((s as u8 + 32) as char),
                _ => {}
            }
        }
        if !text.is_empty() {
            out.push((text, x_start, x_end));
            i = pos + 7;
        } else {
            i += 2;
        }
    }
    out
}

fn match_ean_digit(runs: &[Run], allow_g: bool) -> Option<(u8, bool)> {
    let mut best: Option<(u8, bool)> = None;
    let mut best_var = 0.36f32;
    for (d, pat) in EAN_L.iter().enumerate() {
        if let Some(v) = pattern_variance(runs, pat)
            && v < best_var
        {
            best_var = v;
            best = Some((d as u8, false));
        }
        if allow_g {
            let g_pat = [pat[3], pat[2], pat[1], pat[0]];
            if let Some(v) = pattern_variance(runs, &g_pat)
                && v < best_var
            {
                best_var = v;
                best = Some((d as u8, true));
            }
        }
    }
    best
}

fn ean_checksum_ok(digits: &[u8]) -> bool {
    let sum: u32 = if digits.len() == 13 {
        digits
            .iter()
            .enumerate()
            .map(|(i, &d)| u32::from(d) * if i % 2 == 0 { 1 } else { 3 })
            .sum()
    } else if digits.len() == 8 {
        digits
            .iter()
            .enumerate()
            .map(|(i, &d)| u32::from(d) * if i % 2 == 0 { 3 } else { 1 })
            .sum()
    } else {
        return false;
    };
    sum.is_multiple_of(10)
}

fn decode_ean_line(runs: &[Run]) -> Vec<(Barcode1dFormat, String, u32, u32)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 32 < runs.len() {
        if !runs[i].dark {
            i += 1;
            continue;
        }
        if pattern_variance(&runs[i..i + 3], &[1, 1, 1]).is_none() {
            i += 2;
            continue;
        }
        let x_start = runs[i].start;

        // Try EAN-13 (3 + 24 + 5 + 24 + 3 = 59 runs).
        if i + 59 <= runs.len() {
            let center_off = i + 27;
            let end_off = i + 56;
            if pattern_variance(&runs[center_off..center_off + 5], &[1, 1, 1, 1, 1]).is_some()
                && pattern_variance(&runs[end_off..end_off + 3], &[1, 1, 1]).is_some()
            {
                let mut parity = 0u8;
                let mut digits = [0u8; 13];
                let mut ok = true;
                for k in 0..6 {
                    let off = i + 3 + k * 4;
                    let Some((d, is_g)) = match_ean_digit(&runs[off..off + 4], true) else {
                        ok = false;
                        break;
                    };
                    digits[1 + k] = d;
                    parity = (parity << 1) | u8::from(is_g);
                }
                if ok && let Some(first) = EAN13_PARITY.iter().position(|&p| p == parity) {
                    digits[0] = first as u8;
                    for k in 0..6 {
                        let off = center_off + 5 + k * 4;
                        let Some((d, _)) = match_ean_digit(&runs[off..off + 4], false) else {
                            ok = false;
                            break;
                        };
                        digits[7 + k] = d;
                    }
                    if ok && ean_checksum_ok(&digits) {
                        let s: String = digits.iter().map(|&d| (b'0' + d) as char).collect();
                        let x_end = runs[end_off + 2].start + runs[end_off + 2].len;
                        out.push((Barcode1dFormat::Ean13, s, x_start, x_end));
                        i = end_off + 3;
                        continue;
                    }
                }
            }
        }

        // Try EAN-8 (3 + 16 + 5 + 16 + 3 = 43 runs).
        if i + 43 <= runs.len() {
            let center_off = i + 19;
            let end_off = i + 40;
            if pattern_variance(&runs[center_off..center_off + 5], &[1, 1, 1, 1, 1]).is_some()
                && pattern_variance(&runs[end_off..end_off + 3], &[1, 1, 1]).is_some()
            {
                let mut digits = [0u8; 8];
                let mut ok = true;
                for (k, slot) in digits.iter_mut().enumerate().take(4) {
                    let off = i + 3 + k * 4;
                    let Some((d, _)) = match_ean_digit(&runs[off..off + 4], false) else {
                        ok = false;
                        break;
                    };
                    *slot = d;
                }
                if ok {
                    for (k, slot) in digits.iter_mut().skip(4).enumerate() {
                        let off = center_off + 5 + k * 4;
                        let Some((d, _)) = match_ean_digit(&runs[off..off + 4], false) else {
                            ok = false;
                            break;
                        };
                        *slot = d;
                    }
                }
                if ok && ean_checksum_ok(&digits) {
                    let s: String = digits.iter().map(|&d| (b'0' + d) as char).collect();
                    let x_end = runs[end_off + 2].start + runs[end_off + 2].len;
                    out.push((Barcode1dFormat::Ean8, s, x_start, x_end));
                    i = end_off + 3;
                    continue;
                }
            }
        }

        i += 2;
    }
    out
}

fn match_code39_char(runs: &[Run]) -> Option<char> {
    let mut lens = [0u32; 9];
    for (k, r) in runs.iter().enumerate() {
        lens[k] = r.len;
    }
    let mut sorted = lens;
    sorted.sort_unstable();
    // 6 narrow + 3 wide: threshold midway between 6th and 7th sorted lengths.
    let max_narrow = sorted[5];
    let min_wide = sorted[6];
    if min_wide <= max_narrow || (min_wide as f32) < (max_narrow as f32 * 1.45) {
        return None;
    }
    let split = (max_narrow + min_wide) as f32 / 2.0;
    let mut mask = 0u16;
    for &l in &lens {
        mask = (mask << 1) | u16::from(l as f32 > split);
    }
    CODE39_TABLE
        .iter()
        .find_map(|&(ch, pat)| (pat == mask).then_some(ch))
}

fn decode_code39_line(runs: &[Run]) -> Vec<(String, u32, u32)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 28 < runs.len() {
        if !runs[i].dark {
            i += 1;
            continue;
        }
        if match_code39_char(&runs[i..i + 9]) != Some('*') {
            i += 2;
            continue;
        }
        let x_start = runs[i].start;
        let mut pos = i + 10;
        let mut text = String::new();
        let mut closed = false;
        let mut x_end = x_start;
        while pos + 9 <= runs.len() {
            if !runs[pos].dark {
                break;
            }
            let Some(ch) = match_code39_char(&runs[pos..pos + 9]) else {
                break;
            };
            if ch == '*' {
                closed = true;
                x_end = runs[pos + 8].start + runs[pos + 8].len;
                break;
            }
            text.push(ch);
            pos += 10;
            if text.len() > 120 {
                break;
            }
        }
        if closed && !text.is_empty() {
            out.push((text, x_start, x_end));
            i = pos + 10;
        } else {
            i += 2;
        }
    }
    out
}

/// Scans horizontal lines of `luma` for supported 1D barcode formats.
/// When `allowed` is empty, all supported 1D formats are searched.
pub fn scan_1d(luma: &GrayImage, allowed: &[Barcode1dFormat]) -> Vec<Barcode1dHit> {
    let (w, h) = luma.dimensions();
    if w < 24 || h < 4 {
        return Vec::new();
    }
    let want = |f: Barcode1dFormat| allowed.is_empty() || allowed.contains(&f);
    let want_c128 = want(Barcode1dFormat::Code128);
    let want_ean13 = want(Barcode1dFormat::Ean13);
    let want_upca = want(Barcode1dFormat::UpcA);
    let want_ean8 = want(Barcode1dFormat::Ean8);
    let want_c39 = want(Barcode1dFormat::Code39);
    if !(want_c128 || want_ean13 || want_upca || want_ean8 || want_c39) {
        return Vec::new();
    }

    let raw = luma.as_raw();
    let stride = w as usize;
    let lines = 28usize.min(h as usize);
    let mut rev_runs = Vec::new();
    let mut best: HashMap<(Barcode1dFormat, String), (usize, Barcode1dHit)> = HashMap::new();

    let mut record = |fmt: Barcode1dFormat, text: String, y: f32, xs: u32, xe: u32| {
        let key = (fmt, text.clone());
        let entry = best.entry(key).or_insert((
            0,
            Barcode1dHit {
                text,
                format: fmt,
                y,
                x_start: xs as f32,
                x_end: xe as f32,
            },
        ));
        entry.0 += 1;
    };

    for step in 0..lines {
        let y_idx = ((step * 2 + 1) * h as usize) / (lines * 2);
        let row = &raw[y_idx * stride..(y_idx + 1) * stride];
        let Some(runs) = extract_runs(row) else {
            continue;
        };
        let y = y_idx as f32;

        // Scan forward and reversed (handles upside-down 1D barcodes cleanly).
        rev_runs.clear();
        rev_runs.extend(runs.iter().rev().map(|r| Run {
            dark: r.dark,
            start: w.saturating_sub(r.start + r.len),
            len: r.len,
        }));

        for (line_runs, reversed) in [(&runs, false), (&rev_runs, true)] {
            if want_c128 {
                for (text, xs, xe) in decode_code128_line(line_runs) {
                    let (a, b) = if reversed { (w - xe, w - xs) } else { (xs, xe) };
                    record(Barcode1dFormat::Code128, text, y, a, b);
                }
            }
            if want_ean13 || want_upca || want_ean8 {
                for (fmt, text, xs, xe) in decode_ean_line(line_runs) {
                    let (a, b) = if reversed { (w - xe, w - xs) } else { (xs, xe) };
                    match fmt {
                        Barcode1dFormat::Ean13 => {
                            if want_upca && !want_ean13 && text.starts_with('0') {
                                record(Barcode1dFormat::UpcA, text[1..].to_owned(), y, a, b);
                            } else if want_ean13 {
                                record(Barcode1dFormat::Ean13, text, y, a, b);
                            } else if want_upca && text.starts_with('0') {
                                record(Barcode1dFormat::UpcA, text[1..].to_owned(), y, a, b);
                            }
                        }
                        Barcode1dFormat::Ean8 if want_ean8 => {
                            record(Barcode1dFormat::Ean8, text, y, a, b);
                        }
                        _ => {}
                    }
                }
            }
            if want_c39 {
                for (text, xs, xe) in decode_code39_line(line_runs) {
                    let (a, b) = if reversed { (w - xe, w - xs) } else { (xs, xe) };
                    record(Barcode1dFormat::Code39, text, y, a, b);
                }
            }
        }
    }

    let mut hits: Vec<(usize, Barcode1dHit)> = best.into_values().collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.y.total_cmp(&b.1.y)));
    hits.into_iter().map(|(_, h)| h).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use image::Luma;

    fn render_modules(modules: &[bool], module_px: u32, height: u32, quiet: u32) -> GrayImage {
        let total_w = (modules.len() as u32 + quiet * 2) * module_px;
        let mut img = GrayImage::from_pixel(total_w, height, Luma([255u8]));
        for (i, &dark) in modules.iter().enumerate() {
            if !dark {
                continue;
            }
            let x0 = (i as u32 + quiet) * module_px;
            for y in 8..height.saturating_sub(8) {
                for x in x0..x0 + module_px {
                    img.put_pixel(x, y, Luma([0u8]));
                }
            }
        }
        img
    }

    fn push_pattern(modules: &mut Vec<bool>, pat: &[u8]) {
        let mut dark = true;
        for &n in pat {
            for _ in 0..n {
                modules.push(dark);
            }
            dark = !dark;
        }
    }

    pub(crate) fn encode_code128_b(text: &str) -> GrayImage {
        let mut syms = vec![104usize];
        let mut sum = 104usize;
        for (idx, b) in text.bytes().enumerate() {
            let s = (b - 32) as usize;
            syms.push(s);
            sum += (idx + 1) * s;
        }
        syms.push(sum % 103);
        let mut modules = Vec::new();
        for s in syms {
            push_pattern(&mut modules, &CODE128_PATTERNS[s]);
        }
        push_pattern(&mut modules, &CODE128_STOP);
        render_modules(&modules, 2, 72, 12)
    }

    pub(crate) fn encode_ean13(digits13: &str) -> GrayImage {
        let d: Vec<usize> = digits13.bytes().map(|b| (b - b'0') as usize).collect();
        let parity = EAN13_PARITY[d[0]];
        let mut modules = Vec::new();
        push_pattern(&mut modules, &[1, 1, 1]);
        for k in 0..6 {
            let is_g = ((parity >> (5 - k)) & 1) == 1;
            let p = EAN_L[d[1 + k]];
            let mut dark = false;
            let iter: [u8; 4] = if is_g { [p[3], p[2], p[1], p[0]] } else { p };
            for n in iter {
                for _ in 0..n {
                    modules.push(dark);
                }
                dark = !dark;
            }
        }
        // Center guard: S B S B S
        for (idx, _) in [1, 1, 1, 1, 1].iter().enumerate() {
            modules.push(idx % 2 == 1);
        }
        for k in 0..6 {
            push_pattern(&mut modules, &EAN_L[d[7 + k]]);
        }
        push_pattern(&mut modules, &[1, 1, 1]);
        render_modules(&modules, 3, 80, 12)
    }

    fn encode_ean8(digits8: &str) -> GrayImage {
        let d: Vec<usize> = digits8.bytes().map(|b| (b - b'0') as usize).collect();
        let mut modules = Vec::new();
        push_pattern(&mut modules, &[1, 1, 1]);
        for &digit in &d[0..4] {
            let mut dark = false;
            for n in EAN_L[digit] {
                for _ in 0..n {
                    modules.push(dark);
                }
                dark = !dark;
            }
        }
        for idx in 0..5 {
            modules.push(idx % 2 == 1);
        }
        for &digit in &d[4..8] {
            push_pattern(&mut modules, &EAN_L[digit]);
        }
        push_pattern(&mut modules, &[1, 1, 1]);
        render_modules(&modules, 3, 80, 12)
    }

    fn encode_code39(text: &str) -> GrayImage {
        let mut modules = Vec::new();
        for ch in std::iter::once('*')
            .chain(text.chars())
            .chain(std::iter::once('*'))
        {
            let (_, mask) = CODE39_TABLE.iter().find(|&&(c, _)| c == ch).unwrap();
            for bit in (0..9).rev() {
                let dark = (8 - bit) % 2 == 0;
                let width = if ((mask >> bit) & 1) == 1 { 3 } else { 1 };
                for _ in 0..width {
                    modules.push(dark);
                }
            }
            modules.push(false);
        }
        render_modules(&modules, 2, 72, 12)
    }

    #[test]
    fn decodes_code128_ean13_upca_ean8_code39_and_rotated() {
        let c128 = encode_code128_b("MIOCLIP-2026");
        let h1 = scan_1d(&c128, &[]);
        assert_eq!(h1.len(), 1);
        assert_eq!(h1[0].format, Barcode1dFormat::Code128);
        assert_eq!(h1[0].text, "MIOCLIP-2026");

        let e13 = encode_ean13("6901234567892");
        let h2 = scan_1d(&e13, &[]);
        assert_eq!(h2.len(), 1);
        assert_eq!(h2[0].format, Barcode1dFormat::Ean13);
        assert_eq!(h2[0].text, "6901234567892");

        let upca = encode_ean13("0012345678905");
        let h_upc = scan_1d(&upca, &[Barcode1dFormat::UpcA]);
        assert_eq!(h_upc.len(), 1);
        assert_eq!(h_upc[0].format, Barcode1dFormat::UpcA);
        assert_eq!(h_upc[0].text, "012345678905");

        let e8 = encode_ean8("96385074");
        let h3 = scan_1d(&e8, &[]);
        assert_eq!(h3.len(), 1);
        assert_eq!(h3[0].format, Barcode1dFormat::Ean8);
        assert_eq!(h3[0].text, "96385074");

        let c39 = encode_code39("HELLO-39");
        let h4 = scan_1d(&c39, &[]);
        assert_eq!(h4.len(), 1);
        assert_eq!(h4[0].format, Barcode1dFormat::Code39);
        assert_eq!(h4[0].text, "HELLO-39");

        // Inverted image
        let mut inv = c128.clone();
        for p in inv.pixels_mut() {
            p.0[0] = 255 - p.0[0];
        }
        // scan_1d itself expects dark-on-light; image_ops handles inversion fallback.
        assert!(scan_1d(&inv, &[]).is_empty());
        // Flip 180 degrees -> reversed scanline still decodes.
        let rot180 = image::imageops::rotate180(&c128);
        let h_rev = scan_1d(&rot180, &[]);
        assert_eq!(h_rev.len(), 1);
        assert_eq!(h_rev[0].text, "MIOCLIP-2026");
    }
}
