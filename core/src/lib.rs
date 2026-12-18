//! Runtime-neutral interfaces shared by the native and Workers adapters.
//!
//! This crate deliberately contains no runtime implementation. Adapters provide
//! network, storage, time, cryptography, secrets, and background execution.

use std::{future::Future, pin::Pin};

use bytes::Bytes;
use futures::Stream;

pub type GatewayResult<T> = Result<T, GatewayError>;
#[cfg(target_arch = "wasm32")]
pub type ByteStream = Pin<Box<dyn Stream<Item = GatewayResult<Bytes>> + 'static>>;
#[cfg(not(target_arch = "wasm32"))]
pub type ByteStream = Pin<Box<dyn Stream<Item = GatewayResult<Bytes>> + Send + 'static>>;
#[cfg(target_arch = "wasm32")]
pub type BackgroundTask = Pin<Box<dyn Future<Output = ()> + 'static>>;
#[cfg(not(target_arch = "wasm32"))]
pub type BackgroundTask = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GatewayError {
    pub status: u16,
    pub message: String,
}

impl GatewayError {
    #[must_use]
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Bytes>,
    pub timeout_ms: u64,
}

pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: ByteStream,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoreEntry {
    pub key: String,
    pub value: Bytes,
    pub expires_at_ms: Option<u64>,
}

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
pub trait HttpClient {
    async fn send(&self, request: HttpRequest) -> GatewayResult<HttpResponse>;
}

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
pub trait Store {
    async fn get(&self, key: &str) -> GatewayResult<Option<StoreEntry>>;
    async fn put(&self, key: &str, value: Bytes, ttl_ms: Option<u64>) -> GatewayResult<()>;
    async fn delete(&self, key: &str) -> GatewayResult<()>;
    async fn list(&self, prefix: &str) -> GatewayResult<Vec<StoreEntry>>;

    /// Atomically increments a counter whose lifetime is at least `ttl_ms`.
    async fn increment(&self, key: &str, ttl_ms: u64) -> GatewayResult<u64>;

    /// Atomically replaces a value only when it matches `expected`.
    async fn compare_exchange(
        &self,
        key: &str,
        expected: Option<Bytes>,
        replacement: Option<Bytes>,
        ttl_ms: Option<u64>,
    ) -> GatewayResult<bool>;
}

pub trait ConfigStore: Store {}
pub trait StatsStore: Store {}

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
pub trait Clock {
    fn now_ms(&self) -> u64;
    async fn sleep(&self, duration_ms: u64);
}

pub trait Crypto {
    fn random_bytes(&self, output: &mut [u8]) -> GatewayResult<()>;
    fn sha256(&self, input: &[u8]) -> GatewayResult<[u8; 32]>;
    fn hmac_sha256(&self, key: &[u8], input: &[u8]) -> GatewayResult<[u8; 32]>;
    fn aes_gcm_encrypt(
        &self,
        key: &[u8],
        nonce: &[u8],
        aad: &[u8],
        plaintext: &[u8],
    ) -> GatewayResult<Vec<u8>>;
    fn aes_gcm_decrypt(
        &self,
        key: &[u8],
        nonce: &[u8],
        aad: &[u8],
        ciphertext: &[u8],
    ) -> GatewayResult<Vec<u8>>;
}

pub trait Secrets {
    fn get(&self, binding_name: &str) -> GatewayResult<String>;
}

pub trait Background {
    fn spawn(&self, task: BackgroundTask);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send<T: Send>() {}

    #[test]
    fn request_and_store_types_are_send() {
        assert_send::<HttpRequest>();
        assert_send::<StoreEntry>();
        assert_send::<GatewayError>();
    }
}
