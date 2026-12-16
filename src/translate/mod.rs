use crate::{
    error::{ApiError, Result},
    router::Needs,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Format {
    Chat,
    Messages,
    Responses,
    Gemini,
    Completions,
    Embeddings,
    Images,
}
impl Format {
    pub fn path(self) -> &'static str {
        match self {
            Self::Chat => "/chat/completions",
            Self::Messages => "/messages",
            Self::Responses => "/responses",
            Self::Gemini => "",
            Self::Completions => "/completions",
            Self::Embeddings => "/embeddings",
            Self::Images => "/images/generations",
        }
    }
}

pub struct Envelope<'a> {
    pub fields: BTreeMap<&'a str, &'a RawValue>,
    pub model: String,
    pub stream: bool,
    pub needs: Needs,
}
impl<'a> Envelope<'a> {
    pub fn parse(body: &'a str) -> Result<Self> {
        let fields: BTreeMap<&str, &RawValue> =
            serde_json::from_str(body).map_err(|_| ApiError::new(400, "Invalid JSON object"))?;
        let model: String = fields
            .get("model")
            .and_then(|v| serde_json::from_str(v.get()).ok())
            .ok_or_else(|| ApiError::new(400, "model must be a string"))?;
        let stream = match fields.get("stream") {
            Some(v) => serde_json::from_str(v.get())
                .map_err(|_| ApiError::new(400, "stream must be boolean"))?,
            None => false,
        };
        let mut needs = Needs::default();
        for name in ["tools", "functions"] {
            if let Some(raw) = fields.get(name) {
                let tools: Vec<&RawValue> = serde_json::from_str(raw.get())
                    .map_err(|_| ApiError::new(400, "tools/functions must be arrays"))?;
                if tools.len() > 128 {
                    return Err(ApiError::new(
                        400,
                        "At most 128 tools/functions are allowed",
                    ));
                }
                needs.tools |= !tools.is_empty();
            }
        }
        for name in ["messages", "input"] {
            if let Some(raw) = fields.get(name) {
                requirements(raw, 0, &mut needs)?;
            }
        }
        for name in ["max_tokens", "max_completion_tokens", "max_output_tokens"] {
            if let Some(raw) = fields.get(name) {
                if raw.get() != "null"
                    && !serde_json::from_str::<u64>(raw.get()).is_ok_and(|n| n > 0)
                {
                    return Err(ApiError::new(400, "Token limits must be positive integers"));
                }
            }
        }
        let max_output = ["max_tokens", "max_completion_tokens", "max_output_tokens"]
            .iter()
            .filter_map(|n| fields.get(n))
            .filter_map(|v| serde_json::from_str::<u64>(v.get()).ok())
            .max()
            .unwrap_or(0);
        // Same 4-character estimate as Anyrouter; no model capability is fabricated.
        needs.context = (body.len() as u64).div_ceil(4).saturating_add(max_output);
        Ok(Self {
            fields,
            model,
            stream,
            needs,
        })
    }
    pub fn validate_completions(&self) -> Result<()> {
        let raw = self
            .fields
            .get("prompt")
            .ok_or_else(|| ApiError::new(400, "prompt is required"))?;
        if raw.get().starts_with('[') {
            return Err(ApiError::new(
                400,
                "prompt must be a string; array prompts are not supported",
            ));
        }
        if !raw.get().starts_with('"') {
            return Err(ApiError::new(400, "prompt must be a string"));
        }
        if self.fields.get("echo").is_some_and(|v| v.get() == "true") {
            return Err(ApiError::new(
                400,
                "echo is not supported for /v1/completions",
            ));
        }
        if let Some(v) = self.fields.get("logprobs") {
            if !matches!(v.get(), "null" | "0") {
                return Err(ApiError::new(
                    400,
                    "logprobs is not supported for /v1/completions",
                ));
            }
        }
        if let Some(v) = self.fields.get("best_of") {
            if !matches!(v.get(), "null" | "1") {
                return Err(ApiError::new(
                    400,
                    "best_of is not supported for /v1/completions",
                ));
            }
        }
        if let Some(v) = self.fields.get("suffix") {
            let empty = v.get() == "null"
                || (v.get().starts_with('"')
                    && serde_json::from_str::<String>(v.get()).is_ok_and(|s| s.is_empty()));
            if !empty {
                return Err(ApiError::new(
                    400,
                    "suffix is not supported for /v1/completions",
                ));
            }
        }
        for name in ["tools", "functions"] {
            if let Some(raw) = self.fields.get(name) {
                let items: Vec<&RawValue> = serde_json::from_str(raw.get())
                    .map_err(|_| ApiError::new(400, "tools/functions must be arrays"))?;
                if !items.is_empty() {
                    return Err(ApiError::new(
                        400,
                        "tools are not supported for /v1/completions",
                    ));
                }
            }
        }
        Ok(())
    }
    pub fn validate_embeddings(&self) -> Result<()> {
        if self.stream {
            return Err(ApiError::new(
                400,
                "streaming is not supported for /v1/embeddings",
            ));
        }
        let raw = self
            .fields
            .get("input")
            .ok_or_else(|| ApiError::new(400, "input is required"))?;
        let valid = if raw.get().starts_with('"') {
            serde_json::from_str::<String>(raw.get()).is_ok_and(|s| !s.is_empty())
        } else if raw.get().starts_with('[') {
            let items: Vec<&RawValue> = serde_json::from_str(raw.get())
                .map_err(|_| ApiError::new(400, "input must be a nonempty string or array"))?;
            !items.is_empty()
                && items.iter().all(|i| {
                    i.get().starts_with(['"', '[']) || serde_json::from_str::<f64>(i.get()).is_ok()
                })
        } else {
            false
        };
        if !valid {
            return Err(ApiError::new(
                400,
                "input must be a nonempty string or array",
            ));
        }
        if let Some(d) = self.fields.get("dimensions") {
            if d.get() != "null" && !serde_json::from_str::<u64>(d.get()).is_ok_and(|n| n > 0) {
                return Err(ApiError::new(400, "dimensions must be a positive integer"));
            }
        }
        Ok(())
    }
    pub fn validate_images(&self) -> Result<()> {
        if self.stream {
            return Err(ApiError::new(
                400,
                "streaming is not supported for /v1/images/generations",
            ));
        }
        let raw = self
            .fields
            .get("prompt")
            .ok_or_else(|| ApiError::new(400, "prompt is required"))?;
        if !raw.get().starts_with('"')
            || !serde_json::from_str::<String>(raw.get()).is_ok_and(|s| !s.is_empty())
        {
            return Err(ApiError::new(400, "prompt must be a nonempty string"));
        }
        Ok(())
    }
    pub fn rewrite_model(&self, body: &str, model: &str) -> String {
        let raw = self.fields["model"].get();
        let offset = raw.as_ptr() as usize - body.as_ptr() as usize;
        let mut out = String::with_capacity(body.len() + model.len());
        out.push_str(&body[..offset]);
        out.push_str(&serde_json::to_string(model).unwrap());
        out.push_str(&body[offset + raw.len()..]);
        out
    }
}

