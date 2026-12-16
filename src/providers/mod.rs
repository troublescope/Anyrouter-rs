pub mod catalog;
pub mod freepi;
pub mod gemini;

use crate::{
    config::{Provider, ProviderType},
    translate::Format,
};

pub fn format(p: &Provider) -> Format {
    match p.kind {
        ProviderType::Anthropic | ProviderType::CustomClaude => Format::Messages,
        ProviderType::OpenaiResponses | ProviderType::Xingchi | ProviderType::Jarvis => {
            Format::Responses
        }
        ProviderType::Gemini | ProviderType::Antigravity => Format::Gemini,
        _ => Format::Chat,
    }
}

pub fn is_responses_model(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    m.starts_with("gpt-")
        || m.starts_with("codex")
        || ((m.starts_with("o1") || m.starts_with("o3") || m.starts_with("o4"))
            && (m.len() == 2 || m.as_bytes().get(2) == Some(&b'-')))
}

pub fn target_format(p: &Provider, client: Format, model: &str) -> Format {
    match p.kind {
        ProviderType::Agentrouter => {
            if is_responses_model(model) {
                Format::Responses
            } else {
                Format::Chat
            }
        }
        ProviderType::Xingchi | ProviderType::Jarvis => Format::Responses,
        ProviderType::Freepi => Format::Chat,
        _ if matches!(
            client,
            Format::Completions | Format::Embeddings | Format::Images
        ) && matches!(
            p.kind,
            ProviderType::OpenaiCompat | ProviderType::CustomOpenai
        ) =>
        {
            client
        }
        _ => format(p),
    }
}

pub fn force_stream(p: &Provider) -> bool {
    p.kind == ProviderType::Jarvis
}

