use crate::{
    config::{Provider, ProviderKey, ProviderType},
    error::{ApiError, Result},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use wasm_bindgen::prelude::*;
use worker::Env;

const MAX_VALUE: usize = 4096;
const TTL: u64 = 45_000;
const DB_BINDING: &str = "DB";

#[wasm_bindgen(inline_js = r#"
async function key(secret) {
  if (!/^[A-Za-z0-9+/]{43}=$/.test(secret)) throw new Error('invalid encryption key');
  const raw = Uint8Array.from(atob(secret), c => c.charCodeAt(0));
  if (raw.length !== 32) throw new Error('invalid encryption key');
  return crypto.subtle.importKey('raw', raw, 'AES-GCM', false, ['encrypt', 'decrypt']);
}
export async function encryptProviderKey(secret, value, aad) {
  const k = await key(secret);
  const nonce = crypto.getRandomValues(new Uint8Array(12));
  const ciphertext = new Uint8Array(await crypto.subtle.encrypt({name:'AES-GCM', iv:nonce, additionalData:new TextEncoder().encode(aad), tagLength:128}, k, new TextEncoder().encode(value)));
  const encode = v => btoa(String.fromCharCode(...v));
  return JSON.stringify({nonce:encode(nonce), ciphertext:encode(ciphertext)});
}
export async function decryptProviderKey(secret, nonce, ciphertext, aad) {
  const decode = v => Uint8Array.from(atob(v), c => c.charCodeAt(0));
  const iv = decode(nonce);
  if (iv.length !== 12) throw new Error('invalid nonce');
  const data = await crypto.subtle.decrypt({name:'AES-GCM', iv, additionalData:new TextEncoder().encode(aad), tagLength:128}, await key(secret), decode(ciphertext));
  return new TextDecoder('utf-8', {fatal:true}).decode(data);
}
"#)]
extern "C" {
    #[wasm_bindgen(catch, js_name = encryptProviderKey)]
    async fn encrypt(secret: &str, value: &str, aad: &str)
    -> std::result::Result<JsValue, JsValue>;
    #[wasm_bindgen(catch, js_name = decryptProviderKey)]
    async fn decrypt(
        secret: &str,
        nonce: &str,
        ciphertext: &str,
        aad: &str,
    ) -> std::result::Result<JsValue, JsValue>;
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredKey {
    label: String,
    enabled: bool,
    masked: String,
    nonce: String,
    ciphertext: String,
}

struct CachedKeys {
    expires: u64,
    stored: Vec<StoredKey>,
    values: HashMap<String, String>,
}

thread_local! {
    static CACHE: RefCell<HashMap<String, Rc<CachedKeys>>> = RefCell::new(HashMap::new());
    static GENERATION: RefCell<u64> = const { RefCell::new(0) };
}

fn failure<T>(_: T) -> ApiError {
    ApiError::new(503, "Provider key storage or encryption unavailable")
}
fn aad(provider: &str, label: &str) -> String {
    format!("anyrouter:provider-key:v1:{provider}:{label}")
}
fn valid_value(value: &str) -> bool {
    value.len() > 4 && value.len() <= MAX_VALUE && value.bytes().all(|b| (33..=126).contains(&b))
}
fn masked(value: &str) -> String {
    format!("********{}", &value[value.len() - 4..])
}
fn valid_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 128
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}
fn public(k: &StoredKey) -> Value {
    json!({"label":k.label,"masked":k.masked,"enabled":k.enabled})
}
#[derive(Deserialize)]
struct KeyRow {
    label: String,
    enabled: i64,
    masked: String,
    nonce: String,
    ciphertext: String,
}
async fn read(env: &Env, provider: &str) -> Result<Vec<StoredKey>> {
    let db = env.d1(DB_BINDING).map_err(failure)?;
    let stmt = db
        .prepare(
            "SELECT label, enabled, masked, nonce, ciphertext \
             FROM provider_keys WHERE provider = ?1 ORDER BY id LIMIT 33",
        )
        .bind(&[JsValue::from_str(provider)])
        .map_err(failure)?;
    let rows: Vec<KeyRow> = stmt
        .all()
        .await
        .map_err(failure)?
        .results()
        .map_err(failure)?;
    if rows.len() > 32 {
        return Err(failure(()));
    }
    let keys: Vec<StoredKey> = rows
        .into_iter()
        .map(|k| StoredKey {
            label: k.label,
            enabled: k.enabled != 0,
            masked: k.masked,
            nonce: k.nonce,
            ciphertext: k.ciphertext,
        })
        .collect();
    if keys.iter().any(|k| {
        !valid_label(&k.label)
            || k.nonce.len() != 16
            || k.ciphertext.len() > 5500
            || k.masked.len() != 12
    }) {
        return Err(failure(()));
    }
    Ok(keys)
}
async fn insert(env: &Env, provider: &str, k: &StoredKey) -> Result<()> {
    let db = env.d1(DB_BINDING).map_err(failure)?;
    let stmt = db
        .prepare(
            "INSERT INTO provider_keys \
             (provider, label, enabled, masked, nonce, ciphertext, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .bind(&[
            JsValue::from_str(provider),
            JsValue::from_str(&k.label),
            JsValue::from_f64(if k.enabled { 1.0 } else { 0.0 }),
            JsValue::from_str(&k.masked),
            JsValue::from_str(&k.nonce),
            JsValue::from_str(&k.ciphertext),
            JsValue::from_f64(worker::Date::now().as_millis() as f64),
        ])
        .map_err(failure)?;
    stmt.run().await.map_err(failure)?;
    Ok(())
}
async fn remove(env: &Env, provider: &str, label: &str) -> Result<()> {
    let db = env.d1(DB_BINDING).map_err(failure)?;
    let stmt = db
        .prepare("DELETE FROM provider_keys WHERE provider = ?1 AND label = ?2")
        .bind(&[JsValue::from_str(provider), JsValue::from_str(label)])
        .map_err(failure)?;
    stmt.run().await.map_err(failure)?;
    Ok(())
}
async fn enable(env: &Env, provider: &str, label: &str, enabled: bool) -> Result<()> {
    let db = env.d1(DB_BINDING).map_err(failure)?;
    let stmt = db
        .prepare(
            "UPDATE provider_keys SET enabled = ?1, updated_at = ?2 \
             WHERE provider = ?3 AND label = ?4",
        )
        .bind(&[
            JsValue::from_f64(if enabled { 1.0 } else { 0.0 }),
            JsValue::from_f64(worker::Date::now().as_millis() as f64),
            JsValue::from_str(provider),
            JsValue::from_str(label),
        ])
        .map_err(failure)?;
    stmt.run().await.map_err(failure)?;
    Ok(())
}
async fn load(env: &Env, provider: &str) -> Result<Rc<CachedKeys>> {
    let now = worker::Date::now().as_millis();
    if let Some(keys) = CACHE.with(|c| {
        c.borrow()
            .get(provider)
            .filter(|k| k.expires > now)
            .cloned()
    }) {
        return Ok(keys);
    }
    let generation = GENERATION.with(|g| *g.borrow());
    let stored = read(env, provider).await?;
    let mut values = HashMap::new();
    if stored.iter().any(|k| k.enabled) {
        let secret = crate::providers::transport::secret(env, "ENCRYPTION_KEY")?;
        for k in stored.iter().filter(|k| k.enabled) {
            let value = decrypt(&secret, &k.nonce, &k.ciphertext, &aad(provider, &k.label))
                .await
                .map_err(failure)?
                .as_string()
                .ok_or_else(|| failure(()))?;
            if !valid_value(&value) || masked(&value) != k.masked {
                return Err(failure(()));
            }
            values.insert(k.label.clone(), value);
        }
    }
    let keys = Rc::new(CachedKeys {
        expires: now + TTL,
        stored,
        values,
    });
    if GENERATION.with(|g| *g.borrow() == generation) {
        CACHE.with(|c| {
            let mut c = c.borrow_mut();
            c.retain(|_, k| k.expires > now);
            if c.len() >= 64 {
                c.clear();
            }
            c.insert(provider.to_owned(), Rc::clone(&keys));
        });
    }
    Ok(keys)
}

