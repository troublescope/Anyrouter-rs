use crate::{
    error::{ApiError, Result},
    translate::{self, Format},
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};

pub const MAX_FRAME: usize = 262_144;
#[derive(Debug)]
pub struct Event {
    pub name: String,
    pub data: String,
    pub raw: Vec<u8>,
}
#[derive(Default)]
pub struct Parser {
    buffer: Vec<u8>,
}
impl Parser {
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<Event>> {
        if self.buffer.len().saturating_add(bytes.len()) > 1_048_576 {
            return Err(ApiError::new(502, "Upstream SSE chunk too large"));
        }
        self.buffer.extend_from_slice(bytes);
        let mut out = Vec::new();
        let mut consumed = 0;
        loop {
            let b = &self.buffer[consumed..];
            let mut end = None;
            for i in 0..b.len() {
                if b[i] == b'\n' && b.get(i + 1) == Some(&b'\n') {
                    end = Some(i + 2);
                    break;
                }
                if b[i] == b'\r'
                    && b.get(i + 1) == Some(&b'\n')
                    && b.get(i + 2) == Some(&b'\r')
                    && b.get(i + 3) == Some(&b'\n')
                {
                    end = Some(i + 4);
                    break;
                }
                if b[i] == b'\r' && b.get(i + 1) == Some(&b'\r') {
                    end = Some(i + 2);
                    break;
                }
            }
            let Some(end) = end else { break };
            if end > MAX_FRAME {
                return Err(ApiError::new(502, "Upstream SSE frame too large"));
            }
            let raw = b[..end].to_vec();
            let s =
                std::str::from_utf8(&raw).map_err(|_| ApiError::new(502, "Invalid SSE UTF-8"))?;
            let mut name = String::new();
            let mut data = Vec::new();
            for line in s.split(['\r', '\n']) {
                if let Some(d) = line.strip_prefix("data:") {
                    data.push(d.strip_prefix(' ').unwrap_or(d));
                }
                if let Some(n) = line.strip_prefix("event:") {
                    name = n.trim().into();
                }
            }
            let data = data.join("\n");
            out.push(Event { name, data, raw });
            consumed += end;
        }
        self.buffer.drain(..consumed);
        if self.buffer.len() > MAX_FRAME {
            return Err(ApiError::new(502, "Upstream SSE frame too large"));
        }
        Ok(out)
    }
    pub fn at_boundary(&self) -> bool {
        self.buffer.is_empty()
    }
}
pub fn sse(v: &Value) -> Vec<u8> {
    format!("data: {v}\n\n").into_bytes()
}
pub fn named(name: &str, mut v: Value) -> Vec<u8> {
    v["type"] = json!(name);
    format!("event: {name}\ndata: {v}\n\n").into_bytes()
}

/// Reassemble chat chunks (from a forced-stream upstream) into one completion,
/// mirroring the TypeScript executor's collectStreamCompletion.
pub fn collect_chat_completion(chunks: &[Value], model: &str) -> Result<Value> {
    use std::collections::BTreeMap;
    let incomplete = || ApiError::new(502, "stream_incomplete: forced stream did not complete");
    let mut id: Option<String> = None;
    let mut created: Option<Value> = None;
    let mut content = String::new();
    let mut reasoning = String::new();
    let mut finish: Option<String> = None;
    let mut usage: Option<Value> = None;
    let mut tools: BTreeMap<i64, (Option<String>, String, String)> = BTreeMap::new();
    let mut retained = 0usize;
    for chunk in chunks {
        if chunk.get("error").is_some_and(|e| !e.is_null()) {
            return Err(incomplete());
        }
        if id.is_none() {
            id = chunk["id"].as_str().map(str::to_owned);
        }
        if created.is_none() {
            created = chunk.get("created").cloned();
        }
        if let Some(u) = chunk.get("usage").filter(|u| u.is_object()) {
            let mut merged = usage.take().unwrap_or_else(|| json!({}));
            for (k, v) in u.as_object().unwrap() {
                merged[k] = v.clone();
            }
            usage = Some(merged);
        }
        let Some(choice) = chunk["choices"].as_array().and_then(|a| a.first()) else {
            continue;
        };
        if let Some(f) = choice["finish_reason"].as_str() {
            finish = Some(f.to_owned());
        }
        let delta = &choice["delta"];
        retained = retained.saturating_add(delta.to_string().len());
        if retained > 1_048_576 {
            return Err(ApiError::new(502, "Forced-stream completion exceeds limit"));
        }
        if let Some(s) = delta["content"].as_str() {
            content.push_str(s);
        }
        if let Some(s) = delta["reasoning_content"].as_str() {
            reasoning.push_str(s);
        } else if let Some(s) = delta["reasoning"].as_str() {
            reasoning.push_str(s);
        }
        if let Some(calls) = delta["tool_calls"].as_array() {
            for t in calls {
                let Some(index) = t["index"].as_i64() else {
                    continue;
                };
                if tools.len() >= 128 && !tools.contains_key(&index) {
                    return Err(ApiError::new(502, "Too many stream tool calls"));
                }
                let entry = tools
                    .entry(index)
                    .or_insert_with(|| (None, String::new(), String::new()));
                if let Some(tid) = t["id"].as_str() {
                    entry.0 = Some(tid.to_owned());
                }
                if let Some(name) = t["function"]["name"].as_str() {
                    entry.1 = name.to_owned();
                }
                if let Some(args) = t["function"]["arguments"].as_str() {
                    entry.2.push_str(args);
                }
            }
        }
        if content.len() + reasoning.len() > 8 * 1024 * 1024 {
            return Err(ApiError::new(502, "Forced-stream completion exceeds limit"));
        }
    }
    let Some(id) = id else {
        return Err(incomplete());
    };
    if finish.is_none() {
        return Err(incomplete());
    }
    let calls: Vec<Value> = tools
        .into_values()
        .map(|(tid, name, args)| {
            let mut call = json!({"type":"function","function":{"name":name,"arguments":args}});
            if let Some(tid) = tid {
                call["id"] = json!(tid);
            }
            call
        })
        .collect();
    let mut message = json!({
        "role":"assistant",
        "content": if content.is_empty() && !calls.is_empty() { Value::Null } else { json!(content) },
    });
    if !reasoning.is_empty() {
        message["reasoning_content"] = json!(reasoning);
    }
    if !calls.is_empty() {
        message["tool_calls"] = json!(calls);
    }
    let finish_reason = finish.unwrap_or_else(|| "stop".to_owned());
    let mut out = json!({"id":id,"object":"chat.completion","model":model,"choices":[{"index":0,"message":message,"finish_reason":finish_reason}]});
    if let Some(created) = created {
        out["created"] = created;
    }
    if let Some(usage) = usage {
        out["usage"] = usage;
    }
    Ok(out)
}

