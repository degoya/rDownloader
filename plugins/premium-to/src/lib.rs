//! Premium.to resolver: a multihoster whose API takes the user ID and the API key with every
//! call and delivers the file itself instead of handing out a link (RD-1630-08).
//!
//! Built from the published description, <https://premium.to/API.html>; the download confirmed
//! with a real account by a user on 2026-12-23. `api.rs` lists what the description leaves open.

pub(crate) mod api;
mod messages;
mod resolver;

/// This plugin's own packaging manifest: the single authority for its identity, domains and
/// capability grants. The native build reads it from here, the component build gets the same
/// file out of the package the host installed, so neither can describe the plugin differently.
#[cfg(not(target_arch = "wasm32"))]
pub const MANIFEST: &str = include_str!("../manifest.toml");

#[cfg(not(target_arch = "wasm32"))]
mod native;

#[cfg(target_arch = "wasm32")]
mod guest;

#[cfg(not(target_arch = "wasm32"))]
pub use native::PremiumToResolver;
