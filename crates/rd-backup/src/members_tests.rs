use std::io::Read as _;
use std::time::{Duration, Instant};

use tar::{Archive, Builder, EntryType, Header};

use super::{MAX_NAME_BYTES, ReadLimit, next};

fn header(kind: EntryType, size: u64) -> Header {
    let mut header = Header::new_gnu();
    header.set_path("member").expect("name");
    header.set_entry_type(kind);
    header.set_size(size);
    header.set_mode(0o600);
    header.set_cksum();
    header
}

fn walk(bytes: &[u8]) -> anyhow::Result<Vec<(String, String)>> {
    let mut archive = Archive::new(bytes);
    let mut entries = archive.entries()?.raw(true);
    let mut found = Vec::new();
    while let Some((name, mut entry)) = next(&mut entries)? {
        let mut text = String::new();
        entry.read_to_string(&mut text)?;
        found.push((name, text));
    }
    Ok(found)
}

#[test]
fn a_long_name_belongs_to_the_member_after_it() {
    let long = format!("{}/run.sh", "folder-".repeat(40));
    let mut builder = Builder::new(Vec::new());
    for (name, text) in [(long.as_str(), "long"), ("short", "text")] {
        let mut header = Header::new_gnu();
        header.set_size(text.len() as u64);
        header.set_mode(0o600);
        builder
            .append_data(&mut header, name, text.as_bytes())
            .expect("member");
    }
    let bytes = builder.into_inner().expect("archive");
    assert_eq!(
        walk(&bytes).expect("walk"),
        [
            (long, "long".to_owned()),
            ("short".to_owned(), "text".to_owned())
        ]
    );
}

/// Only the header is there: whoever tried to read what it promises would report the end of the
/// file instead.
#[test]
fn an_extension_header_is_refused_by_its_size_or_its_kind() {
    for (kind, size, reason) in [
        (
            EntryType::GNULongName,
            MAX_NAME_BYTES + 1,
            "too long a name",
        ),
        (EntryType::GNULongLink, 8 << 30, "not a plain file"),
        (EntryType::XHeader, 8 << 30, "not a plain file"),
        (EntryType::XGlobalHeader, 8 << 30, "not a plain file"),
        (EntryType::GNUSparse, 8 << 30, "not a plain file"),
    ] {
        let error = walk(header(kind, size).as_bytes()).expect_err("refused");
        assert!(error.to_string().contains(reason), "{kind:?}: {error}");
    }
}

#[test]
fn a_reading_ends_at_its_deadline_and_when_nobody_waits() {
    assert!(ReadLimit::default().check().is_ok());
    assert!(ReadLimit::until(Instant::now()).check().is_err());
    let limit = ReadLimit::until(Instant::now() + Duration::from_secs(3600));
    let wanted = limit.while_wanted();
    assert!(limit.check().is_ok());
    drop(wanted);
    assert!(limit.check().is_err());
}
