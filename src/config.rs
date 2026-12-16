use crate::error::{ApiError, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_CONFIG: usize = 1_048_576;

pub fn yes() -> bool {
    true
}
fn rpm() -> u32 {
    60
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    pub context: Option<u64>,
    pub vision: Option<bool>,
    pub tools: Option<bool>,
    #[serde(rename = "imageGen")]
    pub image_gen: Option<bool>,
    pub embeddings: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub id: String,
    #[serde(default)]
    pub capabilities: Capabilities,
    #[serde(default)]
    pub free: Option<bool>,
    #[serde(default = "yes")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderType {
    OpenaiCompat,
    OpenaiResponses,
    Anthropic,
    Gemini,
    Antigravity,
    CustomOpenai,
    CustomClaude,
    Xingchi,
    Jarvis,
    Agentrouter,
    Freepi,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderKey {
    pub id: String,
    pub secret: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OAuth {
    pub token_url: String,
    pub client_id_secret: String,
    pub client_secret_secret: Option<String>,
    pub refresh_token_secret: String,
    pub project: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provider {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: ProviderType,
    pub base_url: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub custom_headers: BTreeMap<String, String>,
    #[serde(default)]
    pub keys: Vec<ProviderKey>,
    #[serde(default)]
    pub models: Vec<Model>,
    #[serde(default)]
    pub oauth: Option<OAuth>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GatewayKey {
    pub id: String,
    pub label: String,
    pub secret: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default = "rpm")]
    pub rate_limit: u32,
    #[serde(default)]
    pub allowed_models: Vec<String>,
    #[serde(default = "yes")]
    pub token_saver: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComboStrategy {
    #[default]
    Ordered,
    RoundRobin,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub config_version: u64,
    #[serde(default)]
    pub providers: Vec<Provider>,
    #[serde(default)]
    pub aliases: BTreeMap<String, String>,
    #[serde(default)]
    pub combos: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub combo_strategies: BTreeMap<String, ComboStrategy>,
    #[serde(default)]
    pub gateway_keys: Vec<GatewayKey>,
}

fn identifier(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
}
fn secret_name(s: &str) -> bool {
    identifier(s) && !s.contains(['.', '-'])
}
pub fn https_url(s: &str) -> bool {
    if s.len() > 2048
        || s.chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return false;
    }
    let Ok(url) = url::Url::parse(s) else {
        return false;
    };
    url.scheme() == "https"
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_urls_are_parsed_before_use() {
        for valid in [
            "https://api.example.com/v1",
            "https://example.com:8443/token",
            "https://[2001:db8::1]/v1",
        ] {
            assert!(https_url(valid), "{valid}");
        }
        for invalid in [
            "http://example.com/v1",
            "https://",
            "https://example.com:bad/v1",
            "https://[invalid]/v1",
            "https://user:password@example.com/v1",
            "https://example.com/v1?key=value",
            "https://example.com/#fragment",
            "https://example.com/white space",
            "https://example.com/\\path",
            "https://example.com/\tpath",
        ] {
            assert!(!https_url(invalid), "{invalid}");
        }
        let mut config: Config =
            serde_json::from_str(include_str!("../examples/config.json")).unwrap();
        config.validate().unwrap();
        config.providers[0].base_url = "https://example.com:bad/v1".into();
        assert!(config.validate().is_err());
        config.providers[0].base_url = "https://example.com/v1".into();
        for header in [
            "upgrade",
            "proxy-authorization",
            "keep-alive",
            "te",
            "trailer",
            "x-anyrouter-hop",
        ] {
            config.providers[0].custom_headers.clear();
            config.providers[0]
                .custom_headers
                .insert(header.into(), "bad".into());
            assert!(config.validate().is_err(), "{header}");
        }
    }
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        let bad = |s| ApiError::new(400, s);
        if self.providers.len() > 64
            || self.gateway_keys.len() > 256
            || self.aliases.len() + self.combos.len() > 512
        {
            return Err(bad("Configuration limit exceeded"));
        }
        let mut ids = BTreeSet::new();
        for p in &self.providers {
            if !identifier(&p.id)
                || !ids.insert(&p.id)
                || !https_url(&p.base_url)
                || p.models.len() > 2048
                || p.keys.len() > 32
            {
                return Err(bad("Invalid provider id, URL, model count or key count"));
            }
            let mut models = BTreeSet::new();
            for m in &p.models {
                if m.id.is_empty()
                    || m.id.len() > 256
                    || !models.insert(&m.id)
                    || m.id.contains(['\r', '\n', '?', '#'])
                    || m.capabilities.context == Some(0)
                {
                    return Err(bad("Invalid or duplicate model"));
                }
            }
            let mut keys = BTreeSet::new();
            for k in &p.keys {
                if !identifier(&k.id) || !keys.insert(&k.id) || !secret_name(&k.secret) {
                    return Err(bad(
                        "Keys require unique ids and Worker secret binding names",
                    ));
                }
            }
            for (name, value) in &p.custom_headers {
                if name.is_empty()
                    || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    || value.contains(['\r', '\n'])
                    || [
                        "host",
                        "content-length",
                        "connection",
                        "transfer-encoding",
                        "keep-alive",
                        "proxy-authenticate",
                        "proxy-authorization",
                        "te",
                        "trailer",
                        "upgrade",
                        "x-anyrouter-hop",
                        "cookie",
                        "authorization",
                        "x-api-key",
                        "x-goog-api-key",
                    ]
                    .contains(&name.to_ascii_lowercase().as_str())
                {
                    return Err(bad(
                        "Invalid or reserved custom header; credentials must use Worker secrets",
                    ));
                }
                if let Some(binding) = value.strip_prefix("secret:") {
                    if !secret_name(binding) {
                        return Err(bad("Invalid header secret binding"));
                    }
                }
            }
            if p.kind == ProviderType::Antigravity && p.oauth.is_none() {
                return Err(bad("Antigravity requires OAuth configuration"));
            }
            if let Some(o) = &p.oauth {
                if !https_url(&o.token_url)
                    || !secret_name(&o.client_id_secret)
                    || !secret_name(&o.refresh_token_secret)
                    || o.client_secret_secret
                        .as_ref()
                        .is_some_and(|s| !secret_name(s))
                    || o.project.is_empty()
                {
                    return Err(bad("Invalid OAuth configuration"));
                }
            }
        }
        let mut gateway_ids = BTreeSet::new();
        for k in &self.gateway_keys {
            if !identifier(&k.id)
                || !gateway_ids.insert(&k.id)
                || !secret_name(&k.secret)
                || k.rate_limit == 0
                || k.label.len() > 256
            {
                return Err(bad("Invalid gateway key"));
            }
            for m in &k.allowed_models {
                self.resolve(m)?;
            }
        }
        for (a, target) in &self.aliases {
            if !identifier(a) || self.combos.contains_key(a) {
                return Err(bad("Invalid or ambiguous alias"));
            }
            self.resolve(target)?;
            self.resolve(a)?;
        }
        for (name, models) in &self.combos {
            if !identifier(name) || models.is_empty() || models.len() > 8 {
                return Err(bad("Combos require 1-8 models"));
            }
            self.resolve(name)?;
        }
        for name in self.combo_strategies.keys() {
            if !self.combos.contains_key(name) {
                return Err(bad("Combo strategy requires an existing combo"));
            }
        }
        Ok(())
    }

    pub fn combo_strategy<'a>(&'a self, model: &'a str) -> Option<(&'a str, ComboStrategy)> {
        let name = if self.combos.contains_key(model) {
            Some(model)
        } else {
            self.aliases
                .get(model)
                .filter(|target| self.combos.contains_key(target.as_str()))
                .map(|target| target.as_str())
        }?;
        Some((
            name,
            self.combo_strategies.get(name).copied().unwrap_or_default(),
        ))
    }

    pub fn resolve<'a>(&'a self, name: &str) -> Result<Vec<(&'a Provider, &'a Model)>> {
        fn walk<'a>(
            c: &'a Config,
            name: &str,
            stack: &mut Vec<String>,
            out: &mut Vec<(&'a Provider, &'a Model)>,
            visits: &mut usize,
        ) -> Result<()> {
            *visits += 1;
            if *visits > 256 {
                return Err(ApiError::new(
                    400,
                    "Alias/combo expansion exceeds 256 references",
                ));
            }
            if stack.len() >= 8 || stack.iter().any(|n| n == name) {
                return Err(ApiError::new(400, "Alias/combo cycle or nesting exceeds 8"));
            }
            stack.push(name.into());
            if let Some(target) = c.aliases.get(name) {
                walk(c, target, stack, out, visits)?;
            } else if let Some(list) = c.combos.get(name) {
                for n in list {
                    walk(c, n, stack, out, visits)?;
                }
            } else {
                let (pid, mid) = name
                    .split_once('/')
                    .ok_or_else(|| ApiError::new(404, "Unknown model"))?;
                let p = c
                    .providers
                    .iter()
                    .find(|p| p.id == pid)
                    .ok_or_else(|| ApiError::new(404, "Unknown provider"))?;
                let m = p
                    .models
                    .iter()
                    .find(|m| m.id == mid)
                    .ok_or_else(|| ApiError::new(404, "Unknown model"))?;
                if !out
                    .iter()
                    .any(|(old_p, old_m)| old_p.id == p.id && old_m.id == m.id)
                {
                    out.push((p, m));
                }
                if out.len() > 8 {
                    return Err(ApiError::new(400, "Maximum 8 fallback targets"));
                }
            }
            stack.pop();
            Ok(())
        }
        let mut out = Vec::new();
        walk(self, name, &mut Vec::new(), &mut out, &mut 0)?;
        Ok(out)
    }
}

