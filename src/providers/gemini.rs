use crate::error::{ApiError, Result};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub fn request(chat: &Value) -> Result<Value> {
    let mut contents = Vec::new();
    let mut system = Vec::new();
    let mut calls = BTreeMap::new();
    for m in chat["messages"]
        .as_array()
        .ok_or_else(|| ApiError::new(400, "messages must be an array"))?
    {
        let mut parts = Vec::new();
        if let Some(s) = m["content"].as_str().filter(|s| !s.is_empty()) {
            parts.push(json!({"text":s}));
        }
        if let Some(a) = m["content"].as_array() {
            for b in a {
                if b["type"] == "text" {
                    parts.push(json!({"text":b["text"]}));
                }
                if b["type"] == "image_url" {
                    let u = b["image_url"]["url"].as_str().unwrap_or("");
                    if let Some((mime, data)) = u
                        .strip_prefix("data:")
                        .and_then(|u| u.split_once(";base64,"))
                    {
                        parts.push(json!({"inlineData":{"mimeType":mime,"data":data}}));
                    } else {
                        parts.push(json!({"fileData":{"fileUri":u}}));
                    }
                }
            }
        }
        if m["role"] == "system" || m["role"] == "developer" {
            system.extend(parts);
            continue;
        }
        if let Some(a) = m["tool_calls"].as_array() {
            for c in a {
                calls.insert(
                    c["id"].as_str().unwrap_or("").to_owned(),
                    c["function"]["name"].clone(),
                );
                let args: Value =
                    serde_json::from_str(c["function"]["arguments"].as_str().unwrap_or("{}"))
                        .map_err(|_| ApiError::new(400, "Invalid tool arguments"))?;
                parts.push(
                    json!({"functionCall":{"id":c["id"],"name":c["function"]["name"],"args":args}}),
                );
            }
        }
        if m["role"] == "tool" {
            let id = m["tool_call_id"].as_str().unwrap_or("");
            let name = calls
                .get(id)
                .ok_or_else(|| ApiError::new(400, "Tool result has no matching tool call"))?;
            parts = vec![
                json!({"functionResponse":{"id":id,"name":name,"response":{"result":m["content"]}}}),
            ];
        }
        contents.push(
            json!({"role":if m["role"] == "assistant" {"model"} else {"user"},"parts":parts}),
        );
    }
    let mut out = json!({"contents":contents,"generationConfig":{}});
    if !system.is_empty() {
        out["systemInstruction"] = json!({"parts":system});
    }
    for (src, dst) in [
        ("temperature", "temperature"),
        ("top_p", "topP"),
        ("max_tokens", "maxOutputTokens"),
        ("max_completion_tokens", "maxOutputTokens"),
        ("stop", "stopSequences"),
    ] {
        if let Some(v) = chat.get(src) {
            out["generationConfig"][dst] = v.clone();
        }
    }
    if let Some(tools) = chat["tools"].as_array().filter(|a| !a.is_empty()) {
        out["tools"] = json!([{"functionDeclarations":tools.iter().map(|t|json!({"name":t["function"]["name"],"description":t["function"]["description"],"parameters":t["function"]["parameters"]})).collect::<Vec<_>>()}]);
    }
    if let Some(choice) = chat.get("tool_choice") {
        let mode = match choice.as_str() {
            Some("none") => "NONE",
            Some("required") => "ANY",
            _ if choice.is_object() => "ANY",
            _ => "AUTO",
        };
        out["toolConfig"] = json!({"functionCallingConfig":{"mode":mode}});
        if choice.is_object() {
            out["toolConfig"]["functionCallingConfig"]["allowedFunctionNames"] =
                json!([choice["function"]["name"]]);
        }
    }
    Ok(out)
}

pub fn response(v: &Value) -> Result<Value> {
    let v = v.get("response").unwrap_or(v);
    if v.get("error").is_some_and(|e| !e.is_null()) {
        return Err(ApiError::new(502, "Gemini returned an error"));
    }
    let candidate = v["candidates"]
        .as_array()
        .and_then(|a| a.first())
        .ok_or_else(|| ApiError::new(502, "Gemini returned no candidates"))?;
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut tools = Vec::new();
    if let Some(parts) = candidate["content"]["parts"].as_array() {
        for (i, p) in parts.iter().enumerate() {
            if let Some(t) = p["text"].as_str() {
                if p["thought"] == true {
                    reasoning.push_str(t)
                } else {
                    text.push_str(t)
                }
            }
            if let Some(f) = p.get("functionCall") {
                tools.push(json!({"id":f["id"].as_str().map(str::to_owned).unwrap_or_else(||format!("call_{i}")),"type":"function","function":{"name":f["name"],"arguments":f.get("args").unwrap_or(&json!({})).to_string()}}));
            }
        }
    }
    let mut message = json!({"role":"assistant","content":text});
    if !reasoning.is_empty() {
        message["reasoning_content"] = json!(reasoning);
    }
    if !tools.is_empty() {
        message["tool_calls"] = json!(tools);
    }
    let usage = &v["usageMetadata"];
    let input = usage["promptTokenCount"].as_u64().unwrap_or(0);
    let output = usage["candidatesTokenCount"]
        .as_u64()
        .unwrap_or(0)
        .saturating_add(usage["thoughtsTokenCount"].as_u64().unwrap_or(0));
    let finish = if !tools.is_empty() {
        "tool_calls"
    } else {
        match candidate["finishReason"].as_str() {
            Some("MAX_TOKENS") => "length",
            Some("SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT") => "content_filter",
            _ => "stop",
        }
    };
    Ok(
        json!({"id":v["responseId"].as_str().unwrap_or("chatcmpl-gateway"),"model":v["modelVersion"],"object":"chat.completion","choices":[{"index":0,"message":message,"finish_reason":finish}],"usage":{"prompt_tokens":input,"completion_tokens":output,"total_tokens":usage["totalTokenCount"].as_u64().unwrap_or(input.saturating_add(output)),"prompt_tokens_details":{"cached_tokens":usage["cachedContentTokenCount"].as_u64().unwrap_or(0)}}}),
    )
}

pub fn antigravity(
    request: Value,
    model: &str,
    project: &str,
    session: &str,
    request_id: &str,
) -> Value {
    json!({"project":project,"model":model,"userAgent":"antigravity","requestId":request_id,"request":{
        "contents":request["contents"],"generationConfig":request["generationConfig"],"systemInstruction":request["systemInstruction"],"tools":request["tools"],"toolConfig":request["toolConfig"],"sessionId":session
    }})
}
