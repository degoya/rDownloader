//! premium.to resolver: multihoster JSON API (`api.premium.to/api/2`), premium account with a
//! user id and an API key.
//!
//! Unlike the other multihosters rDownloader bundles, premium.to does not hand out a generated
//! direct link: `getfile.php` is the download endpoint and streams the file itself. The resolver
//! therefore answers with that endpoint (`?link=<original URL>`) and the transfer engine
//! attaches `userid` and `apikey` to every request, through the provider row's query transfer
//! authentication — see `manifest.toml`, and `api.rs` for the API shapes and error codes.
//!
//! `resolve()` checks the account's hosters catalogue and remaining traffic before it hands the
//! queue an address. Whether the file itself exists and how large it is can only be learned from
//! `getfile.php`, which the transfer engine calls; a per-file refusal there arrives as an error
//! page rather than as a resolver failure.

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
