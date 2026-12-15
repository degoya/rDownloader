//! The shared reading of an import file (RD-1590-02): one member out of a ZIP, safely.

use std::io::{Cursor, Write};

use zip::write::SimpleFileOptions;

use super::{ImportFileError, MAX_TEXT_BYTES, is_zip, utf8_text, zip_entry};

fn archive(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in members {
        if name.ends_with('/') {
            writer
                .add_directory(*name, SimpleFileOptions::default())
                .expect("directory");
            continue;
        }
        writer
            .start_file(*name, SimpleFileOptions::default())
            .expect("member");
        writer.write_all(content).expect("content");
    }
    writer.finish().expect("finish").into_inner()
}

fn is_ini(name: &str) -> bool {
    name.rsplit('/').next() == Some("sabnzbd.ini")
}

#[test]
fn the_wanted_member_comes_out_and_nothing_else() {
    let bytes = archive(&[
        ("certs/", b""),
        ("certs/server.cert", b"not read"),
        ("sabnzbd.ini", b"[misc]\n"),
    ]);
    assert!(is_zip(&bytes));
    assert_eq!(
        zip_entry(&bytes, &is_ini, 1024).expect("entry"),
        b"[misc]\n"
    );
}

#[test]
fn an_archive_without_the_member_says_so() {
    let bytes = archive(&[("readme.txt", b"x")]);
    assert_eq!(
        zip_entry(&bytes, &is_ini, 1024),
        Err(ImportFileError::EntryMissing)
    );
}

#[test]
fn what_is_no_archive_is_refused() {
    assert_eq!(
        zip_entry(b"[servers]\n", &is_ini, 1024),
        Err(ImportFileError::NotZip)
    );
    assert_eq!(
        zip_entry(b"PK\x03\x04 and nothing after", &is_ini, 1024),
        Err(ImportFileError::NotZip)
    );
}

/// A climbing or absolute name anywhere refuses the archive, even beside a clean wanted member.
#[test]
fn an_unsafe_name_refuses_the_whole_archive() {
    for unsafe_name in [
        "../sabnzbd.ini",
        "a/../../evil",
        "/etc/passwd",
        "C:/evil.ini",
    ] {
        let bytes = archive(&[("sabnzbd.ini", b"[misc]\n"), (unsafe_name, b"x")]);
        assert_eq!(
            zip_entry(&bytes, &is_ini, 1024),
            Err(ImportFileError::UnsafeName),
            "{unsafe_name}"
        );
    }
}

#[test]
fn a_member_over_its_limit_is_too_large() {
    let bytes = archive(&[("sabnzbd.ini", &[b'x'; 2048])]);
    assert_eq!(
        zip_entry(&bytes, &is_ini, 1024),
        Err(ImportFileError::TooLarge)
    );
    assert_eq!(
        zip_entry(&bytes, &is_ini, 2048)
            .expect("at the limit")
            .len(),
        2048
    );
}

/// Four MiB of one byte deflate to a few kilobytes: within the member limit, far past the ratio.
#[test]
fn a_member_that_inflates_past_the_ratio_is_a_bomb() {
    let bomb = "a".repeat(4 * 1024 * 1024);
    let bytes = archive(&[("sabnzbd.ini", bomb.as_bytes())]);
    assert!(bytes.len() < 64 * 1024, "the fixture compresses");
    assert_eq!(
        zip_entry(&bytes, &is_ini, 16 * 1024 * 1024),
        Err(ImportFileError::Bomb)
    );
}

#[test]
fn every_refusal_has_its_own_code() {
    let codes = [
        ImportFileError::TooLarge,
        ImportFileError::NotZip,
        ImportFileError::EntryMissing,
        ImportFileError::UnsafeName,
        ImportFileError::Bomb,
    ]
    .map(|error| error.code());
    assert_eq!(
        codes,
        [
            "import.too_large",
            "import.not_zip",
            "import.entry_missing",
            "import.unsafe_name",
            "import.bomb"
        ]
    );
    let refused: crate::ApiError = ImportFileError::TooLarge.into();
    assert_eq!(refused.code(), "import.too_large");
}

#[test]
fn text_is_utf8_without_its_byte_order_mark() {
    assert_eq!(
        utf8_text(b"\xEF\xBB\xBF[servers]\n")
            .expect("text")
            .as_str(),
        "[servers]\n"
    );
    assert_eq!(
        utf8_text(b"[servers]\n\xFF\xFE")
            .expect_err("refused")
            .code(),
        "import.not_utf8"
    );
    let big = "#".repeat(MAX_TEXT_BYTES + 1);
    assert_eq!(
        utf8_text(big.as_bytes()).expect_err("refused").code(),
        "import.too_large"
    );
}
