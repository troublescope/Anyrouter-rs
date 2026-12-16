use serde_json::Value;

// Port of the FreePi CLI-shaped identifiers from the TypeScript adapter:
// a stable turn id per user message prefix and a stable session id per account.
fn cyrb53(s: &str, seed: i32) -> u64 {
    let mut h1: i32 = 0xdeadbeefu32 as i32 ^ seed;
    let mut h2: i32 = 0x41c6ce57u32 as i32 ^ seed;
    for c in s.chars() {
        let code = c as i32;
        h1 = (h1 ^ code).wrapping_mul(2654435761u32 as i32);
        h2 = (h2 ^ code).wrapping_mul(1597334677u32 as i32);
    }
    h1 = ((h1 ^ ((h1 as u32 >> 13) as i32)) as i32).wrapping_mul(2654435761u32 as i32);
    h2 = ((h2 ^ ((h2 as u32 >> 16) as i32)) as i32).wrapping_mul(1597334677u32 as i32);
    ((h2 as u32 & 2097151) as u64) + (h1 as u32 as u64)
}

fn fingerprint(value: &str) -> String {
    format!("{:x}{:x}", cyrb53(value, 0), cyrb53(value, 1))
}

pub fn uuid_from_hash(input: &str) -> String {
    let mut hex = format!(
        "{}{}",
        fingerprint(input),
        fingerprint(&format!(":{input}"))
    );
    while hex.len() < 32 {
        hex.push('0');
    }
    let hex = &hex[..32];
    let digit = (hex.as_bytes()[16] as char).to_digit(16).unwrap_or(0) as usize;
    let variant = "89ab".chars().nth(digit % 4).unwrap();
    format!(
        "{}-{}-4{}-{}{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[13..16],
        variant,
        &hex[17..20],
        &hex[20..32]
    )
}

pub fn turn_id(messages: &Value) -> String {
    let Some(items) = messages.as_array() else {
        return uuid_from_hash("[]");
    };
    let last_user = items
        .iter()
        .rposition(|m| m["role"] == "user")
        .unwrap_or(items.len().saturating_sub(1));
    let prefix = Value::Array(items[..=last_user.min(items.len().saturating_sub(1))].to_vec());
    uuid_from_hash(&serde_json::to_string(&prefix).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn assert_uuid_shape(s: &str) {
        assert_eq!(s.len(), 36, "{s}");
        assert_eq!(&s[8..9], "-");
        assert_eq!(&s[13..14], "-");
        assert_eq!(&s[14..15], "4");
        assert_eq!(&s[18..19], "-");
        assert_eq!(&s[23..24], "-");
        assert!("89ab".contains(&s[19..20]), "{s}");
    }

    #[test]
    fn turn_id_stable_across_tool_followups() {
        let first = json!([{"role":"user","content":"hi"}]);
        let followup = json!([{"role":"user","content":"hi"},{"role":"assistant","content":null,"tool_calls":[{"id":"c1"}]},{"role":"tool","tool_call_id":"c1","content":"result"}]);
        assert_eq!(turn_id(&first), turn_id(&followup));
        let next = json!([{"role":"user","content":"hi"},{"role":"assistant","content":"ok"},{"role":"user","content":"again"}]);
        assert_ne!(turn_id(&first), turn_id(&next));
        assert_uuid_shape(&turn_id(&first));
        assert_uuid_shape(&uuid_from_hash("provider:123:0"));
    }
}
