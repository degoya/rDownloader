//! What the contract modules share beyond `tests/common/` (RD-1280-05): the storage harness the
//! five cloud drives run their common cases through, the one table every fixture directory's
//! credential check reads, and the bundled manifests as their packages carry them.
//!
//! `common/` holds records and constants; this holds cases. A case here runs a real component
//! from a row of a table, and the module that owns the provider names the test, so a filter or
//! a failure still points at the provider: `dropbox_contract::two_flows_in_the_same_moment_*`.

pub mod fixtures;
pub mod storage;

/// Every bundled plugin's manifest as its package carries it: a source may leave its domains to
/// the packager, which derives them from `match_domains` (RD-1560-39), so each is completed
/// before it is parsed. What startup registers its provider rows from.
pub fn bundled_manifests() -> Vec<rd_plugin_host::PluginManifest> {
    let root = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR at run time"),
    )
    .join("../../plugins");
    std::fs::read_dir(root)
        .expect("read plugins")
        .filter_map(Result::ok)
        .map(|entry| entry.path().join("manifest.toml"))
        .filter(|path| path.is_file())
        .map(|path| {
            let text = std::fs::read_to_string(&path).expect("manifest");
            let text = rd_plugin_host::complete_manifest(&text, None, None)
                .unwrap_or_else(|error| panic!("{}: {error:#}", path.display()));
            toml::from_str(&text).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
        })
        .collect()
}
