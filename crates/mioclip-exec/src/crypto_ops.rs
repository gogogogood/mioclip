//! Cryptographic hashing, HMAC, UUID v4, and CSPRNG byte helpers for JS extensions (`mioclip.crypto`).
//!
//! Uses `sha2` (`Sha256`, `Sha512`) and `getrandom` (OS CSPRNG), plus compact pure-Rust
//! RFC 1321 MD5 and RFC 3174 SHA-1 so third-party translation/cloud API signatures work
//! without adding extra dependencies.

use std::fmt::Write as _;

use base64::Engine as _;
use sha2::{Digest as _, Sha256, Sha512};

/// Maximum input payload accepted by `hash` and `hmac` (16 MiB).
pub const MAX_CRYPTO_INPUT_BYTES: usize = 16 * 1024 * 1024;
/// Maximum file size accepted by streaming `hash_file` (8 GiB).
pub const MAX_HASH_FILE_BYTES: u64 = 8 * 1024 * 1024 * 1024;
/// Maximum wall-clock duration allowed for a single streaming `hash_file` call (60s).
pub const HASH_FILE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
/// Maximum byte count accepted by `random_bytes`.
pub const MAX_RANDOM_BYTES: usize = 4096;

fn encode_output(bytes: &[u8], encoding: Option<&str>) -> Result<String, String> {
    match encoding.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        None | Some("") | Some("hex") => {
            let mut out = String::with_capacity(bytes.len() * 2);
            for b in bytes {
                let _ = write!(out, "{b:02x}");
            }
            Ok(out)
        }
        Some("base64") | Some("b64") => Ok(base64::engine::general_purpose::STANDARD.encode(bytes)),
        Some(other) => Err(format!(
            "unsupported encoding `{other}` (expected \"hex\" or \"base64\")"
        )),
    }
}

const MD5_S: [u32; 64] = [
    7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9,
    14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15,
    21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
];
const MD5_K: [u32; 64] = [
    0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
    0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
    0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
    0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
    0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
    0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
    0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
    0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
];

struct Md5Hasher {
    state: [u32; 4],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Md5Hasher {
    fn new() -> Self {
        Self {
            state: [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476],
            buf: [0u8; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    fn compress(state: &mut [u32; 4], chunk: &[u8; 64]) {
        let mut m = [0u32; 16];
        for (i, w) in m.iter_mut().enumerate() {
            let o = i * 4;
            *w = u32::from_le_bytes([chunk[o], chunk[o + 1], chunk[o + 2], chunk[o + 3]]);
        }
        let (mut a, mut b, mut c, mut d) = (state[0], state[1], state[2], state[3]);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(MD5_K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(MD5_S[i]));
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                Self::compress(&mut self.state, &self.buf);
                self.buf_len = 0;
            }
        }
        let (chunks, rem) = data.as_chunks::<64>();
        for chunk in chunks {
            Self::compress(&mut self.state, chunk);
        }
        if !rem.is_empty() {
            self.buf[..rem.len()].copy_from_slice(rem);
            self.buf_len = rem.len();
        }
    }

    fn finalize(mut self) -> [u8; 16] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            self.buf[self.buf_len..64].fill(0);
            Self::compress(&mut self.state, &self.buf);
            self.buf_len = 0;
        }
        self.buf[self.buf_len..56].fill(0);
        self.buf[56..64].copy_from_slice(&bit_len.to_le_bytes());
        Self::compress(&mut self.state, &self.buf);

        let mut out = [0u8; 16];
        out[0..4].copy_from_slice(&self.state[0].to_le_bytes());
        out[4..8].copy_from_slice(&self.state[1].to_le_bytes());
        out[8..12].copy_from_slice(&self.state[2].to_le_bytes());
        out[12..16].copy_from_slice(&self.state[3].to_le_bytes());
        out
    }
}

fn md5_digest(data: &[u8]) -> [u8; 16] {
    let mut h = Md5Hasher::new();
    h.update(data);
    h.finalize()
}