fn requirements(raw: &RawValue, depth: usize, needs: &mut Needs) -> Result<()> {
    if depth > 8 {
        return Err(ApiError::new(400, "Message content nesting exceeds 8"));
    }
    let invalid = |_| ApiError::new(400, "Invalid message content");
    if raw.get().starts_with('[') {
        let items: Vec<&RawValue> = serde_json::from_str(raw.get()).map_err(invalid)?;
        if items.len() > 4096 {
            return Err(ApiError::new(400, "Too many message/content items"));
        }
        for item in items {
            requirements(item, depth + 1, needs)?;
        }
    } else if raw.get().starts_with('{') {
        let fields: BTreeMap<&str, &RawValue> = serde_json::from_str(raw.get()).map_err(invalid)?;
        if let Some(kind) = fields.get("type") {
            let kind: String = serde_json::from_str(kind.get()).map_err(invalid)?;
            needs.vision |= matches!(kind.as_str(), "image" | "image_url" | "input_image");
            needs.tools |= matches!(
                kind.as_str(),
                "tool_use" | "tool_result" | "function_call" | "function_call_output"
            );
        }
        needs.tools |= fields.contains_key("tool_calls") || fields.contains_key("tool_call_id");
        if let Some(content) = fields.get("content") {
            requirements(content, depth + 1, needs)?;
        }
    }
    Ok(())
}

fn array(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}
pub(crate) fn text(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        return s.into();
    }
    array(v)
        .iter()
        .filter_map(|b| b.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("")
}
fn arguments(v: &Value) -> Value {
    v.as_str()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_else(|| v.clone())
}

fn content_to_chat(content: &Value) -> Value {
    if content.is_string() {
        return content.clone();
    }
    Value::Array(
        array(content)
            .into_iter()
            .filter_map(|b| match b["type"].as_str() {
                Some("text" | "input_text" | "output_text") => {
                    Some(json!({"type":"text","text":b["text"]}))
                }
                Some("image") => {
                    let src = &b["source"];
                    let url = if src["type"] == "url" {
                        src["url"].clone()
                    } else {
                        json!(format!(
                            "data:{};base64,{}",
                            src["media_type"].as_str().unwrap_or("image/png"),
                            src["data"].as_str().unwrap_or("")
                        ))
                    };
                    Some(json!({"type":"image_url","image_url":{"url":url}}))
                }
                Some("input_image") => {
                    Some(json!({"type":"image_url","image_url":{"url":b["image_url"]}}))
                }
                Some("image_url") => Some(b),
                _ => None,
            })
            .collect(),
    )
}

