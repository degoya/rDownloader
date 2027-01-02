//! Native `Resolver` implementation.
//!
//! Nothing but metadata and conversions, written by `plugin_common::native_resolver!` (the
//! same struct and delegating methods for every plugin, RD-191-07): the protocol logic lives in
//! `crate::resolver` and is the same code the WebAssembly component runs.

plugin_common::native_resolver!(
    /// Provider implementation that runs against a native or Component host adapter.
    RealDebridResolver
);

#[cfg(test)]
#[path = "native/link_check_tests.rs"]
mod link_check_tests;
#[cfg(test)]
#[path = "native/tests.rs"]
mod tests;