struct Sha1Hasher {
    state: [u32; 5],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Sha1Hasher {
    fn new() -> Self {
        Self {
            state: [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0],
            buf: [0u8; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    fn compress(state: &mut [u32; 5], chunk: &[u8; 64]) {
        let mut w = [0u32; 80];
        for (i, slot) in w.iter_mut().enumerate().take(16) {
            let o = i * 4;
            *slot = u32::from_be_bytes([chunk[o], chunk[o + 1], chunk[o + 2], chunk[o + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) =
            (state[0], state[1], state[2], state[3], state[4]);
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5a827999u32),
                20..=39 => (b ^ c ^ d, 0x6ed9eba1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32),
                _ => (b ^ c ^ d, 0xca62c1d6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                Self::compress(&mut self.state, &self.buf);
                self.buf_len = 0;
            }
        }
        let (chunks, rem) = data.as_chunks::<64>();
        for chunk in chunks {
            Self::compress(&mut self.state, chunk);
        }
        if !rem.is_empty() {
            self.buf[..rem.len()].copy_from_slice(rem);
            self.buf_len = rem.len();
        }
    }

    fn finalize(mut self) -> [u8; 20] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            self.buf[self.buf_len..64].fill(0);
            Self::compress(&mut self.state, &self.buf);
            self.buf_len = 0;
        }
        self.buf[self.buf_len..56].fill(0);
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        Self::compress(&mut self.state, &self.buf);

        let mut out = [0u8; 20];
        out[0..4].copy_from_slice(&self.state[0].to_be_bytes());
        out[4..8].copy_from_slice(&self.state[1].to_be_bytes());
        out[8..12].copy_from_slice(&self.state[2].to_be_bytes());
        out[12..16].copy_from_slice(&self.state[3].to_be_bytes());
        out[16..20].copy_from_slice(&self.state[4].to_be_bytes());
        out
    }
}

fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h = Sha1Hasher::new();
    h.update(data);
    h.finalize()
}

fn raw_hash(algo: &str, data: &[u8]) -> Result<(Vec<u8>, usize), String> {
    match algo.trim().to_ascii_lowercase().as_str() {
        "md5" => Ok((md5_digest(data).to_vec(), 64)),
        "sha1" | "sha-1" => Ok((sha1_digest(data).to_vec(), 64)),
        "sha256" | "sha-256" => Ok((Sha256::digest(data).to_vec(), 64)),
        "sha512" | "sha-512" => Ok((Sha512::digest(data).to_vec(), 128)),
        other => Err(format!(
            "unsupported hash algorithm `{other}` (expected md5, sha1, sha256, or sha512)"
        )),
    }
}

/// Computes a message digest using `md5`, `sha1`, `sha256`, or `sha512`.
pub fn hash(algo: &str, data: &str, encoding: Option<&str>) -> Result<String, String> {
    if data.len() > MAX_CRYPTO_INPUT_BYTES {
        return Err(format!(
            "input exceeds {MAX_CRYPTO_INPUT_BYTES} bytes limit"
        ));
    }
    let (digest, _) = raw_hash(algo, data.as_bytes())?;
    encode_output(&digest, encoding)
}

/// Computes one or more streaming file digests (`md5`, `sha1`, `sha256`, `sha512`) in a single
/// disk pass using a fixed 256 KiB buffer, bounded by [`MAX_HASH_FILE_BYTES`] (8 GiB) and
/// [`HASH_FILE_TIMEOUT`] (60s).
pub fn hash_file_multi(
    algos: &[&str],
    raw_path: &str,
    encoding: Option<&str>,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    use std::collections::BTreeMap;
    use std::io::Read as _;
    use std::time::Instant;

    if algos.is_empty() {
        return Err("at least one hash algorithm is required".into());
    }

    let mut md5_h: Option<Md5Hasher> = None;
    let mut sha1_h: Option<Sha1Hasher> = None;
    let mut sha256_h: Option<Sha256> = None;
    let mut sha512_h: Option<Sha512> = None;

    for raw in algos {
        match raw.trim().to_ascii_lowercase().as_str() {
            "md5" => {
                md5_h.get_or_insert_with(Md5Hasher::new);
            }
            "sha1" | "sha-1" => {
                sha1_h.get_or_insert_with(Sha1Hasher::new);
            }
            "sha256" | "sha-256" => {
                sha256_h.get_or_insert_with(Sha256::new);
            }
            "sha512" | "sha-512" => {
                sha512_h.get_or_insert_with(Sha512::new);
            }
            other => {
                return Err(format!(
                    "unsupported hash algorithm `{other}` (expected md5, sha1, sha256, or sha512)"
                ));
            }
        }
    }

    let path = crate::fs_ops::resolve_path(raw_path)?;
    crate::fs_ops::guard_not_protected_secret_path(&path)?;
    let meta = std::fs::metadata(&path).map_err(|e| format!("failed to stat file: {e}"))?;
    if !meta.is_file() {
        return Err("target path is not a regular file".into());
    }
    if meta.len() > MAX_HASH_FILE_BYTES {
        return Err(format!(
            "file exceeds {MAX_HASH_FILE_BYTES} bytes limit ({} bytes)",
            meta.len()
        ));
    }

    let mut file =
        std::fs::File::open(&path).map_err(|e| format!("failed to open file for hashing: {e}"))?;
    let mut buf = vec![0u8; 256 * 1024];
    let started = Instant::now();
    let mut since_check = 0usize;
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("failed to read file for hashing: {e}"))?;
        if n == 0 {
            break;
        }
        let chunk = &buf[..n];
        if let Some(h) = md5_h.as_mut() {
            h.update(chunk);
        }
        if let Some(h) = sha1_h.as_mut() {
            h.update(chunk);
        }
        if let Some(h) = sha256_h.as_mut() {
            h.update(chunk);
        }
        if let Some(h) = sha512_h.as_mut() {
            h.update(chunk);
        }
        since_check += n;
        if since_check >= 4 * 1024 * 1024 {
            if crate::is_cancelled() {
                return Err("hashing cancelled".into());
            }
            if started.elapsed() > HASH_FILE_TIMEOUT {
                return Err("hashing timed out".into());
            }
            since_check = 0;
        }
    }