fn check_completions_value(v: &Value) -> Result<String> {
    let prompt = match v.get("prompt") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(_)) => {
            return Err(ApiError::new(
                400,
                "prompt must be a string; array prompts are not supported",
            ));
        }
        Some(_) => return Err(ApiError::new(400, "prompt must be a string")),
        None => return Err(ApiError::new(400, "prompt is required")),
    };
    if v.get("echo") == Some(&json!(true)) {
        return Err(ApiError::new(
            400,
            "echo is not supported for /v1/completions",
        ));
    }
    if let Some(l) = v.get("logprobs") {
        if !l.is_null() && l.as_u64() != Some(0) {
            return Err(ApiError::new(
                400,
                "logprobs is not supported for /v1/completions",
            ));
        }
    }
    if let Some(b) = v.get("best_of") {
        if !b.is_null() && b.as_u64() != Some(1) {
            return Err(ApiError::new(
                400,
                "best_of is not supported for /v1/completions",
            ));
        }
    }
    if let Some(s) = v.get("suffix") {
        if !s.is_null() && !(s.as_str().is_some_and(|s| s.is_empty())) {
            return Err(ApiError::new(
                400,
                "suffix is not supported for /v1/completions",
            ));
        }
    }
    for name in ["tools", "functions"] {
        if v.get(name)
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
        {
            return Err(ApiError::new(
                400,
                "tools are not supported for /v1/completions",
            ));
        }
    }
    if let Some(n) = v.get("n") {
        if !n.is_null() && n.as_u64() != Some(1) {
            return Err(ApiError::new(
                400,
                "n > 1 is not supported for translated completions; use an openai_compat provider",
            ));
        }
    }
    Ok(prompt)
}

pub fn completions_to_chat(v: &Value) -> Result<Value> {
    let prompt = check_completions_value(v)?;
    let mut out = json!({"model":v["model"],"stream":v["stream"].as_bool().unwrap_or(false),"messages":[{"role":"user","content":prompt}]});
    for k in [
        "temperature",
        "top_p",
        "stop",
        "presence_penalty",
        "frequency_penalty",
        "seed",
        "logit_bias",
    ] {
        if let Some(x) = v.get(k) {
            out[k] = x.clone();
        }
    }
    if let Some(max) = v.get("max_tokens").or(v.get("max_completion_tokens")) {
        out["max_tokens"] = max.clone();
    }
    Ok(out)
}

pub fn request_to_chat(v: &Value, from: Format) -> Result<Value> {
    if from == Format::Chat {
        return Ok(v.clone());
    }
    if from == Format::Completions {
        return completions_to_chat(v);
    }
    let mut out = json!({"model":v["model"],"stream":v["stream"].as_bool().unwrap_or(false)});
    for k in [
        "temperature",
        "top_p",
        "metadata",
        "parallel_tool_calls",
        "reasoning_effort",
    ] {
        if let Some(x) = v.get(k) {
            out[k] = x.clone();
        }
    }
    if let Some(max) = v.get("max_tokens").or(v.get("max_output_tokens")) {
        out["max_tokens"] = max.clone();
    }
    let mut messages = Vec::new();
    if let Some(s) = v.get("system").or(v.get("instructions")) {
        messages.push(json!({"role":"system","content":text(s)}));
    }
    if from == Format::Messages {
        for m in array(&v["messages"]) {
            let blocks = array(&m["content"]);
            let mut msg = json!({"role":m["role"],"content":content_to_chat(&m["content"])});
            let calls: Vec<_> = blocks.iter().filter(|b| b["type"] == "tool_use").map(|b| json!({"id":b["id"],"type":"function","function":{"name":b["name"],"arguments":b["input"].to_string()}})).collect();
            let thinking: String = blocks
                .iter()
                .filter(|b| b["type"] == "thinking")
                .filter_map(|b| b["thinking"].as_str())
                .collect();
            if !thinking.is_empty() {
                msg["reasoning_content"] = json!(thinking);
            }
            if !calls.is_empty() {
                msg["tool_calls"] = json!(calls);
            }
            if m["content"].is_string()
                || !array(&msg["content"]).is_empty()
                || msg.get("tool_calls").is_some()
                || msg.get("reasoning_content").is_some()
            {
                messages.push(msg);
            }
            for b in blocks.iter().filter(|b| b["type"] == "tool_result") {
                messages.push(json!({"role":"tool","tool_call_id":b["tool_use_id"],"content":text(&b["content"])}));
            }
        }
        if let Some(t) = v.get("tools") {
            out["tools"] = json!(array(t).iter().map(|t| json!({"type":"function","function":{"name":t["name"],"description":t["description"],"parameters":t["input_schema"]}})).collect::<Vec<_>>());
        }
        if let Some(t) = v.get("tool_choice") {
            out["tool_choice"] = match t["type"].as_str() {
                Some("any") => json!("required"),
                Some("tool") => json!({"type":"function","function":{"name":t["name"]}}),
                Some("none") => json!("none"),
                _ => json!("auto"),
            };
        }
        if let Some(s) = v.get("stop_sequences") {
            out["stop"] = s.clone();
        }
    } else if from == Format::Responses {
        if v.get("previous_response_id").is_some_and(|x| !x.is_null()) {
            return Err(ApiError::new(
                400,
                "previous_response_id requires a native Responses provider; send full input for translation",
            ));
        }
        if let Some(s) = v["input"].as_str() {
            messages.push(json!({"role":"user","content":s}));
        } else {
            for item in array(&v["input"]) {
                match item["type"].as_str() {
                Some("function_call") => messages.push(json!({"role":"assistant","content":null,"tool_calls":[{"id":item["call_id"],"type":"function","function":{"name":item["name"],"arguments":item["arguments"]}}]})),
                Some("function_call_output") => messages.push(json!({"role":"tool","tool_call_id":item["call_id"],"content":item["output"]})),
                _ => messages.push(json!({"role":item["role"].as_str().unwrap_or("user"),"content":content_to_chat(&item["content"])})),
            }
            }
        }
        if let Some(t) = v.get("tools") {
            let mut tools = Vec::new();
            for t in array(t) {
                if t["type"] != "function" {
                    return Err(ApiError::new(
                        400,
                        "This Responses tool requires native upstream support",
                    ));
                }
                tools.push(json!({"type":"function","function":{"name":t["name"],"description":t["description"],"parameters":t["parameters"],"strict":t["strict"]}}));
            }
            out["tools"] = json!(tools);
        }
        if let Some(t) = v.get("tool_choice") {
            out["tool_choice"] = if t.is_object() {
                json!({"type":"function","function":{"name":t["name"]}})
            } else {
                t.clone()
            };
        }
        if let Some(f) = v.pointer("/text/format") {
            out["response_format"] = f.clone();
        }
    } else {
        return Err(ApiError::new(400, "Invalid client format"));
    }
    out["messages"] = json!(messages);
    Ok(out)
}

