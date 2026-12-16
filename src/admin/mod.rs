use crate::{
    config::{ComboStrategy, Config, GatewayKey, Provider, ProviderKey},
    error::{ApiError, Result},
};
use serde_json::{Value, json};

pub fn public(value: &impl serde::Serialize) -> Value {
    fn mask(v: &mut Value) {
        match v {
            Value::Object(o) => {
                if o.contains_key("secret") {
                    o.insert("masked".into(), json!("********"));
                }
                for v in o.values_mut() {
                    mask(v)
                }
            }
            Value::Array(a) => {
                for v in a {
                    mask(v)
                }
            }
            _ => {}
        }
    }
    let mut v = serde_json::to_value(value).unwrap();
    mask(&mut v);
    v
}
fn decode<T: serde::de::DeserializeOwned>(v: Value) -> Result<T> {
    serde_json::from_value(v).map_err(|_| ApiError::new(400, "Invalid admin payload"))
}

pub fn read(c: &Config, parts: &[&str]) -> Result<Value> {
    match parts {
        ["providers"] => Ok(public(&c.providers)),
        ["providers", id] => c
            .providers
            .iter()
            .find(|p| p.id == *id)
            .map(public)
            .ok_or_else(|| ApiError::new(404, "Provider not found")),
        ["providers", id, "keys"] => c
            .providers
            .iter()
            .find(|p| p.id == *id)
            .map(|p| public(&p.keys))
            .ok_or_else(|| ApiError::new(404, "Provider not found")),
        ["providers", id, "keys", kid] => c
            .providers
            .iter()
            .find(|p| p.id == *id)
            .and_then(|p| p.keys.iter().find(|k| k.id == *kid))
            .map(public)
            .ok_or_else(|| ApiError::new(404, "Key not found")),
        ["gateway-policies"] => Ok(public(&c.gateway_keys)),
        ["gateway-policies", id] => c
            .gateway_keys
            .iter()
            .find(|k| k.id == *id)
            .map(public)
            .ok_or_else(|| ApiError::new(404, "Policy not found")),
        ["gateway-keys"] => Ok(public(&c.gateway_keys)),
        ["gateway-keys", id] => c
            .gateway_keys
            .iter()
            .find(|k| k.id == *id)
            .map(public)
            .ok_or_else(|| ApiError::new(404, "Key not found")),
        ["aliases"] => Ok(json!(c.aliases)),
        ["combos"] => Ok(json!(c.combos)),
        ["combo-strategies"] => Ok(json!(c.combo_strategies)),
        ["combo-strategies", id] => c
            .combo_strategies
            .get(*id)
            .map(|v| json!(v))
            .ok_or_else(|| ApiError::new(404, "Combo strategy not found")),
        ["aliases", id] => c
            .aliases
            .get(*id)
            .map(|v| json!(v))
            .ok_or_else(|| ApiError::new(404, "Alias not found")),
        ["combos", id] => c
            .combos
            .get(*id)
            .map(|v| json!(v))
            .ok_or_else(|| ApiError::new(404, "Combo not found")),
        ["export"] => Ok(json!(c)),
        _ => Err(ApiError::new(404, "Admin route not found")),
    }
}

