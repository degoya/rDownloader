//! The package or file a notification is about, named as a destination is told it (RD-1650-28): a
//! name that is a piece of the download address gives way to the host.

use super::NotificationService;

impl NotificationService {
    /// The package, its name and folder as they are told.
    pub(super) async fn package_told(
        &self,
        id: rd_core::PackageId,
    ) -> anyhow::Result<Option<rd_core::DownloadPackage>> {
        let database = &self.inner.database;
        let Some(mut package) = database.get_package(id).await? else {
            return Ok(None);
        };
        let key = id.to_string();
        let names = database.address_names(std::slice::from_ref(&key)).await?;
        if let Some(folder) = names.path_for(&key, &package.destination) {
            package.destination = folder;
        }
        if let Some(host) = names.host_for(&key, &package.name) {
            package.name = host.to_owned();
        }
        Ok(Some(package))
    }

    /// The file, its name as it is told.
    pub(super) async fn file_told(
        &self,
        id: rd_core::DownloadId,
    ) -> anyhow::Result<Option<rd_core::DownloadFile>> {
        let Some(mut file) = self.inner.database.get_download(id).await? else {
            return Ok(None);
        };
        let names = rd_core::AddressNames::of([file.source.as_str()]);
        if let Some(host) = names.host_for("", &file.file_name) {
            file.file_name = host.to_owned();
        }
        Ok(Some(file))
    }
}
