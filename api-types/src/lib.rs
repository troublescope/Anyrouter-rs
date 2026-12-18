//! Stable request and response shapes for the admin API.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CreateGatewayKey {
    pub label: String,
    pub policy: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PatchGatewayKey {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<Option<String>>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct GatewayKey {
    pub id: i64,
    pub label: String,
    pub prefix: String,
    pub policy: String,
    pub enabled: bool,
    pub expires_at: Option<i64>,
    pub created_at: i64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CreatedGatewayKey {
    #[serde(flatten)]
    pub metadata: GatewayKey,
    /// Present only in create and rotate responses.
    pub key: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BulkDeleteGatewayKeys {
    pub ids: Vec<i64>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct BulkDeleteResult {
    pub ok: bool,
    pub deleted: usize,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CreateProviderKey {
    pub label: String,
    pub value: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ProviderKey {
    pub label: String,
    pub masked: String,
    #[serde(default)]
    pub enabled: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gateway_key_request_round_trips_through_json() {
        let request = CreateGatewayKey {
            label: "phone".into(),
            policy: "default".into(),
            expires_at: Some("2030-01-01T00:00:00Z".into()),
        };
        let encoded = serde_json::to_string(&request).unwrap();
        assert_eq!(
            serde_json::from_str::<CreateGatewayKey>(&encoded).unwrap(),
            request
        );
    }

    #[test]
    fn omitted_patch_fields_stay_omitted() {
        let patch = PatchGatewayKey {
            enabled: Some(false),
            policy: None,
            expires_at: None,
        };
        let value = serde_json::to_value(patch).unwrap();
        assert_eq!(value, serde_json::json!({"enabled": false}));
    }
}