fn chat_content_to_messages(content: &Value) -> Vec<Value> {
    if let Some(t) = content.as_str() {
        return if t.is_empty() {
            vec![]
        } else {
            vec![json!({"type":"text","text":t})]
        };
    }
    array(content).into_iter().filter_map(|b| {
        if b["type"] == "text" { Some(b) }
        else if b["type"] == "image_url" {
            let url = b.pointer("/image_url/url").and_then(Value::as_str).unwrap_or("");
            if let Some((media,data)) = url.strip_prefix("data:").and_then(|s| s.split_once(";base64,")) { Some(json!({"type":"image","source":{"type":"base64","media_type":media,"data":data}})) }
            else { Some(json!({"type":"image","source":{"type":"url","url":url}})) }
        } else { None }
    }).collect()
}

pub fn chat_to_request(chat: &Value, to: Format) -> Result<Value> {
    if to == Format::Chat {
        return Ok(chat.clone());
    }
    if matches!(
        to,
        Format::Completions | Format::Embeddings | Format::Images
    ) {
        return Err(ApiError::new(
            400,
            "This format is a client format; native providers use pass-through",
        ));
    }
    if to == Format::Gemini {
        return crate::providers::gemini::request(chat);
    }
    let mut out = json!({"model":chat["model"],"stream":chat["stream"].as_bool().unwrap_or(false)});
    for k in ["temperature", "top_p", "metadata"] {
        if let Some(v) = chat.get(k) {
            out[k] = v.clone();
        }
    }
    let mut system = Vec::new();
    let mut messages: Vec<Value> = Vec::new();
    for m in array(&chat["messages"]) {
        if m["role"] == "system" || m["role"] == "developer" {
            system.push(text(&m["content"]));
            continue;
        }
        if to == Format::Messages {
            let (role, mut blocks) = if m["role"] == "tool" {
                (
                    "user",
                    vec![
                        json!({"type":"tool_result","tool_use_id":m["tool_call_id"],"content":m["content"]}),
                    ],
                )
            } else {
                (
                    m["role"].as_str().unwrap_or("user"),
                    chat_content_to_messages(&m["content"]),
                )
            };
            for call in array(&m["tool_calls"]) {
                blocks.push(json!({"type":"tool_use","id":call["id"],"name":call["function"]["name"],"input":arguments(&call["function"]["arguments"])}));
            }
            if let Some(last) = messages.last_mut().filter(|v| v["role"] == role) {
                last["content"].as_array_mut().unwrap().extend(blocks);
            } else {
                messages.push(json!({"role":role,"content":blocks}));
            }
        } else {
            if m["role"] == "tool" {
                messages.push(json!({"type":"function_call_output","call_id":m["tool_call_id"],"output":m["content"]}));
                continue;
            }
            if !m["content"].is_null() {
                messages.push(json!({"role":m["role"],"content":m["content"]}));
            }
            for call in array(&m["tool_calls"]) {
                messages.push(json!({"type":"function_call","call_id":call["id"],"name":call["function"]["name"],"arguments":call["function"]["arguments"]}));
            }
        }
    }
    if to == Format::Messages {
        out["system"] = json!(system.join("\n\n"));
        out["messages"] = json!(messages);
        out["max_tokens"] = chat
            .get("max_tokens")
            .or(chat.get("max_completion_tokens"))
            .cloned()
            .unwrap_or(json!(4096));
        if let Some(t) = chat.get("tools") {
            out["tools"] = json!(array(t).iter().map(|t| json!({"name":t["function"]["name"],"description":t["function"]["description"],"input_schema":t["function"]["parameters"]})).collect::<Vec<_>>());
        }
        if let Some(t) = chat.get("tool_choice") {
            out["tool_choice"] = if t.is_object() {
                json!({"type":"tool","name":t["function"]["name"]})
            } else {
                json!({"type":match t.as_str() {Some("required")=>"any",Some("none")=>"none",_=>"auto"}})
            };
        }
        if let Some(t) = chat.get("stop") {
            out["stop_sequences"] = if t.is_string() { json!([t]) } else { t.clone() };
        }
    } else {
        out["instructions"] = json!(system.join("\n\n"));
        out["input"] = json!(messages);
        if let Some(max) = chat.get("max_tokens").or(chat.get("max_completion_tokens")) {
            out["max_output_tokens"] = max.clone();
        }
        if let Some(t) = chat.get("tools") {
            out["tools"] = json!(array(t).iter().map(|t| json!({"type":"function","name":t["function"]["name"],"description":t["function"]["description"],"parameters":t["function"]["parameters"]})).collect::<Vec<_>>());
        }
        if let Some(t) = chat.get("tool_choice") {
            out["tool_choice"] = if t.is_object() {
                json!({"type":"function","name":t["function"]["name"]})
            } else {
                t.clone()
            };
        }
    }
    Ok(out)
}

