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

fn md5_digest(data: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let mut a0: u32 = 0x67452301;
    let mut b0: u32 = 0xefcdab89;
    let mut c0: u32 = 0x98badcfe;
    let mut d0: u32 = 0x10325476;

    for chunk in msg.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (i, w) in m.iter_mut().enumerate() {
            let o = i * 4;
            *w = u32::from_le_bytes([chunk[o], chunk[o + 1], chunk[o + 2], chunk[o + 3]]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a0.to_le_bytes());
    out[4..8].copy_from_slice(&b0.to_le_bytes());
    out[8..12].copy_from_slice(&c0.to_le_bytes());
    out[12..16].copy_from_slice(&d0.to_le_bytes());
    out
}

fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    let mut h0: u32 = 0x67452301;
    let mut h1: u32 = 0xefcdab89;
    let mut h2: u32 = 0x98badcfe;
    let mut h3: u32 = 0x10325476;
    let mut h4: u32 = 0xc3d2e1f0;

    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for (i, slot) in w.iter_mut().enumerate().take(16) {
            let o = i * 4;
            *slot = u32::from_be_bytes([chunk[o], chunk[o + 1], chunk[o + 2], chunk[o + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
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
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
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
}
