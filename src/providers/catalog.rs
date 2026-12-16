use crate::{
    config::{Capabilities, Model},
    error::{ApiError, Result},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    #[serde(default)]
    pub only_free: bool,
    #[serde(default)]
    pub exclude: Vec<String>,
}
fn boolean(v: &Value, paths: &[&str]) -> Option<bool> {
    paths
        .iter()
        .find_map(|p| v.pointer(p).and_then(Value::as_bool))
}
fn number(v: &Value, paths: &[&str]) -> Option<u64> {
    paths
        .iter()
        .find_map(|p| v.pointer(p).and_then(Value::as_u64))
}
pub fn parse(payload: &Value, filter: &Filter) -> Result<Vec<Model>> {
    let owned;
    let rows = if let Some(a) = payload
        .get("data")
        .or(payload.get("models"))
        .and_then(Value::as_array)
    {
        a
    } else if let Some(o) = payload.get("models").and_then(Value::as_object) {
        owned = o
            .iter()
            .map(|(id, v)| {
                let mut v = v.clone();
                v["id"] = Value::String(id.clone());
                v
            })
            .collect::<Vec<_>>();
        &owned
    } else {
        return Err(ApiError::new(502, "Invalid model catalog"));
    };
    let mut out = Vec::new();
    for v in rows.iter().take(4096) {
        let Some(id) = v.get("id").or(v.get("name")).and_then(Value::as_str) else {
            continue;
        };
        let id = id.trim_start_matches("models/");
        let lower = id.to_ascii_lowercase();
        if id.is_empty()
            || id.len() > 256
            || ["embedding", "whisper", "tts", "moderation"]
                .iter()
                .any(|s| lower.contains(s))
            || filter.exclude.iter().any(|s| id.contains(s))
        {
            continue;
        }
        let pricing = v.get("pricing");
        let price = |name: &str| {
            pricing.and_then(|p| p.get(name)).and_then(|p| {
                p.as_f64()
                    .or_else(|| p.as_str().and_then(|s| s.parse().ok()))
            })
        };
        let free = if id.ends_with(":free")
            || (price("prompt") == Some(0.0) && price("completion") == Some(0.0))
        {
            Some(true)
        } else if price("prompt").is_some() || price("completion").is_some() {
            Some(false)
        } else {
            v.get("free").and_then(Value::as_bool)
        };
        if filter.only_free && free != Some(true) {
            continue;
        }
        let modalities = v
            .pointer("/architecture/input_modalities")
            .and_then(Value::as_array);
        let params = v.get("supported_parameters").and_then(Value::as_array);
        let c = Capabilities {
            context: number(
                v,
                &[
                    "/context_length",
                    "/inputTokenLimit",
                    "/capabilities/context",
                    "/contextWindow",
                    "/max_input_tokens",
                ],
            ),
            vision: boolean(v, &["/capabilities/vision", "/supports_vision"])
                .or_else(|| modalities.map(|a| a.iter().any(|x| x == "image"))),
            tools: boolean(v, &["/capabilities/tools", "/supports_function_calling"])
                .or_else(|| params.map(|a| a.iter().any(|x| x == "tools"))),
            image_gen: boolean(v, &["/capabilities/imageGen", "/supports_image_generation"]),
            embeddings: boolean(v, &["/capabilities/embeddings", "/supports_embeddings"]),
        };
        if !out.iter().any(|m: &Model| m.id == id) {
            out.push(Model {
                id: id.into(),
                capabilities: c,
                free,
                enabled: true,
            });
        }
        if out.len() >= 2048 {
            break;
        }
    }
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unknown_stays_unknown_and_metadata_wins() {
        let models=parse(&serde_json::json!({"data":[{"id":"unknown"},{"id":"real:free","context_length":2000,"architecture":{"input_modalities":["image"]},"supported_parameters":["tools"]},{"id":"embedding-small"}]}),&Filter::default()).unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].capabilities.context, None);
        assert_eq!(models[0].capabilities.vision, None);
        assert_eq!(models[1].free, Some(true));
        assert_eq!(models[1].capabilities.tools, Some(true));
    }
}
