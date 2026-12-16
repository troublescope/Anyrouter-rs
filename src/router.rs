use crate::{
    auth,
    config::{Capabilities, Config, GatewayKey, Model, Provider},
    error::{ApiError, Result},
};
use std::collections::HashMap;

#[derive(Debug, Default, Clone)]
pub struct Needs {
    pub tools: bool,
    pub vision: bool,
    pub context: u64,
}
impl Needs {
    pub fn accepts(&self, c: &Capabilities) -> bool {
        (!self.tools || c.tools == Some(true))
            && (!self.vision || c.vision == Some(true))
            && (self.context == 0 || c.context.is_none_or(|n| n >= self.context))
    }
}

#[derive(Default)]
struct Health {
    failures: u32,
    until: u64,
    rr: usize,
    cooldown: HashMap<String, u64>,
}
#[derive(Default)]
pub struct State {
    health: HashMap<String, Health>,
    sticky: HashMap<String, (String, u64)>,
}
impl State {
    pub fn healthy(&self, provider: &str, now: u64) -> bool {
        self.health.get(provider).is_none_or(|h| h.until <= now)
    }
    pub fn key<'a>(&mut self, p: &'a Provider, now: u64) -> Option<&'a crate::config::ProviderKey> {
        let h = self.health.entry(p.id.clone()).or_default();
        for _ in 0..p.keys.len() {
            let i = h.rr % p.keys.len();
            h.rr = h.rr.wrapping_add(1);
            let key = &p.keys[i];
            if key.enabled && h.cooldown.get(&key.id).is_none_or(|t| *t <= now) {
                return Some(key);
            }
        }
        None
    }
    pub fn failure(
        &mut self,
        provider: &str,
        key: Option<&str>,
        status: u16,
        now: u64,
        retry_after: u64,
    ) {
        let h = self.health.entry(provider.into()).or_default();
        if status == 429 {
            if let Some(k) = key {
                h.cooldown
                    .insert(k.into(), now + retry_after.clamp(1_000, 300_000));
            }
        } else if status >= 500 {
            h.failures += 1;
            if h.failures >= 3 {
                h.until = now + 30_000;
            }
        }
    }
    pub fn success(&mut self, provider: &str, session: Option<&str>, now: u64) {
        let h = self.health.entry(provider.into()).or_default();
        h.failures = 0;
        h.until = 0;
        if let Some(s) = session {
            if self.sticky.len() >= 1024 {
                self.sticky.retain(|_, (_, t)| *t > now);
            }
            if self.sticky.len() < 1024 {
                self.sticky
                    .insert(s.into(), (provider.into(), now + 600_000));
            }
        }
    }
    pub fn candidates<'a>(
        &self,
        c: &'a Config,
        model: &str,
        key: &GatewayKey,
        needs: &Needs,
        session: Option<&str>,
        now: u64,
    ) -> Result<Vec<(&'a Provider, &'a Model)>> {
        let all = c.resolve(model)?;
        let mut allowed = false;
        let mut out = Vec::new();
        for (p, m) in all {
            if !auth::allowed(key, model, &format!("{}/{}", p.id, m.id)) {
                continue;
            }
            allowed = true;
            if p.enabled && self.healthy(&p.id, now) && needs.accepts(&m.capabilities) {
                out.push((p, m));
            }
        }
        if !allowed {
            return Err(ApiError::new(
                403,
                "Model is not allowed for this gateway key",
            ));
        }
        if out.is_empty() {
            return Err(ApiError::new(
                503,
                "No healthy model with verified required capabilities",
            ));
        }
        if let Some((pid, expiry)) = session.and_then(|s| self.sticky.get(s)) {
            if *expiry > now {
                if let Some(i) = out.iter().position(|(p, _)| &p.id == pid) {
                    let candidate = out.remove(i);
                    out.insert(0, candidate);
                }
            }
        }
        Ok(out)
    }
    pub fn prune(&mut self, c: &Config) {
        self.health
            .retain(|id, _| c.providers.iter().any(|p| &p.id == id));
    }
}

#[derive(Default, Debug)]
pub struct Commit {
    sent: bool,
}
impl Commit {
    pub fn record(&mut self, bytes: usize) {
        self.sent |= bytes > 0;
    }
    pub fn can_fallback(&self, status: u16) -> bool {
        !self.sent && crate::error::retryable(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    pub fn config() -> Config {
        serde_json::from_value(json!({"providers":[{"id":"p","type":"openai_compat","base_url":"https://example.org/v1","keys":[{"id":"a","secret":"KEY_A"},{"id":"b","secret":"KEY_B"}],"models":[{"id":"m","capabilities":{"tools":true,"context":1000}}]}],"aliases":{"fast":"p/m"},"combos":{"fallback":["fast","p/m"]},"gateway_keys":[{"id":"g","label":"test","secret":"GW"}]})).unwrap()
    }
    #[test]
    fn routing_capabilities_round_robin_cooldown_and_breaker() {
        let c = config();
        c.validate().unwrap();
        let mut s = State::default();
        assert_eq!(c.resolve("fallback").unwrap().len(), 1);
        assert_eq!(s.key(&c.providers[0], 0).unwrap().id, "a");
        assert_eq!(s.key(&c.providers[0], 0).unwrap().id, "b");
        s.failure("p", Some("a"), 429, 0, 1000);
        assert_eq!(s.key(&c.providers[0], 1).unwrap().id, "b");
        assert!(
            s.candidates(
                &c,
                "fast",
                &c.gateway_keys[0],
                &Needs {
                    vision: true,
                    ..Needs::default()
                },
                None,
                0
            )
            .is_err()
        );
        for _ in 0..3 {
            s.failure("p", None, 502, 0, 0);
        }
        assert!(!s.healthy("p", 1));
        assert!(s.healthy("p", 30_001));
    }
    #[test]
    fn fallback_stops_after_first_byte() {
        let mut c = Commit::default();
        assert!(c.can_fallback(429));
        assert!(c.can_fallback(504));
        assert!(!c.can_fallback(400));
        c.record(0);
        assert!(c.can_fallback(502));
        c.record(1);
        assert!(!c.can_fallback(502));
    }
}
