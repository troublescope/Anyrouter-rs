//! Admin-managed gateway client keys stored in D1.
//!
//! Only the SHA-256 hash and a short display prefix are stored. The plaintext
//! key is generated with the Workers WebCrypto CSPRNG and returned once on
//! create/rotate.

use crate::error::{ApiError, Result};
use serde_json::{Value, json};

pub const MAX_KEYS: usize = 100;

/// Validate a gateway key label using the same identifier rules as provider keys.
pub fn valid_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 128
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

/// Policy names are configuration gateway-key ids (same identifier rules).
pub fn valid_policy(policy: &str) -> bool {
    valid_label(policy)
}

/// First 8 ASCII characters of a key, kept only for display.
pub fn key_prefix(key: &str) -> String {
    key.chars().take(8).collect()
}

/// Check whether a stored/logical key is currently usable.
pub fn active(enabled: bool, expires_at: Option<i64>, now: i64) -> bool {
    enabled && expires_at.is_none_or(|expires| expires > now)
}

const BASE64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Encode 32 random bytes as `ar-` plus unpadded base64url (43 chars).
pub fn encode_key(bytes: &[u8; 32]) -> String {
    let mut out = String::with_capacity(46);
    out.push_str("ar-");
    let mut i = 0;
    while i + 3 <= bytes.len() {
        let n = ((bytes[i] as u32) << 16) | ((bytes[i + 1] as u32) << 8) | bytes[i + 2] as u32;
        out.push(BASE64URL[((n >> 18) & 63) as usize] as char);
        out.push(BASE64URL[((n >> 12) & 63) as usize] as char);
        out.push(BASE64URL[((n >> 6) & 63) as usize] as char);
        out.push(BASE64URL[(n & 63) as usize] as char);
        i += 3;
    }
    let remaining = bytes.len() - i;
    if remaining == 1 {
        let n = (bytes[i] as u32) << 16;
        out.push(BASE64URL[((n >> 18) & 63) as usize] as char);
        out.push(BASE64URL[((n >> 12) & 63) as usize] as char);
    } else if remaining == 2 {
        let n = ((bytes[i] as u32) << 16) | ((bytes[i + 1] as u32) << 8);
        out.push(BASE64URL[((n >> 18) & 63) as usize] as char);
        out.push(BASE64URL[((n >> 12) & 63) as usize] as char);
        out.push(BASE64URL[((n >> 6) & 63) as usize] as char);
    }
    out
}

