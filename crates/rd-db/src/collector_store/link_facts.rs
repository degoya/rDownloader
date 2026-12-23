//! What the links of a submission are before they are grouped into packages.

use super::{NewCollectorBatch, filter_decision::FilterDecision, provider_for};
use crate::facade_marked_names::{common_password, unmarked};

/// What each link of the batch is before it is grouped: file name, host, provider and what the
/// LinkFilter decided, parallel to `urls`.
pub(super) struct LinkFacts {
    pub(super) file_names: Vec<Option<String>>,
    hosts: Vec<String>,
    pub(super) providers: Vec<String>,
    pub(super) filtered: Vec<FilterDecision>,
}

impl LinkFacts {
    pub(super) fn of(intake: &NewCollectorBatch, filters: &rd_collector::LinkFilters<'_>) -> Self {
        let derived_file_names: Vec<Option<String>> = intake
            .urls
            .iter()
            .map(|url| {
                // Decoded, as the name a person reads (RD-1240-33).
                url.path_segments()
                    .and_then(Iterator::last)
                    .filter(|name| !name.is_empty())
                    .map(rd_files::decode_path_segment)
            })
            .collect();
        let file_names: Vec<Option<String>> = intake
            .urls
            .iter()
            .enumerate()
            .map(|(index, _)| {
                intake
                    .file_names
                    .get(index)
                    .cloned()
                    .flatten()
                    .or_else(|| derived_file_names[index].clone())
            })
            .collect();
        let hosts: Vec<String> = intake
            .urls
            .iter()
            .map(|url| url.host_str().unwrap_or_default().to_owned())
            .collect();
        // Resolved once: the provider decides both what the candidate is and whether it is a
        // container that takes a package of its own.
        let providers: Vec<String> = intake
            .urls
            .iter()
            .enumerate()
            .map(|(index, url)| {
                intake
                    .providers
                    .get(index)
                    .cloned()
                    .flatten()
                    .unwrap_or_else(|| provider_for(url))
            })
            .collect();
        let filtered = FilterDecision::batch(intake, filters, &file_names);
        Self {
            file_names,
            hosts,
            providers,
            filtered,
        }
    }

    pub(super) fn groups(&self, intake: &NewCollectorBatch) -> Vec<rd_collector::Group> {
        // A package named after its links takes no password into its name (RD-1640-03).
        let names = unmarked(self.file_names.iter().map(Option::as_deref));
        let inputs: Vec<rd_collector::GroupInput<'_>> = intake
            .urls
            .iter()
            .enumerate()
            .filter(|(index, _)| self.filtered[*index].deleted_by.is_none())
            .map(|(index, _)| rd_collector::GroupInput {
                index,
                file_name: names[index].as_deref(),
                host: &self.hosts[index],
                // Only a name the source gave: the address's last segment is no release name —
                // every hit of an indexer shares it.
                standalone: intake.file_names.get(index).is_some_and(Option::is_some)
                    && matches!(
                        self.providers[index].as_str(),
                        rd_core::NZB_PROVIDER | rd_core::TORRENT_PROVIDER
                    ),
                package_hint: self.filtered[index]
                    .package
                    .as_deref()
                    .or_else(|| intake.package_hints.get(index).and_then(Option::as_deref)),
            })
            .collect();
        rd_collector::group_links(&inputs, intake.package_name.as_deref(), "Links")
    }

    /// The archive password that every link of `group` names, for the package.
    pub(super) fn common_password(
        &self,
        intake: &NewCollectorBatch,
        group: &rd_collector::Group,
    ) -> Option<String> {
        common_password(group.members.iter().map(|&index| {
            let name = self.file_names[index].as_deref();
            (name, &intake.urls[index], self.providers[index].as_str())
        }))
    }
}
