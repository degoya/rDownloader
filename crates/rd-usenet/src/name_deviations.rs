/// Posters (and obfuscation tools) frequently vary the yEnc name per part; the worker
/// then takes the name in the NZB subject, or the first part's when the subject has none, and the
/// deviations are only logged.
///
/// Logged **once per file**, which is the whole point of counting them here. A fully obfuscated
/// set gives every article its own random name, so one warning per segment turned a single
/// download into hundreds of identical lines -- seen on a live run on 2026-09-23, where the only
/// thing that differed between them was a name nothing ever used.
///
/// And at `debug`, not `warn` (RD-1240-38): one line per file still flooded the owner's log, 687
/// of 1,463 warnings, for an obfuscated post whose name the NZB subject supplied correctly every
/// time. Nothing in it is for the user to act on; the fields stay for whoever reads at `debug`.
#[derive(Default)]
pub(crate) struct NameDeviations {
    count: u64,
    first: Option<String>,
}

impl NameDeviations {
    pub(crate) fn observe(&mut self, current: Option<&str>, candidate: &str) {
        if current.is_some_and(|current| current != candidate) {
            self.count = self.count.saturating_add(1);
            if self.first.is_none() {
                self.first = Some(candidate.to_owned());
            }
        }
    }

    /// Whether any part disagreed -- the signal that the yEnc names are not to be trusted and
    /// the NZB subject carries the real one.
    pub(crate) fn any(&self) -> bool {
        self.first.is_some()
    }

    /// `chosen` is the name the file actually ends up with, which after a disagreement is
    /// usually none of the names the articles carried.
    pub(crate) fn report(&self, chosen: &str) {
        if let Some(first) = self.first.as_deref() {
            tracing::debug!(
                chosen,
                first_deviation = first,
                deviating_segments = self.count,
                "yEnc segments disagree on the output filename"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::NameDeviations;

    #[test]
    fn a_fully_obfuscated_set_reports_one_line_for_all_of_its_parts() {
        // Every article carries its own random name, which is what obfuscation does. The
        // counter has to end at "many deviations", not "many warnings".
        let mut deviations = NameDeviations::default();
        deviations.observe(None, "7ca65a76c4373f7247572df3dc554fbba");
        for candidate in [
            "764004c64ef80f1216d2b093f83a83a5",
            "G42WMMBRGY2TSNZZGNTDCMTGGFDQOBY",
        ] {
            deviations.observe(Some("7ca65a76c4373f7247572df3dc554fbba"), candidate);
        }
        assert!(deviations.any());
        assert_eq!(deviations.count, 2);
        // The first deviation is kept because it is the only one worth naming; the rest are a
        // number.
        assert_eq!(
            deviations.first.as_deref(),
            Some("764004c64ef80f1216d2b093f83a83a5")
        );
    }

    #[test]
    fn a_set_whose_parts_agree_reports_nothing() {
        let mut deviations = NameDeviations::default();
        deviations.observe(None, "release.rar");
        deviations.observe(Some("release.rar"), "release.rar");
        assert!(!deviations.any());
        assert_eq!(deviations.count, 0);
    }
}