fn normalize_reasoning(part: &mut Value) {
    if part["reasoning"].is_string() {
        if !part["reasoning_content"].is_string() {
            part["reasoning_content"] = part["reasoning"].clone();
        }
        if let Some(object) = part.as_object_mut() {
            object.remove("reasoning");
        }
    }
}

#[derive(Default)]
struct Tool {
    index: usize,
    id: String,
    name: String,
    args: String,
    started: bool,
}
pub struct Codec {
    from: Format,
    to: Format,
    model: String,
    id: String,
    parser: Parser,
    queue: VecDeque<Vec<u8>>,
    tools: BTreeMap<usize, Tool>,
    input_tools: BTreeMap<usize, usize>,
    next_tool: usize,
    next_block: usize,
    open_text: Option<(usize, bool)>,
    started: bool,
    terminal: bool,
    finished: bool,
    agentrouter: bool,
    reason: String,
    usage: Value,
    output: Vec<Value>,
    sequence: u64,
    retained: usize,
}
impl Codec {
    pub fn new(from: Format, to: Format, model: &str) -> Self {
        Self {
            from,
            to,
            model: model.into(),
            id: "gateway".into(),
            parser: Parser::default(),
            queue: VecDeque::new(),
            tools: BTreeMap::new(),
            input_tools: BTreeMap::new(),
            next_tool: 0,
            next_block: 0,
            open_text: None,
            started: false,
            terminal: false,
            finished: false,
            agentrouter: false,
            reason: "stop".into(),
            usage: Value::Null,
            output: Vec::new(),
            sequence: 0,
            retained: 0,
        }
    }
    pub fn pop(&mut self) -> Option<Vec<u8>> {
        self.queue.pop_front()
    }
    pub fn finished(&self) -> bool {
        self.finished && self.queue.is_empty()
    }
    pub fn feed(&mut self, bytes: &[u8]) -> Result<()> {
        if self.finished {
            return Ok(());
        }
        for e in self.parser.feed(bytes)? {
            if self.finished {
                break;
            }
            if e.data.is_empty() {
                continue;
            }
            if e.data == "[DONE]" {
                if !self.terminal {
                    return Err(ApiError::new(
                        502,
                        "stream_incomplete: missing terminal event",
                    ));
                }
                self.finish()?;
                continue;
            }
            let v: Value = serde_json::from_str(&e.data)
                .map_err(|_| ApiError::new(502, "Invalid upstream SSE JSON"))?;
            if !v.is_object() {
                return Err(ApiError::new(502, "Invalid upstream SSE object"));
            }
            if v.get("error").is_some_and(|e| !e.is_null())
                || e.name == "error"
                || v["type"] == "error"
                || v["type"] == "response.failed"
            {
                let status = v
                    .pointer("/error/status")
                    .or(v.pointer("/error/code"))
                    .and_then(Value::as_u64)
                    .filter(|n| (400..=599).contains(n))
                    .unwrap_or(502) as u16;
                return Err(ApiError::new(status, "Upstream stream error"));
            }
            if self.from == self.to && self.from == Format::Messages {
                let kind = v["type"].as_str().unwrap_or(&e.name);
                if kind == "ping" {
                    continue;
                }
                if kind == "message_start" {
                    self.started = true;
                }
                if kind == "message_stop" {
                    self.terminal = true;
                    self.finished = true;
                }
                if self.started {
                    self.queue.push_back(e.raw);
                }
                continue;
            }
            if self.from == self.to && self.from == Format::Responses {
                let kind = v["type"].as_str().unwrap_or(&e.name);
                if kind == "response.created" {
                    self.started = true;
                }
                if matches!(kind, "response.completed" | "response.incomplete") {
                    self.terminal = true;
                    self.finished = true;
                }
                if self.started {
                    self.queue.push_back(e.raw);
                }
                continue;
            }
            let chunks = self.to_chat_chunks(&v, &e.name)?;
            for chunk in chunks {
                self.emit_chat(chunk)?;
            }
        }
        Ok(())
    }
    pub fn eof(&mut self) -> Result<()> {
        if !self.parser.at_boundary() || !self.terminal || !self.started {
            return Err(ApiError::new(
                502,
                "stream_incomplete: upstream ended early",
            ));
        }
        if !self.finished {
            self.finish()?;
        }
        Ok(())
    }
    fn chunk(&self, delta: Value, finish: Value) -> Value {
        json!({"id":self.id,"object":"chat.completion.chunk","model":self.model,"choices":[{"index":0,"delta":delta,"finish_reason":finish}]})
    }
    fn to_chat_chunks(&mut self, v: &Value, event: &str) -> Result<Vec<Value>> {
        match self.from {
            Format::Completions => {
                if !v["choices"]
                    .as_array()
                    .is_some_and(|a| a.iter().all(Value::is_object))
                {
                    return Err(ApiError::new(502, "Invalid completion stream chunk"));
                }
                if let Some(id) = v["id"].as_str() {
                    self.id = id.into();
                }
                if let Some(u) = v.get("usage").filter(|v| !v.is_null()) {
                    self.usage = u.clone();
                }
                if v["choices"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|c| c["finish_reason"].is_string())
                {
                    self.terminal = true;
                }
                let mut v = v.clone();
                v["model"] = json!(self.model);
                Ok(vec![v])
            }
            Format::Chat => {
                if !v["choices"]
                    .as_array()
                    .is_some_and(|a| a.iter().all(Value::is_object))
                {
                    return Err(ApiError::new(502, "Invalid chat stream chunk"));
                }
                if let Some(id) = v["id"].as_str() {
                    self.id = id.into();
                }
                if let Some(u) = v.get("usage").filter(|v| !v.is_null()) {
                    self.usage = u.clone();
                }
                if v["choices"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|c| c["finish_reason"].is_string())
                {
                    self.terminal = true;
                }
                let mut v = v.clone();
                v["model"] = json!(self.model);
                if self.agentrouter {
                    if let Some(choices) = v["choices"].as_array_mut() {
                        for choice in choices {
                            normalize_reasoning(&mut choice["delta"]);
                        }
                    }
                }
                Ok(vec![v])
            }
            Format::Embeddings | Format::Images => Err(ApiError::new(
                400,
                "Streaming is not supported for this format",
            )),
            Format::Messages => {
                let kind = v["type"].as_str().unwrap_or(event);
                let index = v["index"].as_u64().unwrap_or(0) as usize;
                let mut delta = json!({});
                let mut finish = Value::Null;
                match kind {
                    "message_start" => {
                        self.id = v["message"]["id"].as_str().unwrap_or("gateway").into();
                        self.usage = json!({"prompt_tokens":v["message"]["usage"]["input_tokens"].as_u64().unwrap_or(0),"completion_tokens":0});
                        delta["role"] = json!("assistant");
                    }
                    "content_block_start" => {
                        let b = &v["content_block"];
                        if b["type"] == "tool_use" {
                            if self.next_tool >= 128 {
                                return Err(ApiError::new(502, "Too many stream tool calls"));
                            }
                            let i = self.next_tool;
                            self.next_tool += 1;
                            self.input_tools.insert(index, i);
                            let args = if b["input"].as_object().is_some_and(|o| !o.is_empty()) {
                                b["input"].to_string()
                            } else {
                                String::new()
                            };
                            delta["tool_calls"] = json!([{"index":i,"id":b["id"],"type":"function","function":{"name":b["name"],"arguments":args}}]);
                        } else if b["type"] == "text" {
                            delta["content"] = b["text"].clone();
                        } else if b["type"] == "thinking" {
                            delta["reasoning_content"] = b["thinking"].clone();
                        }
                    }
                    "content_block_delta" => {
                        let d = &v["delta"];
                        match d["type"].as_str() {
                            Some("text_delta") => delta["content"] = d["text"].clone(),
                            Some("thinking_delta") => {
                                delta["reasoning_content"] = d["thinking"].clone()
                            }
                            Some("input_json_delta") => {
                                let i = self.input_tools.get(&index).ok_or_else(|| {
                                    ApiError::new(502, "Unknown tool block index")
                                })?;
                                delta["tool_calls"] =
                                    json!([{"index":i,"function":{"arguments":d["partial_json"]}}]);
                            }
                            _ => return Ok(vec![]),
                        }
                    }
                    "message_delta" => {
                        self.reason = translate::stop_to_chat(
                            v["delta"]["stop_reason"].as_str().unwrap_or("end_turn"),
                        )
                        .into();
                        if let Some(output) = v["usage"]["output_tokens"].as_u64() {
                            self.usage["completion_tokens"] = json!(output);
                        }
                        finish = json!(self.reason);
                    }
                    "message_stop" => {
                        self.terminal = true;
                        self.finish()?;
                        return Ok(vec![]);
                    }
                    _ => return Ok(vec![]),
                }
                Ok(vec![self.chunk(delta, finish)])
            }
            Format::Gemini => {
                let data = v.get("response").unwrap_or(v);
                let chat = crate::providers::gemini::response(v)?;
                if data.get("usageMetadata").is_some() {
                    self.usage = chat["usage"].clone();
                }
                let mut delta = chat["choices"][0]["message"].clone();
                if let Some(calls) = delta["tool_calls"].as_array_mut() {
                    for t in calls {
                        if self.next_tool >= 128 {
                            return Err(ApiError::new(502, "Too many stream tool calls"));
                        }
                        t["index"] = json!(self.next_tool);
                        t["id"] = json!(format!("call_{}", self.next_tool));
                        self.next_tool += 1;
                    }
                }
                let terminal = data["candidates"][0]["finishReason"]
                    .as_str()
                    .is_some_and(|s| s != "FINISH_REASON_UNSPECIFIED");
                let finish = if terminal {
                    self.terminal = true;
                    chat["choices"][0]["finish_reason"].clone()
                } else {
                    Value::Null
                };
                Ok(vec![self.chunk(delta, finish)])
            }
            Format::Responses => {
                let kind = v["type"].as_str().unwrap_or(event);
                let mut delta = json!({});
                let mut finish = Value::Null;
                let index = v["output_index"].as_u64().unwrap_or(0) as usize;
                match kind {
                    "response.created" => {
                        self.id = v["response"]["id"].as_str().unwrap_or("gateway").into();
                        delta["role"] = json!("assistant");
                    }
                    "response.output_text.delta" => delta["content"] = v["delta"].clone(),
                    "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                        delta["reasoning_content"] = v["delta"].clone()
                    }
                    "response.output_item.added" if v["item"]["type"] == "function_call" => {
                        if self.next_tool >= 128 {
                            return Err(ApiError::new(502, "Too many stream tool calls"));
                        }
                        let i = self.next_tool;
                        self.next_tool += 1;
                        self.input_tools.insert(index, i);
                        delta["tool_calls"] = json!([{"index":i,"id":v["item"]["call_id"],"type":"function","function":{"name":v["item"]["name"],"arguments":v["item"]["arguments"].as_str().unwrap_or("")}}]);
                    }
                    "response.function_call_arguments.delta" => {
                        let i = self
                            .input_tools
                            .get(&index)
                            .ok_or_else(|| ApiError::new(502, "Unknown Responses tool index"))?;
                        delta["tool_calls"] =
                            json!([{"index":i,"function":{"arguments":v["delta"]}}]);
                    }
                    "response.completed" | "response.incomplete" => {
                        self.terminal = true;
                        let u = &v["response"]["usage"];
                        self.usage = json!({"prompt_tokens":u["input_tokens"],"completion_tokens":u["output_tokens"],"total_tokens":u["total_tokens"]});
                        finish = json!(if kind == "response.incomplete" {
                            "length"
                        } else if self.next_tool > 0 {
                            "tool_calls"
                        } else {
                            "stop"
                        });
                    }
                    _ => return Ok(vec![]),
                }
                let chunk = self.chunk(delta, finish);
                if self.terminal {
                    self.emit_chat(chunk)?;
                    self.finish()?;
                    Ok(vec![])
                } else {
                    Ok(vec![chunk])
                }
            }
        }
    }
    fn event(&mut self, name: &str, mut v: Value) {
        if self.to == Format::Responses {
            v["sequence_number"] = json!(self.sequence);
            self.sequence += 1;
        }
        self.queue.push_back(named(name, v));
    }
    fn emit_chat(&mut self, mut chunk: Value) -> Result<()> {
        // Usage-only chunks have no choice; usage was already captured by the decoder.
        if chunk["choices"].as_array().is_none_or(|a| a.is_empty()) {
            return Ok(());
        }
        if self.to == Format::Chat {
            if chunk["choices"].as_array().is_some_and(|a| !a.is_empty()) {
                self.started = true;
                self.queue.push_back(sse(&chunk));
            }
            return Ok(());
        }
        if self.to == Format::Completions {
            self.started = true;
            if self.from == Format::Completions {
                self.queue.push_back(sse(&chunk));
                return Ok(());
            }
            let choice = chunk["choices"][0].clone();
            let finish = match choice["finish_reason"].as_str() {
                Some("tool_calls" | "function_call") => json!("stop"),
                Some(s) => json!(s),
                None => Value::Null,
            };
            let id = chunk["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(&self.id)
                .to_owned();
            let mut out = json!({"id":id,"object":"text_completion","model":self.model,"choices":[{"index":0,"text":translate::text(&choice["delta"]["content"]),"finish_reason":finish}]});
            if let Some(created) = chunk.get("created") {
                out["created"] = created.clone();
            }
            self.queue.push_back(sse(&out));
            return Ok(());
        }
        if !self.started {
            self.started = true;
            if self.to == Format::Messages {
                self.event("message_start",json!({"message":{"id":format!("msg_{}",self.id),"type":"message","role":"assistant","model":self.model,"content":[],"stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":self.usage["prompt_tokens"].as_u64().unwrap_or(0),"output_tokens":0}}}));
            } else {
                self.event("response.created",json!({"response":{"id":format!("resp_{}",self.id),"object":"response","model":self.model,"status":"in_progress","output":[]}}));
            }
        }
        let Some(choice) = chunk["choices"]
            .as_array_mut()
            .and_then(|choices| choices.first_mut())
        else {
            return Ok(());
        };
        if let Some(s) = choice["finish_reason"].as_str() {
            self.reason = s.into();
        }
        let d = &choice["delta"];
        for (key, thinking) in [("reasoning_content", true), ("content", false)] {
            if let Some(s) = d[key].as_str().filter(|s| !s.is_empty()) {
                self.text(s, thinking)?;
            }
        }
        if let Some(calls) = d["tool_calls"].as_array() {
            for c in calls {
                let i = c["index"]
                    .as_u64()
                    .ok_or_else(|| ApiError::new(502, "Tool call index missing"))?
                    as usize;
                if self.tools.len() >= 128 && !self.tools.contains_key(&i) {
                    return Err(ApiError::new(502, "Too many stream tool calls"));
                }
                let mut t = self.tools.remove(&i).unwrap_or_default();
                if let Some(id) = c["id"].as_str() {
                    self.retain(id.len())?;
                    t.id = id.into();
                }
                if let Some(name) = c["function"]["name"].as_str() {
                    self.retain(name.len())?;
                    t.name.push_str(name);
                }
                let args = c["function"]["arguments"].as_str().unwrap_or("");
                self.retain(args.len())?;
                t.args.push_str(args);
                if !t.started && !t.name.is_empty() {
                    self.close_text();
                    t.index = if self.to == Format::Messages {
                        let n = self.next_block;
                        self.next_block += 1;
                        n
                    } else {
                        self.output.len()
                    };
                    t.started = true;
                    if t.id.is_empty() {
                        t.id = format!("call_{i}");
                    }
                    if self.to == Format::Messages {
                        self.event("content_block_start",json!({"index":t.index,"content_block":{"type":"tool_use","id":t.id,"name":t.name,"input":{}}}));
                    } else {
                        let item = json!({"type":"function_call","id":format!("fc_{}",t.id),"call_id":t.id,"name":t.name,"arguments":"","status":"in_progress"});
                        self.output.push(item.clone());
                        self.event(
                            "response.output_item.added",
                            json!({"output_index":t.index,"item":item}),
                        );
                    }
                    if !t.args.is_empty() {
                        self.tool_delta(&t, &t.args);
                    }
                } else if t.started && !args.is_empty() {
                    self.tool_delta(&t, args);
                }
                if matches!(self.to, Format::Messages | Format::Responses) && t.started {
                    t.args.clear();
                }
                self.tools.insert(i, t);
            }
        }
        Ok(())
    }
    fn retain(&mut self, n: usize) -> Result<()> {
        self.retained += n;
        if self.retained > 1_048_576 {
            Err(ApiError::new(
                502,
                "Translated response retention limit exceeded",
            ))
        } else {
            Ok(())
        }
    }
    fn tool_delta(&mut self, t: &Tool, args: &str) {
        if self.to == Format::Messages {
            self.event(
                "content_block_delta",
                json!({"index":t.index,"delta":{"type":"input_json_delta","partial_json":args}}),
            );
        } else {
            if let Value::String(cur) = &mut self.output[t.index]["arguments"] {
                cur.push_str(args);
            }
            self.event(
                "response.function_call_arguments.delta",
                json!({"item_id":format!("fc_{}",t.id),"output_index":t.index,"delta":args}),
            );
        }
    }
    fn close_text(&mut self) {
        if self.to == Format::Messages {
            if let Some((i, _)) = self.open_text.take() {
                self.event("content_block_stop", json!({"index":i}));
            }
        }
    }
    fn text(&mut self, s: &str, thinking: bool) -> Result<()> {
        if self.to == Format::Messages {
            if self.open_text.is_none_or(|(_, t)| t != thinking) {
                self.close_text();
                let i = self.next_block;
                self.next_block += 1;
                self.open_text = Some((i, thinking));
                let block = if thinking {
                    json!({"type":"thinking","thinking":"","signature":""})
                } else {
                    json!({"type":"text","text":""})
                };
                self.event(
                    "content_block_start",
                    json!({"index":i,"content_block":block}),
                );
            }
            let (i, _) = self.open_text.unwrap();
            let d = if thinking {
                json!({"type":"thinking_delta","thinking":s})
            } else {
                json!({"type":"text_delta","text":s})
            };
            self.event("content_block_delta", json!({"index":i,"delta":d}));
        } else {
            self.retain(s.len())?;
            if self.open_text.is_none_or(|(_, t)| t != thinking) {
                if self.output.len() >= 4096 {
                    return Err(ApiError::new(502, "Too many translated output items"));
                }
                let i = self.output.len();
                self.open_text = Some((i, thinking));
                let item = if thinking {
                    json!({"type":"reasoning","id":format!("rs_{i}"),"summary":[{"type":"summary_text","text":""}],"status":"in_progress"})
                } else {
                    json!({"type":"message","id":format!("msg_{i}"),"role":"assistant","status":"in_progress","content":[{"type":"output_text","text":"","annotations":[]}]})
                };
                self.output.push(item.clone());
                self.event(
                    "response.output_item.added",
                    json!({"output_index":i,"item":item}),
                );
                if !thinking {
                    self.event("response.content_part.added",json!({"output_index":i,"item_id":format!("msg_{i}"),"content_index":0,"part":{"type":"output_text","text":"","annotations":[]}}));
                }
            }
            let (i, _) = self.open_text.unwrap();
            let field = if thinking { "summary" } else { "content" };
            if let Value::String(cur) = &mut self.output[i][field][0]["text"] {
                cur.push_str(s);
            }
            let name = if thinking {
                "response.reasoning_summary_text.delta"
            } else {
                "response.output_text.delta"
            };
            self.event(name,json!({"output_index":i,"item_id":self.output[i]["id"],"content_index":0,"summary_index":0,"delta":s}));
        }
        Ok(())
    }
    fn finish(&mut self) -> Result<()> {
        if self.finished {
            return Ok(());
        }
        if !self.started || !self.terminal {
            return Err(ApiError::new(502, "stream_incomplete"));
        }
        if self.to == Format::Chat {
            if !self.usage.is_null() {
                let mut chunk = self.chunk(json!({}), Value::Null);
                chunk["choices"] = json!([]);
                chunk["usage"] = self.usage.clone();
                self.queue.push_back(sse(&chunk));
            }
            self.queue.push_back(b"data: [DONE]\n\n".to_vec());
        } else if self.to == Format::Completions {
            if !self.usage.is_null() {
                let chunk = json!({"id":self.id,"object":"text_completion","model":self.model,"choices":[],"usage":self.usage.clone()});
                self.queue.push_back(sse(&chunk));
            }
            self.queue.push_back(b"data: [DONE]\n\n".to_vec());
        } else if self.to == Format::Messages {
            self.close_text();
            let indices: Vec<_> = self.tools.values().map(|t| (t.index, t.started)).collect();
            for (index, started) in indices {
                if !started {
                    return Err(ApiError::new(502, "Missing tool name"));
                }
                self.event("content_block_stop", json!({"index":index}));
            }
            self.event("message_delta",json!({"delta":{"stop_reason":translate::stop_to_messages(&self.reason),"stop_sequence":null},"usage":{"input_tokens":self.usage["prompt_tokens"].as_u64().unwrap_or(0),"output_tokens":self.usage["completion_tokens"].as_u64().unwrap_or(0)}}));
            self.event("message_stop", json!({}));
        } else {
            let status = if self.reason == "length" {
                "incomplete"
            } else {
                "completed"
            };
            for i in 0..self.output.len() {
                self.output[i]["status"] = json!(status);
                let item = self.output[i].clone();
                if item["type"] == "message" {
                    self.event("response.output_text.done",json!({"output_index":i,"item_id":item["id"],"content_index":0,"text":item["content"][0]["text"]}));
                    self.event("response.content_part.done",json!({"output_index":i,"item_id":item["id"],"content_index":0,"part":item["content"][0]}));
                } else if item["type"] == "function_call" {
                    self.event("response.function_call_arguments.done",json!({"output_index":i,"item_id":item["id"],"name":item["name"],"arguments":item["arguments"]}));
                }
                self.event(
                    "response.output_item.done",
                    json!({"output_index":i,"item":item}),
                );
            }
            self.event(&format!("response.{status}"),json!({"response":{"id":format!("resp_{}",self.id),"object":"response","model":self.model,"status":status,"output":self.output,"usage":{"input_tokens":self.usage["prompt_tokens"].as_u64().unwrap_or(0),"output_tokens":self.usage["completion_tokens"].as_u64().unwrap_or(0),"total_tokens":self.usage["total_tokens"].as_u64().unwrap_or(0)},"error":null}}));
        }
        self.finished = true;
        Ok(())
    }
    pub fn error(&mut self, err: &ApiError) {
        self.queue.clear();
        let body = err.body(self.to);
        self.queue.push_back(
            if self.to == Format::Chat || self.to == Format::Completions {
                sse(&body)
            } else {
                named("error", body)
            },
        );
        self.finished = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unbounded_tool_metadata_and_malformed_streams() {
        let mut codec = Codec::new(Format::Chat, Format::Responses, "m");
        let name = "n".repeat(100_000);
        for i in 0..10 {
            codec.feed(&sse(&json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":name}}]}}]}))).unwrap();
            while codec.pop().is_some() {}
            assert_eq!(codec.retained, (i + 1) * name.len());
        }
        assert!(codec.feed(&sse(&json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":name}}]}}]}))).is_err());
        for from in [Format::Messages, Format::Responses] {
            let mut codec = Codec::new(from, Format::Chat, "m");
            for i in 0..128 {
                let value = if from == Format::Messages {
                    json!({"type":"content_block_start","index":i,"content_block":{"type":"tool_use","id":"t","name":"f"}})
                } else {
                    json!({"type":"response.output_item.added","output_index":i,"item":{"type":"function_call","call_id":"t","name":"f"}})
                };
                codec.feed(&sse(&value)).unwrap();
                while codec.pop().is_some() {}
            }
            assert_eq!(codec.input_tools.len(), 128);
            let extra = if from == Format::Messages {
                json!({"type":"content_block_start","index":128,"content_block":{"type":"tool_use"}})
            } else {
                json!({"type":"response.output_item.added","output_index":128,"item":{"type":"function_call"}})
            };
            assert!(codec.feed(&sse(&extra)).is_err());
        }
        for value in [json!([]), json!(1), json!({"choices":[7]})] {
            let mut codec = Codec::new(Format::Chat, Format::Chat, "m");
            assert!(codec.feed(&sse(&value)).is_err());
        }
    }
    fn drain(c: &mut Codec) -> String {
        let mut s = String::new();
        while let Some(b) = c.pop() {
            s.push_str(std::str::from_utf8(&b).unwrap());
        }
        s
    }
    #[test]
    fn utf8_split_crlf_multiline() {
        let mut p = Parser::default();
        let b = "data: {\"text\":\"🤖\"}\r\n\r\n".as_bytes();
        let mut events = vec![];
        for x in b {
            events.extend(p.feed(&[*x]).unwrap());
        }
        assert_eq!(events.len(), 1);
        assert!(events[0].data.contains("🤖"));
        assert!(p.at_boundary());
    }
    #[test]
    fn usage_reasoning_tool_indices_and_done() {
        let mut c = Codec::new(Format::Messages, Format::Chat, "p/m");
        for v in [
            json!({"type":"message_start","message":{"id":"m","usage":{"input_tokens":5}}}),
            json!({"type":"content_block_start","index":3,"content_block":{"type":"tool_use","id":"t","name":"f","input":{}}}),
            json!({"type":"content_block_delta","index":3,"delta":{"type":"input_json_delta","partial_json":"{}"}}),
            json!({"type":"content_block_delta","index":4,"delta":{"type":"thinking_delta","thinking":"hmm"}}),
            json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":7}}),
            json!({"type":"message_stop"}),
        ] {
            c.feed(&sse(&v)).unwrap();
        }
        let out = drain(&mut c);
        assert!(out.contains("\"index\":0"));
        assert!(out.contains("reasoning_content"));
        assert!(out.contains("\"completion_tokens\":7"));
        assert!(out.ends_with("data: [DONE]\n\n"));
    }
    #[test]
    fn premature_eof_never_success() {
        let mut c = Codec::new(Format::Chat, Format::Chat, "m");
        c.feed(&sse(&json!({"id":"x","choices":[{"index":0,"delta":{"content":"hi"},"finish_reason":null}]}))).unwrap();
        assert!(c.eof().is_err());
        assert!(!drain(&mut c).contains("[DONE]"));
    }
    #[test]
    fn translated_usage_only_chunk() {
        for to in [Format::Messages, Format::Responses] {
            let mut c = Codec::new(Format::Chat, to, "m");
            for v in [
                json!({"choices":[{"index":0,"delta":{"content":"hello"},"finish_reason":null}]}),
                json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}),
                json!({"choices":[],"usage":{"prompt_tokens":2,"completion_tokens":3,"total_tokens":5}}),
            ] {
                c.feed(&sse(&v)).unwrap();
            }
            c.feed(b"data: [DONE]\n\n").unwrap();
            let out = drain(&mut c);
            assert!(out.contains("\"output_tokens\":3"));
            assert!(out.contains(if to == Format::Messages {
                "message_stop"
            } else {
                "response.completed"
            }));
        }
    }
    #[test]
    fn native_anthropic_preserved() {
        let mut c = Codec::new(Format::Messages, Format::Messages, "m");
        let b=b"event: message_start\ndata: {\"type\":\"message_start\", \"message\":{}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
        c.feed(b).unwrap();
        assert_eq!(drain(&mut c).as_bytes(), b);
    }
    #[test]
    fn native_responses_preserves_unknown_events() {
        let mut c = Codec::new(Format::Responses, Format::Responses, "m");
        let b=b"event: response.created\ndata: {\"type\":\"response.created\"}\n\nevent: response.vendor\ndata: {\"type\":\"response.vendor\",\"signature\":\"keep\"}\n\nevent: response.completed\ndata: {\"type\":\"response.completed\"}\n\n";
        c.feed(b).unwrap();
        assert_eq!(drain(&mut c).as_bytes(), b);
        assert!(c.finished());
    }
    #[test]
    fn completions_translated_and_native_streams() {
        let mut c = Codec::new(Format::Messages, Format::Completions, "p/m");
        for v in [
            json!({"type":"message_start","message":{"id":"m1","usage":{"input_tokens":5}}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hel"}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"lo"}}),
            json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":7}}),
            json!({"type":"message_stop"}),
        ] {
            c.feed(&sse(&v)).unwrap();
        }
        let out = drain(&mut c);
        assert!(out.contains("\"object\":\"text_completion\""), "{out}");
        assert!(out.contains("\"text\":\"hel\""), "{out}");
        assert!(out.contains("\"text\":\"lo\""), "{out}");
        assert!(out.contains("\"finish_reason\":\"stop\""), "{out}");
        assert!(out.contains("\"prompt_tokens\":5"), "{out}");
        assert!(!out.contains("\"delta\""), "{out}");
        assert!(out.ends_with("data: [DONE]\n\n"), "{out}");
        let mut c = Codec::new(Format::Chat, Format::Completions, "p/m");
        for v in [
            json!({"id":"x","choices":[{"index":0,"delta":{"content":"hi","reasoning_content":"secret"},"finish_reason":null}]}),
            json!({"id":"x","choices":[{"index":0,"delta":{},"finish_reason":"length"}]}),
            json!({"id":"x","choices":[],"usage":{"prompt_tokens":2,"completion_tokens":1,"total_tokens":3}}),
        ] {
            c.feed(&sse(&v)).unwrap();
        }
        c.feed(b"data: [DONE]\n\n").unwrap();
        let out = drain(&mut c);
        assert!(out.contains("\"text\":\"hi\""), "{out}");
        assert!(out.contains("\"finish_reason\":\"length\""), "{out}");
        assert!(out.contains("\"total_tokens\":3"), "{out}");
        assert!(!out.contains("secret"), "{out}");
        assert!(out.ends_with("data: [DONE]\n\n"), "{out}");
        let mut c = Codec::new(Format::Completions, Format::Completions, "alias");
        for v in [
            json!({"id":"cmpl-9","object":"text_completion","model":"upstream","vendor":{"keep":1},"choices":[{"index":0,"text":"hey","finish_reason":null}]}),
            json!({"id":"cmpl-9","object":"text_completion","model":"upstream","choices":[{"index":0,"text":"","finish_reason":"stop"}]}),
            json!({"id":"cmpl-9","object":"text_completion","model":"upstream","choices":[],"usage":{"prompt_tokens":2,"completion_tokens":1,"total_tokens":3}}),
        ] {
            c.feed(&sse(&v)).unwrap();
        }
        c.feed(b"data: [DONE]\n\n").unwrap();
        let out = drain(&mut c);
        assert!(out.contains("\"text\":\"hey\""), "{out}");
        assert!(out.contains("\"keep\":1"), "{out}");
        assert!(out.contains("\"model\":\"alias\""), "{out}");
        assert!(!out.contains("\"model\":\"upstream\""), "{out}");
        assert_eq!(out.matches("[DONE]").count(), 1, "{out}");
        assert!(out.ends_with("data: [DONE]\n\n"), "{out}");
    }
    #[test]
    fn chat_to_messages_and_responses() {
        for f in [Format::Messages, Format::Responses] {
            let mut c = Codec::new(Format::Chat, f, "m");
            for v in [
                json!({"id":"x","choices":[{"index":0,"delta":{"reasoning_content":"think","content":"hi"},"finish_reason":null}]}),
                json!({"id":"x","choices":[{"index":0,"delta":{"tool_calls":[{"index":2,"id":"t","function":{"name":"f","arguments":"{"}}]},"finish_reason":null}]}),
                json!({"id":"x","choices":[{"index":0,"delta":{"tool_calls":[{"index":2,"function":{"arguments":"}"}}]},"finish_reason":"tool_calls"}]}),
            ] {
                c.feed(&sse(&v)).unwrap();
            }
            c.feed(b"data: [DONE]\n\n").unwrap();
            let out = drain(&mut c);
            assert!(out.contains("think"));
            assert!(out.contains(if f == Format::Messages {
                "message_stop"
            } else {
                "response.completed"
            }));
        }
    }
    #[test]
    fn collect_chat_completion_assembles_forced_stream() {
        let chunks = vec![
            json!({"id":"c1","created":7,"choices":[{"index":0,"delta":{"content":"he","reasoning":"thi"},"finish_reason":null}]}),
            json!({"id":"c1","choices":[{"index":0,"delta":{"content":"llo","tool_calls":[{"index":0,"id":"t1","function":{"name":"f","arguments":"{"}}]},"finish_reason":null}]}),
            json!({"id":"c1","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"}"}}]},"finish_reason":"tool_calls"}]}),
            json!({"id":"c1","choices":[],"usage":{"prompt_tokens":2,"completion_tokens":3}}),
        ];
        let out = collect_chat_completion(&chunks, "alias").unwrap();
        assert_eq!(out["id"], "c1");
        assert_eq!(out["created"], 7);
        assert_eq!(out["model"], "alias");
        assert_eq!(out["choices"][0]["message"]["content"], "hello");
        assert_eq!(out["choices"][0]["message"]["reasoning_content"], "thi");
        assert_eq!(out["choices"][0]["message"]["tool_calls"][0]["id"], "t1");
        assert_eq!(
            out["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"],
            "{}"
        );
        assert_eq!(out["choices"][0]["finish_reason"], "tool_calls");
        assert_eq!(out["usage"]["completion_tokens"], 3);
        assert!(collect_chat_completion(&chunks[..2], "m").is_err());
        assert!(collect_chat_completion(&[json!({"error":{"message":"x"}})], "m").is_err());
        let mut c = Codec::new(Format::Chat, Format::Chat, "m");
        c.agentrouter = true;
        c.feed(&sse(&json!({"id":"x","choices":[{"index":0,"delta":{"reasoning":"because","content":"hi"},"finish_reason":"stop"}]}))).unwrap();
        c.feed(b"data: [DONE]\n\n").unwrap();
        let out = drain(&mut c);
        assert!(out.contains("\"reasoning_content\":\"because\""), "{out}");
        assert!(!out.contains("\"reasoning\":\"because\""), "{out}");
    }
    #[test]
    #[ignore = "profiling scenario; run: cargo test --release --lib profiling_ -- --ignored --nocapture"]
    fn profiling_long_responses_aggregation() {
        use std::{hint::black_box, time::Instant};
        let piece = "x".repeat(512);
        let mut frames = Vec::with_capacity(1025);
        for _ in 0..1024 {
            frames.push(sse(
                &json!({"id":"x","choices":[{"index":0,"delta":{"content":piece},"finish_reason":null}]}),
            ));
        }
        frames.push(sse(
            &json!({"id":"x","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}),
        ));
        let start = Instant::now();
        let mut c = Codec::new(Format::Chat, Format::Responses, "m");
        for frame in black_box(&frames) {
            c.feed(frame).unwrap();
        }
        c.feed(b"data: [DONE]\n\n").unwrap();
        let out = drain(&mut c);
        let elapsed = start.elapsed();
        assert!(out.contains("response.completed"), "missing terminal event");
        let aggregated = "x".repeat(512 * 1024);
        assert!(
            out.contains(&aggregated),
            "aggregated text missing or short"
        );
        println!(
            "profiling aggregate Chat->Responses 1024x512B deltas: 1 request in {elapsed:?} (output {} bytes)",
            out.len()
        );
    }
}

#[cfg(target_arch = "wasm32")]
pub mod relay {
    use super::*;
    use crate::limiter::BodyPermit;
    use futures_util::{Stream, StreamExt};
    use std::{
        pin::Pin,
        task::{Context, Poll},
        time::Duration,
    };
    use worker::{ByteStream, Delay};
    pub struct Relay {
        upstream: ByteStream,
        codec: Codec,
        ping: Pin<Box<Delay>>,
        guard: Option<BodyPermit>,
        ended: bool,
    }
    impl Relay {
        pub async fn prepare(
            upstream: ByteStream,
            from: Format,
            to: Format,
            model: &str,
            agentrouter: bool,
        ) -> Result<Self> {
            let mut codec = Codec::new(from, to, model);
            codec.agentrouter = agentrouter;
            let mut r = Self {
                upstream,
                codec,
                ping: Box::pin(Delay::from(Duration::from_secs(15))),
                guard: None,
                ended: false,
            };
            loop {
                let next = r.upstream.next().await;
                match next {
                    Some(Ok(bytes)) => r.codec.feed(&bytes)?,
                    Some(Err(_)) => {
                        return Err(ApiError::new(502, "Upstream stream network error"));
                    }
                    None => {
                        r.codec.eof()?;
                    }
                }
                if !r.codec.queue.is_empty() {
                    return Ok(r);
                }
            }
        }
        pub fn hold(&mut self, p: BodyPermit) {
            self.guard = Some(p);
        }
    }
    impl Stream for Relay {
        type Item = worker::Result<Vec<u8>>;
        fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            use std::future::Future;
            let r = self.get_mut();
            if let Some(b) = r.codec.pop() {
                return Poll::Ready(Some(Ok(b)));
            }
            if r.ended || r.codec.finished() {
                r.guard.take();
                return Poll::Ready(None);
            }
            for _ in 0..16 {
                match Pin::new(&mut r.upstream).poll_next(cx) {
                    Poll::Ready(Some(Ok(bytes))) => {
                        r.ping = Box::pin(Delay::from(Duration::from_secs(15)));
                        if let Err(e) = r.codec.feed(&bytes) {
                            r.codec.error(&e);
                            r.ended = true;
                        }
                    }
                    Poll::Ready(Some(Err(_))) => {
                        r.codec
                            .error(&ApiError::new(502, "stream_incomplete: network error"));
                        r.ended = true;
                    }
                    Poll::Ready(None) => {
                        if let Err(e) = r.codec.eof() {
                            r.codec.error(&e);
                        }
                        r.ended = true;
                    }
                    Poll::Pending => {
                        if r.ping.as_mut().poll(cx).is_ready() {
                            r.ping = Box::pin(Delay::from(Duration::from_secs(15)));
                            return Poll::Ready(Some(Ok(b": keep-alive\n\n".to_vec())));
                        }
                        return Poll::Pending;
                    }
                }
                if let Some(b) = r.codec.pop() {
                    return Poll::Ready(Some(Ok(b)));
                }
                if r.ended || r.codec.finished() {
                    r.guard.take();
                    return Poll::Ready(None);
                }
            }
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
}