pub fn request(v: &Value, from: Format, to: Format) -> Result<Value> {
    if from == to {
        return Ok(v.clone());
    }
    chat_to_request(&request_to_chat(v, from)?, to)
}

pub fn stop_to_chat(s: &str) -> &str {
    match s {
        "tool_use" => "tool_calls",
        "max_tokens" | "MAX_TOKENS" => "length",
        _ => "stop",
    }
}
pub fn stop_to_messages(s: &str) -> &str {
    match s {
        "tool_calls" => "tool_use",
        "length" => "max_tokens",
        _ => "end_turn",
    }
}

pub(crate) fn normalize_message_reasoning(v: &mut Value) {
    if let Some(choices) = v["choices"].as_array_mut() {
        for choice in choices {
            let message = &mut choice["message"];
            if message["reasoning"].is_string() {
                if !message["reasoning_content"].is_string() {
                    message["reasoning_content"] = message["reasoning"].clone();
                }
                if let Some(object) = message.as_object_mut() {
                    object.remove("reasoning");
                }
            }
        }
    }
}

pub fn response_to_chat(v: &Value, from: Format) -> Result<Value> {
    if from == Format::Chat {
        let mut v = v.clone();
        normalize_message_reasoning(&mut v);
        return Ok(v);
    }
    if from == Format::Gemini {
        return crate::providers::gemini::response(v);
    }
    if from == Format::Completions {
        let choice = v["choices"]
            .as_array()
            .and_then(|a| a.first())
            .ok_or_else(|| ApiError::new(502, "Upstream response has no choices"))?;
        let input = v["usage"]["prompt_tokens"].as_u64().unwrap_or(0);
        let output = v["usage"]["completion_tokens"].as_u64().unwrap_or(0);
        let total = v["usage"]["total_tokens"]
            .as_u64()
            .unwrap_or_else(|| input.saturating_add(output));
        return Ok(
            json!({"id":v.get("id").cloned().unwrap_or(json!("cmpl-gateway")),"object":"chat.completion","model":v["model"],"choices":[{"index":0,"message":{"role":"assistant","content":text(&choice["text"])},"finish_reason":choice["finish_reason"].as_str().unwrap_or("stop")}],"usage":{"prompt_tokens":input,"completion_tokens":output,"total_tokens":total}}),
        );
    }
    if matches!(from, Format::Embeddings | Format::Images) {
        return Err(ApiError::new(
            400,
            "This format is a client format; native providers use pass-through",
        ));
    }
    let mut content = String::new();
    let mut reasoning = String::new();
    let mut tools = Vec::new();
    let blocks = if from == Format::Messages {
        array(&v["content"])
    } else {
        array(&v["output"])
    };
    for b in blocks {
        match b["type"].as_str() {
            Some("text") => content.push_str(b["text"].as_str().unwrap_or("")),
            Some("thinking") => reasoning.push_str(b["thinking"].as_str().unwrap_or("")),
            Some("tool_use") => tools.push(json!({"id":b["id"],"type":"function","function":{"name":b["name"],"arguments":b["input"].to_string()}})),
            Some("function_call") => tools.push(json!({"id":b["call_id"],"type":"function","function":{"name":b["name"],"arguments":b["arguments"]}})),
            Some("message") => content.push_str(&text(&b["content"])),
            Some("reasoning") => reasoning.push_str(&text(&b["summary"])), _ => {},
        }
    }
    let mut msg = json!({"role":"assistant","content":content});
    if !tools.is_empty() {
        msg["tool_calls"] = json!(tools);
    }
    if !reasoning.is_empty() {
        msg["reasoning_content"] = json!(reasoning);
    }
    let input = v["usage"]["input_tokens"].as_u64().unwrap_or(0);
    let output = v["usage"]["output_tokens"].as_u64().unwrap_or(0);
    let stop = if from == Format::Messages {
        stop_to_chat(v["stop_reason"].as_str().unwrap_or("end_turn"))
    } else if msg.get("tool_calls").is_some() {
        "tool_calls"
    } else if v["status"] == "incomplete" {
        "length"
    } else {
        "stop"
    };
    Ok(
        json!({"id":v["id"],"object":"chat.completion","model":v["model"],"choices":[{"index":0,"message":msg,"finish_reason":stop}],"usage":{"prompt_tokens":input,"completion_tokens":output,"total_tokens":input.saturating_add(output)}}),
    )
}