pub fn mutate(current: &Config, method: &str, parts: &[&str], value: Value) -> Result<Config> {
    let mut c = current.clone();
    let deleting = method == "DELETE";
    if !["POST", "PUT", "PATCH", "DELETE"].contains(&method) {
        return Err(ApiError::new(405, "Method not allowed"));
    }
    fn update<T: serde::Serialize + serde::de::DeserializeOwned>(
        items: &mut Vec<T>,
        id: Option<&str>,
        method: &str,
        value: Value,
        id_of: impl Fn(&T) -> &str,
    ) -> Result<()> {
        let found = id.and_then(|id| items.iter().position(|v| id_of(v) == id));
        if method == "DELETE" {
            let i = found.ok_or_else(|| ApiError::new(404, "Item not found"))?;
            items.remove(i);
            return Ok(());
        }
        if id.is_some() && found.is_none() {
            return Err(ApiError::new(404, "Item not found"));
        }
        let mut input = value;
        if method == "PATCH" {
            let i = found.ok_or_else(|| ApiError::new(400, "PATCH requires item id"))?;
            let mut old = serde_json::to_value(&items[i]).unwrap();
            let object = input
                .as_object()
                .ok_or_else(|| ApiError::new(400, "Expected object"))?;
            for (k, v) in object {
                old[k] = v.clone();
            }
            input = old;
        }
        let item: T = decode(input)?;
        if id.is_some_and(|id| id_of(&item) != id) {
            return Err(ApiError::new(400, "Item id cannot change"));
        }
        if let Some(i) = found {
            items[i] = item;
        } else {
            if method != "POST" {
                return Err(ApiError::new(405, "Use POST on collection"));
            }
            if items.iter().any(|old| id_of(old) == id_of(&item)) {
                return Err(ApiError::new(409, "Item already exists"));
            }
            items.push(item);
        }
        Ok(())
    }
    match parts {
        ["import"] if method == "POST" => c = decode(value)?,
        ["providers"] => update(&mut c.providers, None, method, value, |p: &Provider| &p.id)?,
        ["providers", id] => update(&mut c.providers, Some(id), method, value, |p: &Provider| {
            &p.id
        })?,
        ["providers", id, "keys"] => {
            let p = c
                .providers
                .iter_mut()
                .find(|p| p.id == *id)
                .ok_or_else(|| ApiError::new(404, "Provider not found"))?;
            update(&mut p.keys, None, method, value, |k: &ProviderKey| &k.id)?;
        }
        ["providers", id, "keys", kid] => {
            let p = c
                .providers
                .iter_mut()
                .find(|p| p.id == *id)
                .ok_or_else(|| ApiError::new(404, "Provider not found"))?;
            update(&mut p.keys, Some(kid), method, value, |k: &ProviderKey| {
                &k.id
            })?;
        }
        ["gateway-policies"] => update(
            &mut c.gateway_keys,
            None,
            method,
            value,
            |k: &GatewayKey| &k.id,
        )?,
        ["gateway-policies", id] => update(
            &mut c.gateway_keys,
            Some(id),
            method,
            value,
            |k: &GatewayKey| &k.id,
        )?,
        ["gateway-keys"] => update(
            &mut c.gateway_keys,
            None,
            method,
            value,
            |k: &GatewayKey| &k.id,
        )?,
        ["gateway-keys", id] => update(
            &mut c.gateway_keys,
            Some(id),
            method,
            value,
            |k: &GatewayKey| &k.id,
        )?,
        ["aliases", id] => {
            if deleting {
                if c.aliases.remove(*id).is_none() {
                    return Err(ApiError::new(404, "Alias not found"));
                }
            } else {
                c.aliases.insert((*id).into(), decode(value)?);
            }
        }
        ["combos", id] => {
            if deleting {
                if c.combos.remove(*id).is_none() {
                    return Err(ApiError::new(404, "Combo not found"));
                }
                c.combo_strategies.remove(*id);
            } else {
                c.combos.insert((*id).into(), decode(value)?);
            }
        }
        ["combo-strategies", id] => {
            if deleting {
                if c.combo_strategies.remove(*id).is_none() {
                    return Err(ApiError::new(404, "Combo strategy not found"));
                }
            } else {
                c.combo_strategies
                    .insert((*id).into(), decode::<ComboStrategy>(value)?);
            }
        }
        _ => return Err(ApiError::new(404, "Admin route not found")),
    }
    c.validate()?;
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_bad_urls_dangling_references_cycles_and_unknown_fields() {
        let c = Config::default();
        assert!(
            mutate(
                &c,
                "POST",
                &["providers"],
                json!({"id":"p","type":"openai_compat","base_url":"http://insecure"})
            )
            .is_err()
        );
        assert!(mutate(&c, "PUT", &["aliases", "a"], json!("missing/m")).is_err());
        assert!(
            mutate(
                &c,
                "POST",
                &["import"],
                json!({"aliases":{"a":"b","b":"a"}})
            )
            .is_err()
        );
        assert!(mutate(&c, "POST", &["import"], json!({"unknown":true})).is_err());
        let mut c:Config=serde_json::from_value(json!({"providers":[{"id":"p","type":"openai_compat","base_url":"https://example.org/v1","models":[{"id":"m"}]}]})).unwrap();
        for i in 0..6 {
            c.combos.insert(
                format!("c{i}"),
                vec![
                    if i == 0 {
                        "p/m".into()
                    } else {
                        format!("c{}", i - 1)
                    };
                    8
                ],
            );
        }
        assert!(c.resolve("c5").is_err());
    }
    #[test]
    fn combo_strategy_crud_and_cascade() {
        let c = mutate(&Config::default(), "PUT", &["combos", "rr"], json!(["p/m"]));
        assert!(c.is_err());
        let mut c: Config = serde_json::from_value(json!({"providers":[{"id":"p","type":"openai_compat","base_url":"https://example.org/v1","models":[{"id":"m"}]}],"combos":{"rr":["p/m"]}})).unwrap();
        c = mutate(&c, "PUT", &["combo-strategies", "rr"], json!("round_robin")).unwrap();
        assert_eq!(
            read(&c, &["combo-strategies", "rr"]).unwrap(),
            json!("round_robin")
        );
        assert_eq!(
            c.combo_strategy("rr").unwrap().1,
            crate::config::ComboStrategy::RoundRobin
        );
        c = mutate(&c, "DELETE", &["combos", "rr"], json!(null)).unwrap();
        assert!(c.combo_strategies.is_empty());
        assert!(read(&c, &["combo-strategies", "rr"]).is_err());
    }
    #[test]
    fn crud_and_masking() {
        let c=mutate(&Config::default(),"POST",&["providers"],json!({"id":"p","type":"custom_openai","base_url":"https://example.org/v1","keys":[{"id":"k","secret":"KEY"}]})).unwrap();
        assert_eq!(
            read(&c, &["providers", "p", "keys"]).unwrap()[0]["masked"],
            "********"
        );
        let c = mutate(
            &c,
            "PATCH",
            &["providers", "p", "keys", "k"],
            json!({"enabled":false}),
        )
        .unwrap();
        assert!(!c.providers[0].keys[0].enabled);
        assert!(mutate(&c, "POST", &["providers"], json!(c.providers[0])).is_err());
    }
}