    let mut out = BTreeMap::new();
    if let Some(h) = md5_h {
        out.insert("md5".into(), encode_output(&h.finalize(), encoding)?);
    }
    if let Some(h) = sha1_h {
        out.insert("sha1".into(), encode_output(&h.finalize(), encoding)?);
    }
    if let Some(h) = sha256_h {
        out.insert("sha256".into(), encode_output(&h.finalize(), encoding)?);
    }
    if let Some(h) = sha512_h {
        out.insert("sha512".into(), encode_output(&h.finalize(), encoding)?);
    }
    Ok(out)
}

/// Computes a streaming file digest (`md5`, `sha1`, `sha256`, `sha512`) using fixed 256 KiB RAM.
pub fn hash_file(algo: &str, raw_path: &str, encoding: Option<&str>) -> Result<String, String> {
    let map = hash_file_multi(&[algo], raw_path, encoding)?;
    map.into_values()
        .next()
        .ok_or_else(|| "missing digest output".into())
}

fn decode_input_bytes(raw: &str, encoding: Option<&str>) -> Result<Vec<u8>, String> {
    match encoding.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        None | Some("") | Some("utf8") | Some("utf-8") => Ok(raw.as_bytes().to_vec()),
        Some("hex") => {
            let cleaned: Vec<u8> = raw.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
            if !cleaned.len().is_multiple_of(2) {
                return Err("invalid hex key: odd length".to_owned());
            }
            let hex_val = |b: u8| -> Result<u8, String> {
                match b {
                    b'0'..=b'9' => Ok(b - b'0'),
                    b'a'..=b'f' => Ok(b - b'a' + 10),
                    b'A'..=b'F' => Ok(b - b'A' + 10),
                    _ => Err(format!("invalid hex character `{}` in key", b as char)),
                }
            };
            let mut out = Vec::with_capacity(cleaned.len() / 2);
            for pair in cleaned.as_chunks::<2>().0 {
                out.push((hex_val(pair[0])? << 4) | hex_val(pair[1])?);
            }
            Ok(out)
        }
        Some("base64") | Some("b64") => base64::engine::general_purpose::STANDARD
            .decode(raw.trim())
            .map_err(|e| format!("invalid base64 key: {e}")),
        Some(other) => Err(format!(
            "unsupported key encoding `{other}` (expected \"utf8\", \"hex\", or \"base64\")"
        )),
    }
}

/// Computes an RFC 2104 HMAC using `md5`, `sha1`, `sha256`, or `sha512`.
pub fn hmac(algo: &str, key: &str, data: &str, encoding: Option<&str>) -> Result<String, String> {
    hmac_with_key_encoding(algo, key, data, encoding, None)
}