#[cfg(target_arch = "wasm32")]
pub mod store {
    use super::*;
    use std::{cell::RefCell, rc::Rc};
    thread_local! { static CACHE: RefCell<Option<(f64, Rc<Config>)>> = const { RefCell::new(None) }; }
    pub async fn load(env: &worker::Env) -> worker::Result<Rc<Config>> {
        let now = worker::Date::now().as_millis() as f64;
        if let Some(c) = CACHE.with(|c| {
            c.borrow()
                .as_ref()
                .filter(|(t, _)| now - t < 45_000.0)
                .map(|(_, c)| Rc::clone(c))
        }) {
            return Ok(c);
        }
        let stream = env.kv("CONFIG")?.get("config").stream().await?;
        let c: Config = if let Some(stream) = stream {
            let mut response = worker::Response::from_body(worker::ResponseBody::Stream(stream))?;
            let value = crate::runtime::response_json(&mut response, MAX_CONFIG)
                .await
                .map_err(|_| worker::Error::RustError("Invalid stored configuration".into()))?;
            serde_json::from_value(value)
                .map_err(|_| worker::Error::RustError("Invalid stored configuration".into()))?
        } else {
            Config::default()
        };
        c.validate()
            .map_err(|_| worker::Error::RustError("Invalid stored configuration".into()))?;
        let c = Rc::new(c);
        let c = CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            if let Some((_, newer)) = cache.as_ref()
                && newer.config_version > c.config_version
            {
                return Rc::clone(newer);
            }
            *cache = Some((now, Rc::clone(&c)));
            c
        });
        Ok(c)
    }
    pub async fn save(env: &worker::Env, mut c: Config, previous: u64) -> worker::Result<()> {
        c.config_version = previous
            .saturating_add(1)
            .max(worker::Date::now().as_millis());
        let serialized = serde_json::to_string(&c)?;
        if serialized.len() > MAX_CONFIG {
            return Err(worker::Error::RustError(
                "Configuration exceeds limit".into(),
            ));
        }
        env.kv("CONFIG")?
            .put("config", serialized)?
            .execute()
            .await?;
        CACHE.with(|cache| {
            *cache.borrow_mut() = Some((worker::Date::now().as_millis() as f64, Rc::new(c)))
        });
        Ok(())
    }
}
