//! Which names in an answer are a piece of a download address (RD-1650-28).
//!
//! Asked for rows whose answer carries a name and no address -- a package, a search hit, a remote
//! job -- by their ids: nothing about the origin of a name is stored, the addresses still are.

use anyhow::Result;
use rd_core::AddressNames;

use crate::Database;

impl Database {
    /// The addresses of the downloads, packages, LinkGrabber links and remote jobs among `ids`,
    /// as [`AddressNames`] under those ids. Ids of anything else are passed over.
    pub async fn address_names(&self, ids: &[String]) -> Result<AddressNames> {
        let mut names = AddressNames::default();
        if ids.is_empty() {
            return Ok(names);
        }
        let asked = serde_json::to_string(ids)?;
        // Both steps go over the primary key and `downloads_package_idx`.
        let files: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT id, package_id, source_url FROM downloads WHERE package_id IN \
             (SELECT value FROM json_each(?1) UNION SELECT package_id FROM downloads \
              WHERE id IN (SELECT value FROM json_each(?1))) AND source_url NOT LIKE 'nzb:%'",
        )
        .bind(&asked)
        .fetch_all(&self.readers)
        .await?;
        for (id, package_id, source) in files {
            names.learn(&id, &source);
            names.learn(&package_id, &source);
            names.belongs(&id, &package_id);
        }
        let links: Vec<(String, String)> = sqlx::query_as(
            "SELECT id, url FROM link_candidates WHERE id IN (SELECT value FROM json_each(?1)) \
             UNION ALL SELECT package_id, url FROM link_candidates \
             WHERE package_id IN (SELECT value FROM json_each(?1)) \
             UNION ALL SELECT id, CAST(source AS TEXT) FROM remote_jobs \
             WHERE source_kind = 'address' AND id IN (SELECT value FROM json_each(?1))",
        )
        .bind(&asked)
        .fetch_all(&self.readers)
        .await?;
        for (id, source) in links {
            names.learn(&id, &source);
        }
        Ok(names)
    }
}