/// Computes an RFC 2104 HMAC with an optional input key encoding (`utf8`, `hex`, or `base64`),
/// enabling chained binary signatures such as Tencent Cloud TC3-HMAC-SHA256 and AWS SigV4.
pub fn hmac_with_key_encoding(
    algo: &str,
    key: &str,
    data: &str,
    encoding: Option<&str>,
    key_encoding: Option<&str>,
) -> Result<String, String> {
    let key_bytes = decode_input_bytes(key, key_encoding)?;
    if key_bytes.len() > MAX_CRYPTO_INPUT_BYTES || data.len() > MAX_CRYPTO_INPUT_BYTES {
        return Err(format!(
            "input exceeds {MAX_CRYPTO_INPUT_BYTES} bytes limit"
        ));
    }
    let (key_digest, block_size) = raw_hash(algo, &key_bytes)?;
    let mut k_pad = vec![0u8; block_size];
    if key_bytes.len() > block_size {
        k_pad[..key_digest.len()].copy_from_slice(&key_digest);
    } else {
        k_pad[..key_bytes.len()].copy_from_slice(&key_bytes);
    }

    let mut inner = Vec::with_capacity(block_size + data.len());
    for b in &k_pad {
        inner.push(b ^ 0x36);
    }
    inner.extend_from_slice(data.as_bytes());
    let (inner_digest, _) = raw_hash(algo, &inner)?;

    let mut outer = Vec::with_capacity(block_size + inner_digest.len());
    for b in &k_pad {
        outer.push(b ^ 0x5c);
    }
    outer.extend_from_slice(&inner_digest);
    let (mac, _) = raw_hash(algo, &outer)?;
    encode_output(&mac, encoding)
}

/// Generates a random RFC 4122 UUID v4 string.
pub fn uuid_v4() -> Result<String, String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| format!("CSPRNG failed: {e}"))?;
    b[6] = (b[6] & 0x0f) | 0x40; // version 4
    b[8] = (b[8] & 0x3f) | 0x80; // variant RFC 4122
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0],
        b[1],
        b[2],
        b[3],
        b[4],
        b[5],
        b[6],
        b[7],
        b[8],
        b[9],
        b[10],
        b[11],
        b[12],
        b[13],
        b[14],
        b[15]
    ))
}