pub fn endpoint_for(p: &Provider, model: &str, streaming: bool, target: Format) -> String {
    let base = p.base_url.trim_end_matches('/');
    if p.kind == ProviderType::Freepi && target == Format::Chat {
        return format!("{base}/v1/chat/completions");
    }
    match target {
        Format::Completions
        | Format::Embeddings
        | Format::Images
        | Format::Responses
        | Format::Chat
            if !matches!(p.kind, ProviderType::Gemini | ProviderType::Antigravity) =>
        {
            format!("{base}{}", target.path())
        }
        _ => endpoint(p, model, streaming),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pass_through_targets_only_for_openai_compat() {
        let p: Provider = serde_json::from_value(serde_json::json!({"id":"p","type":"openai_compat","base_url":"https://example.org/v1","models":[{"id":"m"}]})).unwrap();
        assert_eq!(
            target_format(&p, Format::Completions, "m"),
            Format::Completions
        );
        assert_eq!(
            target_format(&p, Format::Embeddings, "m"),
            Format::Embeddings
        );
        assert_eq!(target_format(&p, Format::Images, "m"), Format::Images);
        assert_eq!(target_format(&p, Format::Chat, "m"), Format::Chat);
        assert_eq!(
            endpoint_for(&p, "m", false, Format::Embeddings),
            "https://example.org/v1/embeddings"
        );
        assert_eq!(
            endpoint_for(&p, "m", false, Format::Images),
            "https://example.org/v1/images/generations"
        );
        assert_eq!(
            endpoint_for(&p, "m", false, Format::Completions),
            "https://example.org/v1/completions"
        );
        let a: Provider = serde_json::from_value(serde_json::json!({"id":"a","type":"anthropic","base_url":"https://example.org/v1","models":[{"id":"m"}]})).unwrap();
        assert_eq!(
            target_format(&a, Format::Completions, "m"),
            Format::Messages
        );
        assert_eq!(target_format(&a, Format::Embeddings, "m"), Format::Messages);
    }
    #[test]
    fn dedicated_provider_types_route_like_ts_adapters() {
        let make = |kind: &str, base: &str| {
            serde_json::from_value(
                serde_json::json!({"id":"p","type":kind,"base_url":base,"models":[{"id":"m"}]}),
            )
            .unwrap()
        };
        let xing = make("xingchi", "https://api.xingchiapi.com/v1");
        assert_eq!(
            target_format(&xing, Format::Chat, "gpt-5"),
            Format::Responses
        );
        assert_eq!(
            endpoint_for(&xing, "gpt-5", false, Format::Responses),
            "https://api.xingchiapi.com/v1/responses"
        );
        assert!(!force_stream(&xing));
        let jarvis = make("jarvis", "https://jarvisai.to/v1");
        assert_eq!(target_format(&jarvis, Format::Chat, "m"), Format::Responses);
        assert!(force_stream(&jarvis));
        let agent = make("agentrouter", "https://agentrouter.org/v1");
        assert_eq!(
            target_format(&agent, Format::Chat, "gpt-5.6"),
            Format::Responses
        );
        assert_eq!(
            target_format(&agent, Format::Chat, "codex-mini"),
            Format::Responses
        );
        assert_eq!(
            target_format(&agent, Format::Chat, "o3-mini"),
            Format::Responses
        );
        assert_eq!(target_format(&agent, Format::Chat, "o1"), Format::Responses);
        assert_eq!(
            target_format(&agent, Format::Chat, "claude-sonnet-4"),
            Format::Chat
        );
        assert_eq!(
            target_format(&agent, Format::Chat, "o2-thing"),
            Format::Chat
        );
        assert_eq!(
            endpoint_for(&agent, "gpt-5", false, Format::Responses),
            "https://agentrouter.org/v1/responses"
        );
        assert!(is_responses_model("GPT-5"));
        assert!(!is_responses_model("gemini-2.5-pro"));
        let freepi = make("freepi", "https://api.freepi.ai");
        assert_eq!(target_format(&freepi, Format::Chat, "m"), Format::Chat);
        assert_eq!(
            endpoint_for(&freepi, "m", false, Format::Chat),
            "https://api.freepi.ai/v1/chat/completions"
        );
    }
}

pub fn endpoint(p: &Provider, model: &str, streaming: bool) -> String {
    let base = p.base_url.trim_end_matches('/');
    match p.kind {
        ProviderType::Gemini => format!(
            "{base}/models/{}:{}{}",
            model.trim_start_matches("models/"),
            if streaming {
                "streamGenerateContent"
            } else {
                "generateContent"
            },
            if streaming { "?alt=sse" } else { "" }
        ),
        ProviderType::Antigravity => format!(
            "{base}/v1internal:{}{}",
            if streaming {
                "streamGenerateContent"
            } else {
                "generateContent"
            },
            if streaming { "?alt=sse" } else { "" }
        ),
        _ => format!("{base}{}", format(p).path()),
    }
}

#[cfg(target_arch = "wasm32")]
pub mod transport {
    use super::*;
    use crate::error::ApiError;
    use futures_util::{
        future::{Either, select},
        pin_mut,
    };
    use std::{cell::RefCell, collections::HashMap, time::Duration};
    use worker::*;
    thread_local! { static TOKENS: RefCell<HashMap<String,(String,u64)>> = RefCell::new(HashMap::new()); }

    pub fn secret(env: &Env, name: &str) -> crate::error::Result<String> {
        env.secret(name)
            .map(|s| s.to_string())
            .map_err(|_| ApiError::new(503, "Required Worker secret is not configured"))
    }
    pub async fn send(
        url: &str,
        method: Method,
        headers: Headers,
        body: Option<String>,
        timeout_ms: u64,
    ) -> crate::error::Result<Response> {
        let controller = AbortController::default();
        let mut init = RequestInit::new();
        // Workers supports manual redirects; never follow credentials to another origin.
        init.with_method(method)
            .with_headers(headers)
            .with_redirect(RequestRedirect::Manual);
        if let Some(body) = body {
            init.with_body(Some(body.into()));
        }
        let request = Request::new_with_init(url, &init)
            .map_err(|_| ApiError::new(500, "Cannot construct upstream request"))?;
        let source = Fetch::Request(request);
        let signal = controller.signal();
        let fetch = source.send_with_signal(&signal);
        let timeout = Delay::from(Duration::from_millis(timeout_ms));
        pin_mut!(fetch, timeout);
        match select(fetch, timeout).await {
            Either::Left((r, _)) => r.map_err(|_| ApiError::new(502, "Upstream network error")),
            Either::Right(_) => {
                controller.abort();
                Err(ApiError::new(504, "Upstream timeout"))
            }
        }
    }
    pub async fn token(
        env: &Env,
        p: &Provider,
        key: Option<&crate::config::ProviderKey>,
        version: u64,
    ) -> crate::error::Result<String> {
        if p.kind != ProviderType::Antigravity {
            return match key {
                Some(k) if k.secret.is_empty() => crate::provider_keys::token(env, &p.id, k).await,
                Some(k) => secret(env, &k.secret),
                None => Ok(String::new()),
            };
        }
        let o = p
            .oauth
            .as_ref()
            .ok_or_else(|| ApiError::new(503, "OAuth configuration required"))?;
        let now = Date::now().as_millis();
        let cache_id = format!("{}:{version}", p.id);
        if let Some(t) = TOKENS.with(|c| {
            c.borrow()
                .get(&cache_id)
                .filter(|(_, expiry)| *expiry > now + 300_000)
                .map(|(t, _)| t.clone())
        }) {
            return Ok(t);
        }
        let client = secret(env, &o.client_id_secret)?;
        let refresh = secret(env, &o.refresh_token_secret)?;
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        form.append_pair("grant_type", "refresh_token")
            .append_pair("client_id", &client)
            .append_pair("refresh_token", &refresh);
        if let Some(s) = &o.client_secret_secret {
            form.append_pair("client_secret", &secret(env, s)?);
        }
        let h = Headers::new();
        h.set("content-type", "application/x-www-form-urlencoded")
            .map_err(|_| ApiError::new(500, "Invalid OAuth header"))?;
        let mut r = send(&o.token_url, Method::Post, h, Some(form.finish()), 15_000).await?;
        if r.status_code() != 200 {
            return Err(ApiError::new(502, "OAuth refresh failed"));
        }
        let data = crate::runtime::response_json(&mut r, 32_768).await?;
        let token = data["access_token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| ApiError::new(502, "Invalid OAuth token response"))?
            .to_owned();
        let expiry = now + data["expires_in"].as_u64().unwrap_or(3600).min(86400) * 1000;
        TOKENS.with(|c| {
            let mut c = c.borrow_mut();
            if c.len() >= 64 {
                c.clear();
            }
            c.insert(cache_id, (token.clone(), expiry));
        });
        Ok(token)
    }
    pub fn headers(env: &Env, p: &Provider, token: &str) -> crate::error::Result<Headers> {
        let h = Headers::new();
        let set = |k: &str, v: &str| {
            h.set(k, v)
                .map_err(|_| ApiError::new(400, "Invalid provider header"))
        };
        set("content-type", "application/json")?;
        set("accept", "application/json, text/event-stream")?;
        set("x-anyrouter-hop", "1")?;
        match p.kind {
            ProviderType::Anthropic | ProviderType::CustomClaude => {
                if !token.is_empty() {
                    set("x-api-key", token)?;
                }
                set("anthropic-version", "2023-06-01")?;
            }
            ProviderType::Gemini => {
                if !token.is_empty() {
                    set("x-goog-api-key", token)?;
                }
            }
            ProviderType::Agentrouter => {
                if !token.is_empty() {
                    set("authorization", &format!("Bearer {token}"))?;
                }
                set("user-agent", "codex_cli_rs/0.149.1")?;
                set("originator", "codex_cli_rs")?;
            }
            ProviderType::Xingchi => {
                if !token.is_empty() {
                    set("authorization", &format!("Bearer {token}"))?;
                }
                set("user-agent", "opencode/2.4.0")?;
            }
            _ => {
                if !token.is_empty() {
                    set("authorization", &format!("Bearer {token}"))?;
                }
            }
        }
        for (k, v) in &p.custom_headers {
            let value = match v.strip_prefix("secret:") {
                Some(s) => secret(env, s)?,
                None => v.clone(),
            };
            set(k, &value)?;
        }
        Ok(h)
    }
}
