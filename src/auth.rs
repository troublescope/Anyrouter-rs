use crate::{
    config::GatewayKey,
    error::{ApiError, Result},
};

pub fn credential<'a>(authorization: Option<&'a str>, api_key: Option<&'a str>) -> Result<&'a str> {
    let bearer = authorization.and_then(|s| {
        s.get(..7)
            .filter(|p| p.eq_ignore_ascii_case("bearer "))
            .map(|_| &s[7..])
    });
    if authorization.is_some() && bearer.is_none() {
        return Err(ApiError::new(401, "Invalid authorization scheme"));
    }
    match (bearer, api_key) {
        (Some(a), Some(b)) if !constant_eq(a, b) => {
            Err(ApiError::new(401, "Conflicting credentials"))
        }
        (Some(k), _) | (_, Some(k)) if !k.is_empty() && k.len() <= 512 => Ok(k),
        _ => Err(ApiError::new(401, "API key required")),
    }
}

pub fn constant_eq(a: &str, b: &str) -> bool {
    if a.len() > 512 || b.len() > 512 {
        return false;
    }
    let mut difference = a.len() ^ b.len();
    for i in 0..512 {
        difference |= (a.as_bytes().get(i).copied().unwrap_or(0)
            ^ b.as_bytes().get(i).copied().unwrap_or(0)) as usize;
    }
    difference == 0
}

pub fn allowed(key: &GatewayKey, requested: &str, resolved: &str) -> bool {
    key.allowed_models.is_empty()
        || key
            .allowed_models
            .iter()
            .any(|m| m == requested || m == resolved)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dual_headers() {
        assert_eq!(credential(Some("Bearer abc"), None).unwrap(), "abc");
        assert_eq!(credential(None, Some("abc")).unwrap(), "abc");
        assert!(credential(Some("Bearer a"), Some("b")).is_err());
        assert!(!constant_eq("secret", "secreu"));
    }
}