/// Generates `len` cryptographically secure random bytes encoded as hex or base64.
pub fn random_bytes(len: usize, encoding: Option<&str>) -> Result<String, String> {
    if len == 0 || len > MAX_RANDOM_BYTES {
        return Err(format!("len must be between 1 and {MAX_RANDOM_BYTES}"));
    }
    let mut buf = vec![0u8; len];
    getrandom::fill(&mut buf).map_err(|e| format!("CSPRNG failed: {e}"))?;
    encode_output(&buf, encoding)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc_hash_and_hmac_vectors() {
        assert_eq!(
            hash("md5", "abc", None).unwrap(),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert_eq!(
            hash("sha1", "abc", None).unwrap(),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hash("sha-256", "abc", None).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hash("sha512", "abc", None).unwrap(),
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
        assert_eq!(
            hash("sha256", "abc", Some("base64")).unwrap(),
            "ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0="
        );
        // RFC 4231 test case 2 ("Jefe" / "what do ya want for nothing?")
        assert_eq!(
            hmac("sha256", "Jefe", "what do ya want for nothing?", None).unwrap(),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // RFC 2202 test case 2 MD5
        assert_eq!(
            hmac("md5", "Jefe", "what do ya want for nothing?", None).unwrap(),
            "750c783e6ab0b503eaa86e310a5db738"
        );
        assert!(hash("crc32", "abc", None).is_err());
        assert!(hash("sha256", "abc", Some("latin1")).is_err());
    }

    #[test]
    fn hmac_chained_key_encoding_vectors() {
        let k_date_hex = hmac_with_key_encoding(
            "sha256",
            "TC3testSecretKey",
            "2026-12-29",
            Some("hex"),
            None,
        )
        .unwrap();
        assert_eq!(
            k_date_hex,
            "8e44a3a4889f703872ea0d76a4dd9698902000f353c5badf1079bec085ef3535"
        );
        let k_date_b64 = hmac_with_key_encoding(
            "sha256",
            "TC3testSecretKey",
            "2026-12-29",
            Some("base64"),
            Some("utf8"),
        )
        .unwrap();
        assert_eq!(k_date_b64, "jkSjpIifcDhy6g12pN2WmJAgAPNTxbrfEHm+wIXvNTU=");

        let k_service_hex =
            hmac_with_key_encoding("sha256", &k_date_hex, "ocr", Some("hex"), Some("hex")).unwrap();
        assert_eq!(
            k_service_hex,
            "bceb0c3e00c07c9b881706980d4f16428bdb2ba3c2698f0d369da6e2207ba738"
        );
        let k_service_from_b64 =
            hmac_with_key_encoding("sha256", &k_date_b64, "ocr", Some("hex"), Some("base64"))
                .unwrap();
        assert_eq!(k_service_from_b64, k_service_hex);

        let k_signing = hmac_with_key_encoding(
            "sha256",
            &k_service_hex,
            "tc3_request",
            Some("hex"),
            Some("hex"),
        )
        .unwrap();
        assert_eq!(
            k_signing,
            "d7b1cf56e82a06cc70f586513ea49703b70db8b69ca2304c6d2d7dbab1136bb0"
        );
        let sig = hmac_with_key_encoding(
            "sha256",
            &k_signing,
            "string-to-sign",
            Some("hex"),
            Some("hex"),
        )
        .unwrap();
        assert_eq!(
            sig,
            "0076a30c43d2319831ac7f8e2a98bccf7e0ef121c9849fe17a892de514a3841e"
        );

        assert!(hmac_with_key_encoding("sha256", "abc", "x", None, Some("hex")).is_err());
        assert!(hmac_with_key_encoding("sha256", "zz", "x", None, Some("hex")).is_err());
        assert!(hmac_with_key_encoding("sha256", "abc", "x", None, Some("latin1")).is_err());
    }

    #[test]
    fn uuid_v4_and_random_bytes_work() {
        let u1 = uuid_v4().unwrap();
        let u2 = uuid_v4().unwrap();
        assert_eq!(u1.len(), 36);
        assert_ne!(u1, u2);
        assert_eq!(&u1[14..15], "4");
        assert!(matches!(&u1[19..20], "8" | "9" | "a" | "b"));

        let r_hex = random_bytes(16, None).unwrap();
        assert_eq!(r_hex.len(), 32);
        let r_b64 = random_bytes(16, Some("base64")).unwrap();
        assert_eq!(r_b64.len(), 24);
        assert!(random_bytes(0, None).is_err());
        assert!(random_bytes(MAX_RANDOM_BYTES + 1, None).is_err());
    }

    #[test]
    fn hash_file_streams_rfc_and_multi_chunk_vectors() {
        let root = std::env::temp_dir().join(format!("mioclip_hash_file_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let abc_path = root.join("abc.txt");
        std::fs::write(&abc_path, b"abc").unwrap();
        let abc_s = abc_path.to_string_lossy();
        assert_eq!(
            hash_file("md5", &abc_s, None).unwrap(),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert_eq!(
            hash_file("sha1", &abc_s, None).unwrap(),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hash_file("sha256", &abc_s, None).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hash_file("sha256", &abc_s, Some("base64")).unwrap(),
            "ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0="
        );
        assert_eq!(
            hash_file("sha512", &abc_s, None).unwrap(),
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );

        // Multi-chunk boundary verification (>128 KiB, non-multiple of 64 bytes)
        let big_bytes = "MioClipStream123".repeat(9000) + "tail";
        let big_path = root.join("big.bin");
        std::fs::write(&big_path, big_bytes.as_bytes()).unwrap();
        let big_s = big_path.to_string_lossy();
        assert_eq!(
            hash_file("md5", &big_s, None).unwrap(),
            hash("md5", &big_bytes, None).unwrap()
        );
        assert_eq!(
            hash_file("sha1", &big_s, None).unwrap(),
            hash("sha1", &big_bytes, None).unwrap()
        );
        assert_eq!(
            hash_file("sha256", &big_s, None).unwrap(),
            hash("sha256", &big_bytes, None).unwrap()
        );

        // Single-pass multi-algorithm with alias normalization & deduplication
        let multi = hash_file_multi(
            &["SHA-256", "md5", "sha256", "sha-1", "sha512"],
            &big_s,
            None,
        )
        .unwrap();
        assert_eq!(multi.len(), 4);
        assert_eq!(multi["md5"], hash("md5", &big_bytes, None).unwrap());
        assert_eq!(multi["sha1"], hash("sha1", &big_bytes, None).unwrap());
        assert_eq!(multi["sha256"], hash("sha256", &big_bytes, None).unwrap());
        assert_eq!(multi["sha512"], hash("sha512", &big_bytes, None).unwrap());

        let multi_b64 = hash_file_multi(&["sha256"], &abc_s, Some("base64")).unwrap();
        assert_eq!(
            multi_b64["sha256"],
            "ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0="
        );
        assert!(hash_file_multi(&[], &abc_s, None).is_err());

        // Protected secret path rejection
        let secret_dir = root.join("local").join("secret_storage");
        std::fs::create_dir_all(&secret_dir).unwrap();
        let secret_file = secret_dir.join("k.bin");
        std::fs::write(&secret_file, b"secret").unwrap();
        crate::with_extension_scope_full(
            None,
            None,
            Some(secret_dir),
            None,
            "ext.demo".into(),
            || {
                assert!(hash_file("sha256", &secret_file.to_string_lossy(), None).is_err());
            },
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