pub fn chat_to_completions_response(v: &Value) -> Result<Value> {
    let choice = v["choices"]
        .as_array()
        .and_then(|a| a.first())
        .ok_or_else(|| ApiError::new(502, "Upstream response has no choices"))?;
    let finish = match choice["finish_reason"].as_str().unwrap_or("stop") {
        "tool_calls" | "function_call" => "stop",
        other => other,
    };
    let input = v["usage"]["prompt_tokens"].as_u64().unwrap_or(0);
    let output = v["usage"]["completion_tokens"].as_u64().unwrap_or(0);
    let total = v["usage"]["total_tokens"]
        .as_u64()
        .unwrap_or_else(|| input.saturating_add(output));
    let mut out = json!({"id":v.get("id").cloned().unwrap_or(json!("cmpl-gateway")),"object":"text_completion","model":v["model"],"choices":[{"index":0,"text":text(&choice["message"]["content"]),"finish_reason":finish}],"usage":{"prompt_tokens":input,"completion_tokens":output,"total_tokens":total}});
    if let Some(created) = v.get("created") {
        out["created"] = created.clone();
    }
    Ok(out)
}

pub fn chat_to_response(v: &Value, to: Format) -> Result<Value> {
    if to == Format::Chat {
        return Ok(v.clone());
    }
    if to == Format::Completions {
        return chat_to_completions_response(v);
    }
    if matches!(to, Format::Embeddings | Format::Images) {
        return Err(ApiError::new(
            400,
            "This format is a client format; native providers use pass-through",
        ));
    }
    if v["choices"].as_array().is_none_or(|a| a.is_empty()) {
        return Err(ApiError::new(502, "Upstream response has no choices"));
    }
    let m = &v["choices"][0]["message"];
    let mut blocks = Vec::new();
    if let Some(s) = m["reasoning_content"].as_str() {
        blocks.push(if to == Format::Messages {json!({"type":"thinking","thinking":s})} else {json!({"type":"reasoning","id":"rs_gateway","summary":[{"type":"summary_text","text":s}]})});
    }
    if let Some(s) = m["content"].as_str().filter(|s| !s.is_empty()) {
        blocks.push(if to == Format::Messages {json!({"type":"text","text":s})} else {json!({"type":"message","id":"msg_gateway","role":"assistant","status":"completed","content":[{"type":"output_text","text":s,"annotations":[]}]})});
    }
    for t in array(&m["tool_calls"]) {
        blocks.push(if to == Format::Messages { json!({"type":"tool_use","id":t["id"],"name":t["function"]["name"],"input":arguments(&t["function"]["arguments"])}) } else { json!({"type":"function_call","id":format!("fc_{}",t["id"].as_str().unwrap_or("gateway")),"call_id":t["id"],"name":t["function"]["name"],"arguments":t["function"]["arguments"],"status":"completed"}) });
    }
    let input = v["usage"]["prompt_tokens"].as_u64().unwrap_or(0);
    let output = v["usage"]["completion_tokens"].as_u64().unwrap_or(0);
    if to == Format::Messages {
        Ok(
            json!({"id":v["id"],"type":"message","role":"assistant","model":v["model"],"content":blocks,"stop_reason":stop_to_messages(v["choices"][0]["finish_reason"].as_str().unwrap_or("stop")),"stop_sequence":null,"usage":{"input_tokens":input,"output_tokens":output}}),
        )
    } else {
        Ok(
            json!({"id":v["id"],"object":"response","model":v["model"],"status":if v["choices"][0]["finish_reason"] == "length" {"incomplete"} else {"completed"},"output":blocks,"usage":{"input_tokens":input,"output_tokens":output,"total_tokens":input.saturating_add(output)},"error":null}),
        )
    }
}