// Keep selection/cooldowns in the existing router; never put values in Config.
pub(crate) async fn effective(env: &Env, provider: &Provider) -> Result<Provider> {
    let mut p = provider.clone();
    if p.kind == ProviderType::Antigravity {
        return Ok(p);
    }
    let keys = load(env, &p.id).await?;
    if !keys.stored.is_empty() {
        let legacy: Vec<_> = p
            .keys
            .drain(..)
            .filter(|k| !keys.stored.iter().any(|s| s.label == k.id))
            .collect();
        if keys.stored.len() + legacy.len() > 32 {
            return Err(ApiError::new(503, "Provider key limit exceeded"));
        }
        p.keys = keys
            .stored
            .iter()
            .map(|k| ProviderKey {
                id: k.label.clone(),
                secret: String::new(),
                enabled: k.enabled,
            })
            .collect();
        if keys.values.is_empty() {
            p.keys.extend(legacy);
        }
    }
    Ok(p)
}
pub(crate) async fn token(env: &Env, provider: &str, key: &ProviderKey) -> Result<String> {
    let keys = load(env, provider).await?;
    if let Some(value) = keys.values.get(&key.id) {
        return Ok(value.clone());
    }
    if keys.stored.iter().any(|k| k.label == key.id) {
        return Err(ApiError::new(503, "Provider key is disabled"));
    }
    crate::providers::transport::secret(env, &key.secret)
}