/// Structural check for generated gateway keys (`ar-` + 32 bytes base64url).
pub fn is_valid_key_format(key: &str) -> bool {
    key.len() == 46
        && key.starts_with("ar-")
        && key[3..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// SHA-256 (FIPS 180-4) as lowercase hex. Kept in-process so auth stays sync.
pub fn sha256_hex(input: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut data = Vec::with_capacity(input.len() + 72);
    data.extend_from_slice(input);
    data.push(0x80);
    while data.len() % 64 != 56 {
        data.push(0);
    }
    data.extend_from_slice(&((input.len() as u64).wrapping_mul(8)).to_be_bytes());
    let (blocks, _) = data.as_chunks::<64>();
    for block in blocks {
        let mut w = [0u32; 64];
        let (words, _) = block.as_chunks::<4>();
        for (i, chunk) in words.iter().enumerate() {
            w[i] = u32::from_be_bytes(*chunk);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (slot, value) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(value);
        }
    }
    let mut out = String::with_capacity(64);
    for word in h {
        use std::fmt::Write;
        let _ = write!(&mut out, "{word:08x}");
    }
    out
}

pub fn valid_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if month > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn parse_iso8601_ms(raw: &str) -> Option<i64> {
    let bytes = raw.as_bytes();
    if bytes.len() < 20 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let sep = bytes[10];
    if sep != b'T' && sep != b't' && sep != b' ' {
        return None;
    }
    if bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }
    let year: i64 = raw.get(0..4)?.parse().ok()?;
    let month: u32 = raw.get(5..7)?.parse().ok()?;
    let day: u32 = raw.get(8..10)?.parse().ok()?;
    let hour: u32 = raw.get(11..13)?.parse().ok()?;
    let minute: u32 = raw.get(14..16)?.parse().ok()?;
    let second: u32 = raw.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let mut idx = 19;
    let mut millis = 0i64;
    if bytes.get(idx) == Some(&b'.') {
        idx += 1;
        let start = idx;
        while idx < bytes.len() && bytes[idx].is_ascii_digit() {
            idx += 1;
        }
        let frac = &raw[start..idx];
        if frac.is_empty() || frac.len() > 9 {
            return None;
        }
        let mut scaled = frac.as_bytes().to_vec();
        scaled.truncate(3);
        while scaled.len() < 3 {
            scaled.push(b'0');
        }
        millis = std::str::from_utf8(&scaled).ok()?.parse().ok()?;
    }
    let mut offset_seconds = 0i64;
    match bytes.get(idx)? {
        b'Z' | b'z' => {
            idx += 1;
        }
        b'+' | b'-' => {
            let sign = if bytes[idx] == b'-' { -1 } else { 1 };
            idx += 1;
            let rest = raw.get(idx..)?;
            let (h, m) = if rest.len() == 5 && rest.as_bytes()[2] == b':' {
                (
                    rest.get(0..2)?.parse::<u32>().ok()?,
                    rest.get(3..5)?.parse::<u32>().ok()?,
                )
            } else if rest.len() == 4 {
                (
                    rest.get(0..2)?.parse::<u32>().ok()?,
                    rest.get(2..4)?.parse::<u32>().ok()?,
                )
            } else {
                return None;
            };
            if h > 23 || m > 59 {
                return None;
            }
            offset_seconds = sign * (i64::from(h) * 3600 + i64::from(m) * 60);
            idx += rest.len();
        }
        _ => return None,
    }
    if idx != bytes.len() {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let seconds =
        days * 86_400 + i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second)
            - offset_seconds;
    Some(seconds * 1000 + millis)
}

/// Parse `expires_at` from null, epoch seconds/milliseconds, or ISO-8601.
pub fn parse_expires_at(value: &Value) -> Result<Option<i64>> {
    match value {
        Value::Null => Ok(None),
        Value::Number(number) => {
            let raw = number
                .as_i64()
                .filter(|n| *n >= 0)
                .ok_or_else(|| ApiError::new(400, "Invalid expires_at"))?;
            let ms = if raw < 10_000_000_000 {
                raw.saturating_mul(1000)
            } else {
                raw
            };
            Ok(Some(ms))
        }
        Value::String(text) => {
            let text = text.trim();
            if text.is_empty() {
                return Err(ApiError::new(400, "Invalid expires_at"));
            }
            if let Ok(raw) = text.parse::<i64>() {
                return parse_expires_at(&json!(raw));
            }
            parse_iso8601_ms(text)
                .map(Some)
                .ok_or_else(|| ApiError::new(400, "Invalid expires_at"))
        }
        _ => Err(ApiError::new(400, "Invalid expires_at")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_generation_format_and_entropy_length() {
        let key = encode_key(&[0u8; 32]);
        assert!(key.starts_with("ar-"));
        assert_eq!(key.len(), 46);
        assert!(is_valid_key_format(&key));
        let other = encode_key(&[255u8; 32]);
        assert_eq!(other.len(), 46);
        assert_ne!(key, other);
        assert!(is_valid_key_format(&other));
        assert_eq!(key_prefix(&key).len(), 8);
        assert_eq!(key_prefix(&key), &key[..8]);
        assert!(!is_valid_key_format("ar-short"));
        assert!(!is_valid_key_format(&format!("xx-{}", "A".repeat(43))));
        assert!(!is_valid_key_format(&format!("ar-{}", "A".repeat(42))));
    }

    #[test]
    fn hashing_is_sha256_and_deterministic() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let key = encode_key(&[7u8; 32]);
        assert_eq!(sha256_hex(key.as_bytes()), sha256_hex(key.as_bytes()));
        assert_eq!(sha256_hex(key.as_bytes()).len(), 64);
        assert!(valid_hash(&sha256_hex(key.as_bytes())));
    }

    #[test]
    fn prefix_is_bounded_to_eight_characters() {
        assert_eq!(key_prefix("ar-abcdefghijkl"), "ar-abcde");
        assert_eq!(key_prefix("short"), "short");
        assert_eq!(key_prefix(""), "");
    }

    #[test]
    fn enabled_and_expiry_checks() {
        assert!(active(true, None, 1_000));
        assert!(!active(false, None, 1_000));
        assert!(active(true, Some(1_001), 1_000));
        assert!(!active(true, Some(1_000), 1_000));
        assert!(!active(true, Some(999), 1_000));
        assert!(!active(false, Some(9_999), 1_000));
    }

    #[test]
    fn expiry_parsing_and_validation() {
        assert_eq!(parse_expires_at(&Value::Null).unwrap(), None);
        assert_eq!(
            parse_expires_at(&json!(1_700_000_000)).unwrap(),
            Some(1_700_000_000_000)
        );
        assert_eq!(
            parse_expires_at(&json!(1_700_000_000_123i64)).unwrap(),
            Some(1_700_000_000_123)
        );
        assert_eq!(
            parse_expires_at(&json!("2030-01-01T00:00:00Z")).unwrap(),
            Some(1_893_456_000_000)
        );
        assert_eq!(
            parse_expires_at(&json!("2030-01-01T02:00:00+02:00")).unwrap(),
            Some(1_893_456_000_000)
        );
        assert!(parse_expires_at(&json!(-1)).is_err());
        assert!(parse_expires_at(&json!("not a date")).is_err());
        assert!(parse_expires_at(&json!(true)).is_err());
    }

    #[test]
    fn label_and_policy_validation() {
        assert!(valid_label("client-1_a.b"));
        assert!(valid_policy("main"));
        assert!(!valid_label(""));
        assert!(!valid_label("has space"));
        assert!(!valid_label(&"a".repeat(129)));
        assert!(!valid_policy("../bad"));
    }
}

#[cfg(target_arch = "wasm32")]
mod store {
    use super::*;
    use crate::config::{Config, GatewayKey};
    use serde::Deserialize;
    use std::{cell::RefCell, collections::HashMap};
    use wasm_bindgen::prelude::*;
    use worker::Env;

    const TTL: u64 = 45_000;
    const NEGATIVE_TTL: u64 = 15_000;
    const POSITIVE_MAX: usize = 256;
    const NEGATIVE_MAX: usize = 256;
    const DB_BINDING: &str = "DB";

    #[wasm_bindgen(inline_js = r#"
export function gatewayKeyRandomBytes() {
  const bytes = crypto.getRandomValues(new Uint8Array(32));
  return Array.from(bytes);
}
export async function gatewaySha256Hex(value) {
  const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(value));
  return Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, '0')).join('');
}
"#)]
    extern "C" {
        #[wasm_bindgen(catch, js_name = gatewayKeyRandomBytes)]
        fn random_bytes() -> std::result::Result<JsValue, JsValue>;
        #[wasm_bindgen(catch, js_name = gatewaySha256Hex)]
        async fn js_sha256_hex(value: &str) -> std::result::Result<JsValue, JsValue>;
    }

    async fn hash_key(value: &str) -> Result<String> {
        let hash = js_sha256_hex(value)
            .await
            .map_err(failure)?
            .as_string()
            .ok_or_else(|| failure(()))?;
        if !valid_hash(&hash) {
            return Err(failure(()));
        }
        Ok(hash)
    }

    fn failure<T>(_: T) -> ApiError {
        ApiError::new(503, "Gateway key storage unavailable")
    }
    fn now() -> i64 {
        worker::Date::now().as_millis() as i64
    }

    #[derive(Clone, Deserialize)]
    struct KeyRecord {
        id: i64,
        label: String,
        key_hash: String,
        prefix: String,
        policy: String,
        enabled: i64,
        expires_at: Option<i64>,
        created_at: i64,
        updated_at: i64,
    }

    impl KeyRecord {
        fn enabled(&self) -> bool {
            self.enabled != 0
        }
        fn valid(&self) -> bool {
            self.id > 0
                && valid_label(&self.label)
                && valid_hash(&self.key_hash)
                && self.prefix.len() == 8
                && self.prefix.starts_with("ar-")
                && valid_policy(&self.policy)
                && (self.enabled == 0 || self.enabled == 1)
        }
    }

    #[derive(Clone)]
    struct Positive {
        expires: u64,
        record: KeyRecord,
    }

    thread_local! {
        static POSITIVE: RefCell<HashMap<String, Positive>> = RefCell::new(HashMap::new());
        static NEGATIVE: RefCell<HashMap<String, u64>> = RefCell::new(HashMap::new());
        static GENERATION: RefCell<u64> = const { RefCell::new(0) };
    }

    fn purge_hash(hash: &str) {
        POSITIVE.with(|c| {
            c.borrow_mut().remove(hash);
        });
        NEGATIVE.with(|c| {
            c.borrow_mut().remove(hash);
        });
    }
    fn bump_generation() -> u64 {
        GENERATION.with(|g| {
            let next = g.borrow().wrapping_add(1);
            *g.borrow_mut() = next;
            next
        })
    }
    fn invalidate(hash: &str) {
        bump_generation();
        purge_hash(hash);
    }

    const COLUMNS: &str =
        "id, label, key_hash, prefix, policy, enabled, expires_at, created_at, updated_at";

    async fn select_by_hash(env: &Env, hash: &str) -> Result<Option<KeyRecord>> {
        let db = env.d1(DB_BINDING).map_err(failure)?;
        let stmt = db
            .prepare(format!(
                "SELECT {COLUMNS} FROM gateway_keys WHERE key_hash = ?1 LIMIT 1"
            ))
            .bind(&[JsValue::from_str(hash)])
            .map_err(failure)?;
        let rows: Vec<KeyRecord> = stmt
            .all()
            .await
            .map_err(failure)?
            .results()
            .map_err(failure)?;
        let Some(record) = rows.into_iter().next() else {
            return Ok(None);
        };
        if !record.valid() {
            return Err(failure(()));
        }
        Ok(Some(record))
    }

    async fn select_by_id(env: &Env, id: i64) -> Result<Option<KeyRecord>> {
        let db = env.d1(DB_BINDING).map_err(failure)?;
        let stmt = db
            .prepare(format!(
                "SELECT {COLUMNS} FROM gateway_keys WHERE id = ?1 LIMIT 1"
            ))
            .bind(&[JsValue::from_f64(id as f64)])
            .map_err(failure)?;
        let rows: Vec<KeyRecord> = stmt
            .all()
            .await
            .map_err(failure)?
            .results()
            .map_err(failure)?;
        let Some(record) = rows.into_iter().next() else {
            return Ok(None);
        };
        if !record.valid() {
            return Err(failure(()));
        }
        Ok(Some(record))
    }

    async fn select_list(env: &Env) -> Result<Vec<KeyRecord>> {
        let db = env.d1(DB_BINDING).map_err(failure)?;
        let stmt = db.prepare(format!(
            "SELECT {COLUMNS} FROM gateway_keys ORDER BY id LIMIT 101"
        ));
        let rows: Vec<KeyRecord> = stmt
            .all()
            .await
            .map_err(failure)?
            .results()
            .map_err(failure)?;
        if rows.len() > MAX_KEYS || rows.iter().any(|row| !row.valid()) {
            return Err(failure(()));
        }
        Ok(rows)
    }

    fn public(record: &KeyRecord) -> Value {
        json!({
            "id": record.id,
            "label": record.label,
            "prefix": record.prefix,
            "policy": record.policy,
            "enabled": record.enabled(),
            "expires_at": record.expires_at,
            "created_at": record.created_at,
        })
    }

    fn generate_key() -> Result<String> {
        let value = random_bytes().map_err(failure)?;
        let array = js_sys::Array::from(&value);
        if array.length() != 32 {
            return Err(failure(()));
        }
        let mut bytes = [0u8; 32];
        for (index, slot) in bytes.iter_mut().enumerate() {
            let number = array
                .get(index as u32)
                .as_f64()
                .filter(|n| (0.0..=255.0).contains(n) && n.fract() == 0.0)
                .ok_or_else(|| failure(()))?;
            *slot = number as u8;
        }
        Ok(encode_key(&bytes))
    }

    fn policy_exists(config: &Config, policy: &str) -> bool {
        config.gateway_keys.iter().any(|key| key.id == policy)
    }

    /// Resolve a supplied bearer key against D1, applying the linked config policy.
    pub(crate) async fn authenticate(
        env: &Env,
        supplied: &str,
        config: &Config,
    ) -> Result<Option<GatewayKey>> {
        let hash = hash_key(supplied).await?;
        let now_ms = now();
        let now_u64 = now_ms as u64;
        if let Some(record) = POSITIVE.with(|cache| {
            cache
                .borrow()
                .get(&hash)
                .filter(|entry| entry.expires > now_u64)
                .map(|entry| entry.record.clone())
        }) {
            return Ok(apply_policy(&record, config, now_ms));
        }
        if NEGATIVE.with(|cache| {
            cache
                .borrow()
                .get(&hash)
                .is_some_and(|expires| *expires > now_u64)
        }) {
            return Ok(None);
        }
        let generation = GENERATION.with(|g| *g.borrow());
        let record = select_by_hash(env, &hash).await?;
        if GENERATION.with(|g| *g.borrow()) == generation {
            match &record {
                Some(record) => {
                    POSITIVE.with(|cache| {
                        let mut cache = cache.borrow_mut();
                        cache.retain(|_, entry| entry.expires > now_u64);
                        if cache.len() >= POSITIVE_MAX {
                            cache.clear();
                        }
                        cache.insert(
                            hash.clone(),
                            Positive {
                                expires: now_u64 + TTL,
                                record: record.clone(),
                            },
                        );
                    });
                    NEGATIVE.with(|cache| {
                        cache.borrow_mut().remove(&hash);
                    });
                }
                None => {
                    NEGATIVE.with(|cache| {
                        let mut cache = cache.borrow_mut();
                        cache.retain(|_, expires| *expires > now_u64);
                        if cache.len() >= NEGATIVE_MAX {
                            cache.clear();
                        }
                        cache.insert(hash.clone(), now_u64 + NEGATIVE_TTL);
                    });
                }
            }
        }
        Ok(record
            .as_ref()
            .and_then(|record| apply_policy(record, config, now_ms)))
    }

    fn apply_policy(record: &KeyRecord, config: &Config, now_ms: i64) -> Option<GatewayKey> {
        if !active(record.enabled(), record.expires_at, now_ms) {
            return None;
        }
        let policy = config
            .gateway_keys
            .iter()
            .find(|key| key.id == record.policy && key.enabled)?;
        Some(GatewayKey {
            id: format!("d1:{}", record.id),
            label: record.label.clone(),
            secret: String::new(),
            enabled: true,
            rate_limit: policy.rate_limit,
            allowed_models: policy.allowed_models.clone(),
            token_saver: policy.token_saver,
        })
    }

    pub(crate) async fn list(env: &Env) -> Result<Value> {
        let rows = select_list(env).await?;
        Ok(Value::Array(rows.iter().map(public).collect()))
    }

    pub(crate) async fn get(env: &Env, id: i64) -> Result<Value> {
        let record = select_by_id(env, id)
            .await?
            .ok_or_else(|| ApiError::new(404, "Gateway key not found"))?;
        Ok(public(&record))
    }

    pub(crate) async fn create(env: &Env, config: &Config, value: &Value) -> Result<Value> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Input {
            label: String,
            policy: String,
            #[serde(default)]
            expires_at: Option<Value>,
        }
        let input: Input = serde_json::from_value(value.clone())
            .map_err(|_| ApiError::new(400, "Invalid gateway key payload"))?;
        if !valid_label(&input.label) {
            return Err(ApiError::new(400, "Invalid gateway key label"));
        }
        if !valid_policy(&input.policy) || !policy_exists(config, &input.policy) {
            return Err(ApiError::new(400, "Unknown gateway key policy"));
        }
        let expires_at = match input.expires_at {
            Some(value) => parse_expires_at(&value)?,
            None => None,
        };
        let db = env.d1(DB_BINDING).map_err(failure)?;
        let count_stmt = db.prepare("SELECT COUNT(*) AS n FROM gateway_keys");
        #[derive(Deserialize)]
        struct Count {
            n: i64,
        }
        let count: Count = count_stmt
            .first(None)
            .await
            .map_err(failure)?
            .ok_or_else(|| failure(()))?;
        if count.n >= MAX_KEYS as i64 {
            return Err(ApiError::new(400, "Gateway key limit exceeded"));
        }
        let duplicate = db
            .prepare("SELECT id FROM gateway_keys WHERE label = ?1 LIMIT 1")
            .bind(&[JsValue::from_str(&input.label)])
            .map_err(failure)?;
        if duplicate
            .first::<Value>(None)
            .await
            .map_err(failure)?
            .is_some()
        {
            return Err(ApiError::new(409, "Gateway key label already exists"));
        }
        let key = generate_key()?;
        let hash = hash_key(&key).await?;
        let prefix = key_prefix(&key);
        let timestamp = now();
        let insert = db
            .prepare(
                "INSERT INTO gateway_keys \
                 (label, key_hash, prefix, policy, enabled, expires_at, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6, ?6)",
            )
            .bind(&[
                JsValue::from_str(&input.label),
                JsValue::from_str(&hash),
                JsValue::from_str(&prefix),
                JsValue::from_str(&input.policy),
                match expires_at {
                    Some(value) => JsValue::from_f64(value as f64),
                    None => JsValue::NULL,
                },
                JsValue::from_f64(timestamp as f64),
            ])
            .map_err(failure)?;
        insert.run().await.map_err(failure)?;
        invalidate(&hash);
        let record = select_by_hash(env, &hash)
            .await?
            .ok_or_else(|| failure(()))?;
        let mut body = public(&record);
        body["key"] = json!(key);
        Ok(body)
    }

    pub(crate) async fn patch(env: &Env, config: &Config, id: i64, value: &Value) -> Result<Value> {
        let mut record = select_by_id(env, id)
            .await?
            .ok_or_else(|| ApiError::new(404, "Gateway key not found"))?;
        let object = value
            .as_object()
            .ok_or_else(|| ApiError::new(400, "Expected object"))?;
        if object.is_empty() {
            return Err(ApiError::new(400, "No gateway key changes supplied"));
        }
        let mut enabled = record.enabled();
        let mut policy = record.policy.clone();
        let mut expires_at = record.expires_at;
        for (name, field) in object {
            match name.as_str() {
                "enabled" => {
                    enabled = field
                        .as_bool()
                        .ok_or_else(|| ApiError::new(400, "enabled must be a boolean"))?;
                }
                "policy" => {
                    let next = field
                        .as_str()
                        .filter(|s| valid_policy(s))
                        .ok_or_else(|| ApiError::new(400, "Invalid gateway key policy"))?;
                    if !policy_exists(config, next) {
                        return Err(ApiError::new(400, "Unknown gateway key policy"));
                    }
                    policy = next.to_owned();
                }
                "expires_at" => {
                    expires_at = parse_expires_at(field)?;
                }
                _ => return Err(ApiError::new(400, "Unknown gateway key field")),
            }
        }
        let db = env.d1(DB_BINDING).map_err(failure)?;
        let update = db
            .prepare(
                "UPDATE gateway_keys \
                 SET enabled = ?1, policy = ?2, expires_at = ?3, updated_at = ?4 \
                 WHERE id = ?5",
            )
            .bind(&[
                JsValue::from_f64(if enabled { 1.0 } else { 0.0 }),
                JsValue::from_str(&policy),
                match expires_at {
                    Some(value) => JsValue::from_f64(value as f64),
                    None => JsValue::NULL,
                },
                JsValue::from_f64(now() as f64),
                JsValue::from_f64(id as f64),
            ])
            .map_err(failure)?;
        update.run().await.map_err(failure)?;
        invalidate(&record.key_hash);
        record.policy = policy;
        record.enabled = if enabled { 1 } else { 0 };
        record.expires_at = expires_at;
        record.updated_at = now();
        Ok(public(&record))
    }

    pub(crate) async fn delete(env: &Env, id: i64) -> Result<Value> {
        let record = select_by_id(env, id)
            .await?
            .ok_or_else(|| ApiError::new(404, "Gateway key not found"))?;
        let db = env.d1(DB_BINDING).map_err(failure)?;
        let stmt = db
            .prepare("DELETE FROM gateway_keys WHERE id = ?1")
            .bind(&[JsValue::from_f64(id as f64)])
            .map_err(failure)?;
        stmt.run().await.map_err(failure)?;
        invalidate(&record.key_hash);
        Ok(json!({"ok":true}))
    }

    pub(crate) async fn bulk_delete(env: &Env, value: &Value) -> Result<Value> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Input {
            ids: Vec<i64>,
        }
        let input: Input = serde_json::from_value(value.clone())
            .map_err(|_| ApiError::new(400, "Invalid gateway key ids"))?;
        if input.ids.is_empty() || input.ids.len() > MAX_KEYS {
            return Err(ApiError::new(400, "Invalid gateway key ids"));
        }
        let mut ids = input.ids;
        if ids.iter().any(|id| *id <= 0) {
            return Err(ApiError::new(400, "Invalid gateway key ids"));
        }
        ids.sort_unstable();
        ids.dedup();
        let list = ids
            .iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let db = env.d1(DB_BINDING).map_err(failure)?;
        #[derive(Deserialize)]
        struct HashRow {
            key_hash: String,
        }
        let rows: Vec<HashRow> = db
            .prepare(format!(
                "SELECT key_hash FROM gateway_keys WHERE id IN ({list})"
            ))
            .all()
            .await
            .map_err(failure)?
            .results()
            .map_err(failure)?;
        if rows.iter().any(|row| !valid_hash(&row.key_hash)) {
            return Err(failure(()));
        }
        let stmt = db
            .prepare(format!("DELETE FROM gateway_keys WHERE id IN ({list})"))
            .bind(&[])
            .map_err(failure)?;
        stmt.run().await.map_err(failure)?;
        bump_generation();
        for row in &rows {
            purge_hash(&row.key_hash);
        }
        Ok(json!({"ok":true,"deleted":rows.len()}))
    }

    pub(crate) async fn rotate(env: &Env, id: i64) -> Result<Value> {
        let mut record = select_by_id(env, id)
            .await?
            .ok_or_else(|| ApiError::new(404, "Gateway key not found"))?;
        let key = generate_key()?;
        let hash = hash_key(&key).await?;
        let prefix = key_prefix(&key);
        let db = env.d1(DB_BINDING).map_err(failure)?;
        let stmt = db
            .prepare(
                "UPDATE gateway_keys SET key_hash = ?1, prefix = ?2, updated_at = ?3 WHERE id = ?4",
            )
            .bind(&[
                JsValue::from_str(&hash),
                JsValue::from_str(&prefix),
                JsValue::from_f64(now() as f64),
                JsValue::from_f64(id as f64),
            ])
            .map_err(failure)?;
        stmt.run().await.map_err(failure)?;
        let old_hash = record.key_hash;
        bump_generation();
        purge_hash(&old_hash);
        purge_hash(&hash);
        record.key_hash = hash;
        record.prefix = prefix;
        let mut body = public(&record);
        body["key"] = json!(key);
        Ok(body)
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) use store::{authenticate, bulk_delete, create, delete, get, list, patch, rotate};
