pub mod admin;
pub mod admin_ui;
pub mod auth;
pub mod config;
pub mod error;
pub mod gateway_keys;
pub mod limiter;
#[cfg(target_arch = "wasm32")]
mod provider_keys;
pub mod providers;
pub mod router;
pub mod stream;
pub mod token_saver;
pub mod translate;

#[cfg(target_arch = "wasm32")]
mod runtime;

#[cfg(target_arch = "wasm32")]
#[worker::event(fetch)]
async fn fetch(
    req: worker::Request,
    env: worker::Env,
    _ctx: worker::Context,
) -> worker::Result<worker::Response> {
    runtime::fetch(req, env).await
}
