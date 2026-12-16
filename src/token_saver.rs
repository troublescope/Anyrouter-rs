use serde_json::Value;
pub const KEEP: usize = 8192;
fn compress(s: &mut String) {
    if s.len() <= KEEP * 2 {
        return;
    }
    // Opaque data, JSON documents, and diffs must remain replayable.
    let trimmed = s.trim_start();
    if trimmed.starts_with(['{', '['])
        || s.contains(";base64,")
        || s.contains("-----BEGIN ")
        || s.lines()
            .any(|l| l.starts_with("@@") || l.starts_with("diff "))
        || !s.contains(char::is_whitespace)
    {
        return;
    }
    let original = s.len();
    let mut end = KEEP;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    let mut start = original - KEEP / 2;
    while !s.is_char_boundary(start) {
        start += 1;
    }
    let tail = s[start..].to_owned();
    s.truncate(end);
    s.push_str(&format!("\n[tool result truncated: {original} bytes]\n"));
    s.push_str(&tail);
}

pub fn raw(body: String) -> crate::error::Result<String> {
    use serde_json::value::RawValue;
    use std::collections::BTreeMap;
    fn walk<'a>(
        node: &'a RawValue,
        depth: usize,
        edits: &mut Vec<(&'a str, String)>,
    ) -> crate::error::Result<()> {
        if depth > 6 {
            return Ok(());
        }
        let s = node.get();
        if s.starts_with('[') {
            let nodes: Vec<&RawValue> = serde_json::from_str(s)
                .map_err(|_| crate::error::ApiError::new(400, "Invalid JSON"))?;
            for n in nodes {
                walk(n, depth + 1, edits)?;
            }
        } else if s.starts_with('{') {
            let fields: BTreeMap<&str, &RawValue> = serde_json::from_str(s)
                .map_err(|_| crate::error::ApiError::new(400, "Invalid JSON"))?;
            let tool = fields.get("role").is_some_and(|v| v.get() == "\"tool\"")
                || fields.get("type").is_some_and(|v| {
                    ["\"tool_result\"", "\"function_call_output\""].contains(&v.get())
                });
            if tool {
                if let Some(content) = fields.get("content").or(fields.get("output")) {
                    if content.get().starts_with('"') && content.get().len() > KEEP * 2 {
                        let mut text: String = serde_json::from_str(content.get())
                            .map_err(|_| crate::error::ApiError::new(400, "Invalid tool result"))?;
                        let old = text.len();
                        compress(&mut text);
                        if text.len() < old {
                            edits.push((content.get(), serde_json::to_string(&text).unwrap()));
                        }
                    } else if content.get().starts_with('[') {
                        let blocks: Vec<&RawValue> =
                            serde_json::from_str(content.get()).map_err(|_| {
                                crate::error::ApiError::new(400, "Invalid tool result blocks")
                            })?;
                        for b in blocks {
                            let block: BTreeMap<&str, &RawValue> = serde_json::from_str(b.get())
                                .map_err(|_| {
                                    crate::error::ApiError::new(400, "Invalid tool result block")
                                })?;
                            if block.get("type").is_some_and(|v| v.get() == "\"text\"") {
                                if let Some(t) =
                                    block.get("text").filter(|t| t.get().len() > KEEP * 2)
                                {
                                    let mut text: String =
                                        serde_json::from_str(t.get()).map_err(|_| {
                                            crate::error::ApiError::new(400, "Invalid text block")
                                        })?;
                                    let old = text.len();
                                    compress(&mut text);
                                    if text.len() < old {
                                        edits
                                            .push((t.get(), serde_json::to_string(&text).unwrap()));
                                    }
                                }
                            }
                        }
                    }
                }
            } else {
                for name in ["messages", "content", "input"] {
                    if let Some(v) = fields.get(name) {
                        if v.get().starts_with(['[', '{']) {
                            walk(v, depth + 1, edits)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
    let root: &RawValue = serde_json::from_str(&body)
        .map_err(|_| crate::error::ApiError::new(400, "Invalid JSON"))?;
    let mut edits = Vec::new();
    walk(root, 0, &mut edits)?;
    if edits.is_empty() {
        return Ok(body);
    }
    edits.sort_by_key(|(raw, _)| raw.as_ptr() as usize);
    let mut out = String::with_capacity(body.len());
    let mut start = 0;
    for (raw, replacement) in edits {
        let offset = raw.as_ptr() as usize - body.as_ptr() as usize;
        out.push_str(&body[start..offset]);
        out.push_str(&replacement);
        start = offset + raw.len();
    }
    out.push_str(&body[start..]);
    Ok(out)
}
pub fn apply(v: &mut Value) {
    match v {
        Value::Array(a) => {
            for v in a {
                apply(v);
            }
        }
        Value::Object(o) => {
            let field = if o.get("role").and_then(Value::as_str) == Some("tool")
                || o.get("type").and_then(Value::as_str) == Some("tool_result")
            {
                Some("content")
            } else if o.get("type").and_then(Value::as_str) == Some("function_call_output") {
                Some("output")
            } else {
                None
            };
            if let Some(field) = field {
                if let Some(Value::String(s)) = o.get_mut(field) {
                    compress(s);
                }
                if let Some(Value::Array(a)) = o.get_mut(field) {
                    for b in a {
                        if let Some(Value::String(s)) = b.get_mut("text") {
                            compress(s);
                        }
                    }
                }
            }
            for v in o.values_mut() {
                if v.is_array() || v.is_object() {
                    apply(v);
                }
            }
        }
        _ => {}
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_tool_results_and_unicode_safe() {
        let s = "🤖 ".repeat(6400);
        let mut v = serde_json::json!({"messages":[{"role":"user","content":s},{"role":"tool","content":s,"tool_call_id":"c"}]});
        apply(&mut v);
        assert_eq!(v["messages"][0]["content"].as_str().unwrap().len(), 32000);
        assert!(v["messages"][1]["content"].as_str().unwrap().len() < 16000);
        assert_eq!(v["messages"][1]["tool_call_id"], "c");
    }
    #[test]
    fn raw_preserves_user_text_and_unknown_fields() {
        let text = "a long tool log line\n".repeat(2000);
        let body=serde_json::json!({"model":"m","messages":[{"role":"user","content":text},{"role":"tool","content":text,"tool_call_id":"call"}],"vendor":{"signature":"keep"}}).to_string();
        let compressed: Value = serde_json::from_str(&raw(body).unwrap()).unwrap();
        assert_eq!(compressed["messages"][0]["content"], text);
        assert_eq!(compressed["vendor"]["signature"], "keep");
        assert!(compressed["messages"][1]["content"].as_str().unwrap().len() < 16000);
    }
}
