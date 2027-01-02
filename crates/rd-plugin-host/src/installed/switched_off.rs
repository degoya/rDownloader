//! Which switched-off plugin would take a link (RD-1790-02).
//!
//! A plugin that is switched off is not loaded and its provider is not registered, so its links
//! look like links no plugin knows. Only the installed manifests can tell the two apart.

use anyhow::Result;
use rd_provider_registry::{WildcardApex, host_pattern_matches};

use crate::{PluginInstaller, PluginType, VersionRole};

impl PluginInstaller {
    /// The display name of a switched-off plugin that names `host` itself. One that takes every
    /// link, as a multihoster does, is not meant: nobody has it for this host.
    ///
    /// # Errors
    ///
    /// When the plugin folder cannot be read.
    pub async fn switched_off_for_host(&self, host: &str) -> Result<Option<String>> {
        let host = host.to_ascii_lowercase();
        Ok(self
            .verified_contents()
            .await?
            .iter()
            .filter(|package| package.role == VersionRole::Default)
            .map(|package| &package.manifest)
            .filter(|manifest| manifest.plugin_type == PluginType::Resolver)
            .filter(|manifest| self.is_disabled(&manifest.id.to_string()))
            .find(|manifest| {
                let aliases = manifest
                    .provider
                    .iter()
                    .flat_map(|provider| provider.host_aliases.iter().map(|(alias, _)| alias));
                manifest
                    .match_domains
                    .iter()
                    .chain(aliases)
                    .any(|pattern| host_pattern_matches(pattern, &host, WildcardApex::Excluded))
            })
            .map(|manifest| manifest.name.clone()))
    }
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::SigningKey;

    use crate::installed::tests::{installer_with, signed_archive_with};

    /// Installed and switched off: named for its own hosts, and for nobody else's.
    #[tokio::test]
    async fn a_switched_off_plugin_is_named_for_its_own_hosts_only() {
        let directory = tempfile::tempdir().expect("tempdir");
        let signing = SigningKey::from_bytes(&[21_u8; 32]);
        let installer = installer_with(&signing, directory.path());
        let id = install(&installer, &signing, r#"["files.test", "*.files.test"]"#).await;
        for host in ["files.test", "WWW.files.test", "other.test"] {
            let named = installer.switched_off_for_host(host).await.expect("ask");
            assert_eq!(named, None, "{host}: the plugin is on");
        }

        installer.set_disabled([id]);
        for (host, expected) in [
            ("files.test", Some("Fixture")),
            ("WWW.files.test", Some("Fixture")),
            ("evilfiles.test", None),
            ("other.test", None),
        ] {
            let named = installer.switched_off_for_host(host).await.expect("ask");
            assert_eq!(named.as_deref(), expected, "{host}");
        }
    }

    #[tokio::test]
    async fn a_switched_off_multihoster_is_not_the_plugin_for_a_host() {
        let directory = tempfile::tempdir().expect("tempdir");
        let signing = SigningKey::from_bytes(&[22_u8; 32]);
        let installer = installer_with(&signing, directory.path());
        let id = install(&installer, &signing, r#"["*"]"#).await;
        installer.set_disabled([id]);
        let named = installer.switched_off_for_host("files.test").await;
        assert_eq!(named.expect("ask"), None);
    }

    async fn install(
        installer: &crate::PluginInstaller,
        signing: &SigningKey,
        match_domains: &str,
    ) -> String {
        let (archive, _) = signed_archive_with(signing, &[], |manifest| {
            format!("match_domains = {match_domains}\n{manifest}")
        });
        installer.install_bytes(archive).await.expect("install");
        let installed = installer.list_installed().await.expect("list");
        installed[0].id.to_string()
    }
}