pub fn response(v: &Value, from: Format, to: Format) -> Result<Value> {
    let valid = v.is_object()
        && match from {
            Format::Chat | Format::Completions => v["choices"]
                .as_array()
                .is_some_and(|a| !a.is_empty() && a.iter().all(Value::is_object)),
            Format::Messages => v["content"].is_array(),
            Format::Responses => v["output"].is_array(),
            Format::Embeddings | Format::Images => v["data"].is_array(),
            Format::Gemini => true,
        };
    if !valid {
        return Err(ApiError::new(502, "Invalid upstream response shape"));
    }
    if from == to {
        Ok(v.clone())
    } else {
        chat_to_response(&response_to_chat(v, from)?, to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_native_response_is_not_returned_as_success() {
        for format in [
            Format::Chat,
            Format::Completions,
            Format::Messages,
            Format::Responses,
            Format::Embeddings,
            Format::Images,
        ] {
            for value in [json!([]), json!(1), json!({}), json!({"choices":[1]})] {
                assert_eq!(response(&value, format, format).unwrap_err().status, 502);
            }
        }
    }
    #[test]
    fn raw_rewrite_preserves_extensions() {
        let body = r#"{ "model": "p/m", "messages":[{"role":"user","content":"ok"}], "vendor":{"abc":42} }"#;
        let e = Envelope::parse(body).unwrap();
        assert_eq!(
            e.rewrite_model(body, "native"),
            body.replace("\"p/m\"", "\"native\"")
        );
    }
    #[test]
    fn requirements_use_structure_and_saturate_token_limit() {
        let body = r#"{"model":"p/m","messages":[{"role":"user","content":"image"}],"max_tokens":18446744073709551615}"#;
        let e = Envelope::parse(body).unwrap();
        assert!(!e.needs.vision);
        assert!(!e.needs.tools);
        assert_eq!(e.needs.context, u64::MAX);
        let e=Envelope::parse(r#"{"model":"p/m","messages":[{"role":"user","content":[{"type":"image_url","image_url":{"url":"https://example.com/i"}}]}]}"#).unwrap();
        assert!(e.needs.vision);
    }
    #[test]
    fn tools_results_and_vision_roundtrip() {
        let v = json!({"model":"m","max_tokens":10,"messages":[{"role":"assistant","content":[{"type":"tool_use","id":"c1","name":"f","input":{"x":1}}]},{"role":"user","content":[{"type":"tool_result","tool_use_id":"c1","content":"result"},{"type":"image","source":{"type":"url","url":"https://example.org/i"}}]}],"tools":[{"name":"f","input_schema":{"type":"object"}}]});
        let c = request_to_chat(&v, Format::Messages).unwrap();
        assert_eq!(c["messages"][0]["tool_calls"][0]["id"], "c1");
        assert_eq!(c["messages"][2]["tool_call_id"], "c1");
        let a = chat_to_request(&c, Format::Messages).unwrap();
        assert!(a.to_string().contains("tool_result"));
        assert!(a.to_string().contains("https://example.org/i"));
        let r = chat_to_request(&c, Format::Responses).unwrap();
        let c2 = request_to_chat(&r, Format::Responses).unwrap();
        assert!(c2.to_string().contains("tool_call_id"));
    }
    #[test]
    fn reasoning_usage_translation() {
        let c = json!({"id":"x","model":"m","choices":[{"message":{"content":"ok","reasoning_content":"think","tool_calls":[{"id":"t","function":{"name":"f","arguments":"{}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":3,"completion_tokens":4}});
        for f in [Format::Messages, Format::Responses] {
            let translated = chat_to_response(&c, f).unwrap();
            let back = response_to_chat(&translated, f).unwrap();
            assert_eq!(back["usage"]["total_tokens"], 7);
            assert_eq!(back["choices"][0]["message"]["reasoning_content"], "think");
        }
    }
    #[test]
    fn empty_upstream_choices_are_an_error() {
        for to in [Format::Messages, Format::Responses] {
            assert_eq!(
                chat_to_response(&json!({"choices":[]}), to)
                    .unwrap_err()
                    .status,
                502
            );
        }
        assert_eq!(
            crate::providers::gemini::response(&json!({"candidates":[]}))
                .unwrap_err()
                .status,
            502
        );
    }
    #[test]
    fn completions_translation_both_ways() {
        let v =
            json!({"model":"m","prompt":"Say hi","max_tokens":10,"temperature":0.5,"stream":true});
        let c = completions_to_chat(&v).unwrap();
        assert_eq!(c["messages"][0]["role"], "user");
        assert_eq!(c["messages"][0]["content"], "Say hi");
        assert_eq!(c["max_tokens"], 10);
        assert!(c.get("prompt").is_none());
        let messages = chat_to_request(&c, Format::Messages).unwrap();
        assert_eq!(messages["messages"][0]["content"][0]["text"], "Say hi");
        let responses = chat_to_request(&c, Format::Responses).unwrap();
        assert_eq!(responses["input"][0]["content"], "Say hi");
        let gemini = crate::providers::gemini::request(&c).unwrap();
        assert_eq!(gemini["contents"][0]["parts"][0]["text"], "Say hi");
        let upstream = json!({"id":"cmpl-1","model":"m","created":123,"choices":[{"message":{"content":"hello","reasoning_content":"hidden"},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":3,"completion_tokens":4,"total_tokens":7}});
        let out = chat_to_completions_response(&upstream).unwrap();
        assert_eq!(out["object"], "text_completion");
        assert_eq!(out["choices"][0]["text"], "hello");
        assert_eq!(out["choices"][0]["finish_reason"], "stop");
        assert_eq!(out["usage"]["total_tokens"], 7);
        assert_eq!(out["created"], 123);
        assert!(!out.to_string().contains("hidden"));
        let length = chat_to_completions_response(
            &json!({"choices":[{"message":{"content":"x"},"finish_reason":"length"}],"usage":{}}),
        )
        .unwrap();
        assert_eq!(length["choices"][0]["finish_reason"], "length");
        assert_eq!(
            chat_to_completions_response(&json!({"choices":[]}))
                .unwrap_err()
                .status,
            502
        );
        let native = json!({"id":"c1","object":"text_completion","model":"up","choices":[{"text":"keep","finish_reason":"stop"}],"usage":{"prompt_tokens":1},"vendor":{"a":1}});
        assert_eq!(
            response(&native, Format::Completions, Format::Completions).unwrap(),
            native
        );
        let as_chat = response_to_chat(&native, Format::Completions).unwrap();
        assert_eq!(as_chat["choices"][0]["message"]["content"], "keep");
    }
    #[test]
    fn completions_rejections_are_explicit() {
        for (body, needle) in [
            (r#"{"model":"m","prompt":["a","b"]}"#, "array prompts"),
            (r#"{"model":"m"}"#, "prompt is required"),
            (r#"{"model":"m","prompt":42}"#, "prompt must be a string"),
            (r#"{"model":"m","prompt":"x","echo":true}"#, "echo"),
            (r#"{"model":"m","prompt":"x","logprobs":5}"#, "logprobs"),
            (r#"{"model":"m","prompt":"x","best_of":2}"#, "best_of"),
            (r#"{"model":"m","prompt":"x","suffix":"tail"}"#, "suffix"),
        ] {
            let e = Envelope::parse(body).unwrap();
            let err = e.validate_completions().unwrap_err();
            assert_eq!(err.status, 400, "{body}");
            assert!(err.message.contains(needle), "{body}: {}", err.message);
            let v: Value = serde_json::from_str(body).unwrap();
            assert_eq!(completions_to_chat(&v).unwrap_err().status, 400, "{body}");
        }
        let ok = Envelope::parse(
            r#"{"model":"m","prompt":"x","echo":false,"logprobs":null,"best_of":1,"suffix":null}"#,
        )
        .unwrap();
        ok.validate_completions().unwrap();
        let v: Value = serde_json::from_str(r#"{"model":"m","prompt":"x","n":2}"#).unwrap();
        let err = completions_to_chat(&v).unwrap_err();
        assert_eq!(err.status, 400);
        assert!(err.message.contains("n > 1"), "{}", err.message);
    }
    #[test]
    fn embeddings_and_images_validation() {
        assert_eq!(Format::Embeddings.path(), "/embeddings");
        assert_eq!(Format::Images.path(), "/images/generations");
        for body in [
            r#"{"model":"m","input":"hello"}"#,
            r#"{"model":"m","input":["a","b"],"dimensions":128}"#,
            r#"{"model":"m","input":[[1,2],[3,4]]}"#,
        ] {
            Envelope::parse(body)
                .unwrap()
                .validate_embeddings()
                .unwrap();
        }
        for body in [
            r#"{"model":"m"}"#,
            r#"{"model":"m","input":""}"#,
            r#"{"model":"m","input":[]}"#,
            r#"{"model":"m","input":"x","dimensions":0}"#,
            r#"{"model":"m","input":"x","stream":true}"#,
        ] {
            assert_eq!(
                Envelope::parse(body)
                    .unwrap()
                    .validate_embeddings()
                    .unwrap_err()
                    .status,
                400,
                "{body}"
            );
        }
        Envelope::parse(r#"{"model":"m","prompt":"a cat"}"#)
            .unwrap()
            .validate_images()
            .unwrap();
        for body in [
            r#"{"model":"m"}"#,
            r#"{"model":"m","prompt":""}"#,
            r#"{"model":"m","prompt":5}"#,
            r#"{"model":"m","prompt":"x","stream":true}"#,
        ] {
            assert_eq!(
                Envelope::parse(body)
                    .unwrap()
                    .validate_images()
                    .unwrap_err()
                    .status,
                400,
                "{body}"
            );
        }
    }
    #[test]
    #[ignore = "profiling scenario; run: cargo test --release --lib profiling_ -- --ignored --nocapture"]
    fn profiling_near_translate_limit() {
        use std::{hint::black_box, time::Instant};
        let filler = "x".repeat(250_000);
        let messages = json!({"model":"m","max_tokens":64,"messages":[{"role":"user","content":filler},{"role":"assistant","content":"ok"},{"role":"user","content":"continue"}]});
        assert!(messages.to_string().len() <= 262_144);
        let start = Instant::now();
        let mut sink = 0usize;
        for _ in 0..200 {
            let chat = request_to_chat(black_box(&messages), Format::Messages).unwrap();
            let out = chat_to_request(&chat, Format::Responses).unwrap();
            sink += out.to_string().len();
        }
        println!(
            "profiling translate Messages->Responses near 256 KiB: 200 iterations in {:?} (sink={sink})",
            start.elapsed()
        );
        let completions = json!({"model":"m","prompt":filler,"max_tokens":64});
        assert!(completions.to_string().len() <= 262_144);
        let start = Instant::now();
        let mut sink = 0usize;
        for _ in 0..200 {
            let chat = completions_to_chat(black_box(&completions)).unwrap();
            let out = chat_to_request(&chat, Format::Messages).unwrap();
            sink += out.to_string().len();
        }
        println!(
            "profiling translate Completions->Messages near 256 KiB: 200 iterations in {:?} (sink={sink})",
            start.elapsed()
        );
    }
}