pub(crate) async fn get(
    env: &Env,
    provider: &Provider,
    label: Option<&str>,
) -> Result<Option<Value>> {
    let keys = read(env, &provider.id).await?;
    if let Some(label) = label {
        return Ok(keys.iter().find(|k| k.label == label).map(public));
    }
    let mut result: Vec<_> = keys.iter().map(public).collect();
    result.extend(
        provider
            .keys
            .iter()
            .filter(|k| !keys.iter().any(|s| s.label == k.id))
            .map(crate::admin::public),
    );
    Ok(Some(json!(result)))
}

pub(crate) async fn mutate(
    env: &Env,
    p: &Provider,
    method: &str,
    label: Option<&str>,
    value: &Value,
) -> Result<Option<Value>> {
    let creating = method == "POST"
        && label.is_none()
        && (value.get("value").is_some() || value.get("label").is_some());
    let mut keys = read(env, &p.id).await?;
    let index = label.and_then(|l| keys.iter().position(|k| k.label == l));
    if !creating && index.is_none() {
        return Ok(None);
    }
    let response;
    if creating {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Input {
            label: String,
            value: String,
        }
        let input: Input = serde_json::from_value(value.clone())
            .map_err(|_| ApiError::new(400, "Invalid key payload"))?;
        if !valid_label(&input.label) || !valid_value(&input.value) {
            return Err(ApiError::new(
                400,
                "Key requires an identifier label and 5-4096 printable ASCII characters",
            ));
        }
        if p.kind == ProviderType::Antigravity {
            return Err(ApiError::new(
                400,
                "OAuth providers use Worker secret bindings",
            ));
        }
        if keys.iter().any(|k| k.label == input.label) {
            return Err(ApiError::new(409, "Key already exists"));
        }
        let count = keys.len()
            + p.keys
                .iter()
                .filter(|k| !keys.iter().any(|s| s.label == k.id))
                .count();
        if count >= 32 && !p.keys.iter().any(|k| k.id == input.label) {
            return Err(ApiError::new(400, "Provider key limit exceeded"));
        }
        let secret = crate::providers::transport::secret(env, "ENCRYPTION_KEY")?;
        let encrypted = encrypt(&secret, &input.value, &aad(&p.id, &input.label))
            .await
            .map_err(failure)?
            .as_string()
            .ok_or_else(|| failure(()))?;
        #[derive(Deserialize)]
        struct Cipher {
            nonce: String,
            ciphertext: String,
        }
        let cipher: Cipher = serde_json::from_str(&encrypted).map_err(failure)?;
        let k = StoredKey {
            label: input.label,
            enabled: true,
            masked: masked(&input.value),
            nonce: cipher.nonce,
            ciphertext: cipher.ciphertext,
        };
        response = json!({"label":k.label,"masked":k.masked});
        insert(env, &p.id, &k).await?;
    } else if let Some(i) = index {
        match method {
            "DELETE" => {
                let label = keys[i].label.clone();
                remove(env, &p.id, &label).await?;
                keys.remove(i);
                response = json!({"ok":true});
            }
            "PATCH" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Input {
                    enabled: bool,
                }
                let input: Input = serde_json::from_value(value.clone())
                    .map_err(|_| ApiError::new(400, "Expected enabled boolean"))?;
                enable(env, &p.id, &keys[i].label, input.enabled).await?;
                keys[i].enabled = input.enabled;
                response = public(&keys[i]);
            }
            _ => return Err(ApiError::new(405, "Use PATCH or DELETE on a stored key")),
        }
    } else {
        return Ok(None);
    }
    GENERATION.with(|g| {
        let next = g.borrow().wrapping_add(1);
        *g.borrow_mut() = next;
    });
    CACHE.with(|c| {
        c.borrow_mut().remove(&p.id);
    });
    Ok(Some(response))
}
