use crate::{
    auth,
    config::{Capabilities, ComboStrategy, Config, GatewayKey, Model, Provider},
    error::{ApiError, Result},
    translate::Format,
};
use std::collections::HashMap;

#[derive(Debug, Default, Clone)]
pub struct Needs {
    pub tools: bool,
    pub vision: bool,
    pub embeddings: bool,
    pub image_gen: bool,
    pub context: u64,
}
impl Needs {
    pub fn accepts(&self, c: &Capabilities) -> bool {
        (!self.tools || c.tools == Some(true))
            && (!self.vision || c.vision == Some(true))
            && (!self.embeddings || c.embeddings == Some(true))
            && (!self.image_gen || c.image_gen == Some(true))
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
    combo_rr: HashMap<String, usize>,
    endpoint_pref: HashMap<(String, String), Format>,
    freepi_sessions: HashMap<String, (String, u64)>,
    freepi_counter: u64,
}
impl State {
    pub fn healthy(&self, provider: &str, now: u64) -> bool {
        self.health.get(provider).is_none_or(|h| h.until <= now)
    }
    pub fn key<'a>(&mut self, p: &'a Provider, now: u64) -> Option<&'a crate::config::ProviderKey> {
        let h = self.health.entry(p.id.clone()).or_default();
        h.cooldown
            .retain(|id, until| *until > now && p.keys.iter().any(|k| &k.id == id));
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
                h.cooldown.retain(|_, until| *until > now);
                if h.cooldown.len() >= 32 && !h.cooldown.contains_key(k) {
                    h.cooldown.clear();
                }
                h.cooldown
                    .insert(k.into(), now + retry_after.clamp(1_000, 300_000));
            }
        } else if status >= 500 {
            h.failures = h.failures.saturating_add(1);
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
        &mut self,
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
            if p.enabled && m.enabled && self.healthy(&p.id, now) && needs.accepts(&m.capabilities)
            {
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
        if let Some((combo, ComboStrategy::RoundRobin)) = c.combo_strategy(model) {
            if out.len() > 1 {
                let counter = self.combo_rr.entry(combo.to_owned()).or_insert(0);
                let start = *counter % out.len();
                *counter = counter.wrapping_add(1);
                out.rotate_left(start);
            }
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
    pub fn learned_endpoint(&self, provider: &str, model: &str) -> Option<Format> {
        self.endpoint_pref
            .get(&(provider.to_owned(), model.to_owned()))
            .copied()
    }
    pub fn learn_endpoint(&mut self, provider: &str, model: &str, format: Format) {
        if self.endpoint_pref.len() >= 1024 {
            self.endpoint_pref.clear();
        }
        self.endpoint_pref
            .insert((provider.to_owned(), model.to_owned()), format);
    }
    pub fn freepi_session(&mut self, provider: &str, now: u64) -> String {
        if let Some((id, expiry)) = self.freepi_sessions.get(provider) {
            if *expiry > now {
                return id.clone();
            }
        }
        let counter = self.freepi_counter;
        self.freepi_counter = self.freepi_counter.wrapping_add(1);
        let id = crate::providers::freepi::uuid_from_hash(&format!("{provider}:{now}:{counter}"));
        self.freepi_sessions
            .insert(provider.to_owned(), (id.clone(), now + 86_400_000));
        id
    }
    pub fn freepi_reset(&mut self, provider: &str) {
        self.freepi_sessions.remove(provider);
    }
    pub fn prune(&mut self, c: &Config) {
        self.health
            .retain(|id, _| c.providers.iter().any(|p| &p.id == id));
        self.combo_rr.retain(|name, _| c.combos.contains_key(name));
        self.endpoint_pref
            .retain(|(pid, _), _| c.providers.iter().any(|p| &p.id == pid));
        self.freepi_sessions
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
    fn combo_round_robin_rotates_and_ordered_stays_put() {
        let provider = |id: &str, host: &str| json!({"id":id,"type":"openai_compat","base_url":format!("https://{host}/v1"),"models":[{"id":"m"}]});
        let c: Config = serde_json::from_value(json!({
            "providers":[provider("p1","a.example"),provider("p2","b.example"),provider("p3","c.example")],
            "combos":{"rr":["p1/m","p2/m","p3/m"],"plain":["p1/m","p2/m"]},
            "combo_strategies":{"rr":"round_robin"},
            "aliases":{"fast-rr":"rr"},
            "gateway_keys":[{"id":"g","label":"test","secret":"GW"}]
        }))
        .unwrap();
        c.validate().unwrap();
        let ids =
            |v: &Vec<(&Provider, &Model)>| v.iter().map(|(p, _)| p.id.clone()).collect::<Vec<_>>();
        let mut s = State::default();
        let seq: Vec<Vec<String>> = (0..4)
            .map(|_| {
                ids(&s
                    .candidates(&c, "rr", &c.gateway_keys[0], &Needs::default(), None, 0)
                    .unwrap())
            })
            .collect();
        assert_eq!(seq[0], ["p1", "p2", "p3"]);
        assert_eq!(seq[1], ["p2", "p3", "p1"]);
        assert_eq!(seq[2], ["p3", "p1", "p2"]);
        assert_eq!(seq[3], ["p1", "p2", "p3"]);
        for _ in 0..2 {
            assert_eq!(
                ids(&s
                    .candidates(&c, "plain", &c.gateway_keys[0], &Needs::default(), None, 0)
                    .unwrap())[0],
                "p1"
            );
        }
        let mut s2 = State::default();
        assert_eq!(
            ids(&s2
                .candidates(
                    &c,
                    "fast-rr",
                    &c.gateway_keys[0],
                    &Needs::default(),
                    None,
                    0
                )
                .unwrap())[0],
            "p1"
        );
        assert_eq!(
            ids(&s2
                .candidates(&c, "rr", &c.gateway_keys[0], &Needs::default(), None, 0)
                .unwrap())[0],
            "p2"
        );
        s2.success("p3", Some("sess"), 0);
        assert_eq!(
            ids(&s2
                .candidates(
                    &c,
                    "rr",
                    &c.gateway_keys[0],
                    &Needs::default(),
                    Some("sess"),
                    0
                )
                .unwrap())[0],
            "p3"
        );
        let bad: Config =
            serde_json::from_value(json!({"combo_strategies":{"nope":"round_robin"}})).unwrap();
        assert!(bad.validate().is_err());
    }
    #[test]
    fn learned_endpoint_and_freepi_session_state() {
        let mut s = State::default();
        assert_eq!(s.learned_endpoint("p", "m"), None);
        s.learn_endpoint("p", "m", Format::Responses);
        assert_eq!(s.learned_endpoint("p", "m"), Some(Format::Responses));
        s.learn_endpoint("p", "m", Format::Chat);
        assert_eq!(s.learned_endpoint("p", "m"), Some(Format::Chat));
        let first = s.freepi_session("freepi", 1000);
        assert_eq!(first.len(), 36);
        assert_eq!(s.freepi_session("freepi", 2000), first);
        s.freepi_reset("freepi");
        let second = s.freepi_session("freepi", 3000);
        assert_ne!(second, first);
        let mut expired = State::default();
        let a = expired.freepi_session("freepi", 0);
        let b = expired.freepi_session("freepi", 86_400_001);
        assert_ne!(a, b);
        let c = config();
        s.prune(&c);
        assert_eq!(s.learned_endpoint("p", "m"), Some(Format::Chat));
        assert!(s.freepi_sessions.is_empty());
    }
    #[test]
    fn needs_require_explicit_embeddings_and_image_gen() {
        let caps: Capabilities =
            serde_json::from_value(json!({"embeddings":true,"imageGen":true})).unwrap();
        assert!(
            Needs {
                embeddings: true,
                ..Needs::default()
            }
            .accepts(&caps)
        );
        assert!(
            Needs {
                image_gen: true,
                ..Needs::default()
            }
            .accepts(&caps)
        );
        let unknown = Capabilities::default();
        assert!(
            !Needs {
                embeddings: true,
                ..Needs::default()
            }
            .accepts(&unknown)
        );
        assert!(
            !Needs {
                image_gen: true,
                ..Needs::default()
            }
            .accepts(&unknown)
        );
        assert!(Needs::default().accepts(&unknown));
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
