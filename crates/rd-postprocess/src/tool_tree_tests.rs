//! What an external unpacker left in staging is checked before any of it reaches the package
//! (RD-1620-19), through both ways to run one: the ordinary unpack and the direct one.
//!
//! `archive.rs` tests `validate_tree` alone; these tests fail when either caller stops asking it.
//! The tool is a shell script that exits with success after it wrote a link out of staging, or
//! one file more than the limit. The files it writes are empty and stay in the test's folder.

use std::{
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
    time::Duration,
};

use tokio::sync::mpsc;

use crate::{
    ArchiveKind, ArchiveLimits, ArchiveSet, DirectRequest, ExternalRarTool, ExtractRequest,
    ExtractionError, MergeContext, RarToolKind, extract_rar_direct, extract_with_passwords,
    plan_merge,
};

/// Leaves a link to `target.txt` beside the package folder.
const LINK: &str = r#"ln -s "$here/target.txt" "$out/link.txt""#;
/// Leaves three files.
const THREE_FILES: &str = r#": > "$out/a"; : > "$out/b"; : > "$out/c""#;
/// Leaves one ordinary file: the counterpart that has to pass.
const ONE_FILE: &str = r#": > "$out/a""#;

/// One test's folder: the stand-in tool, the archive's name and the package folder.
struct Case {
    temp: tempfile::TempDir,
    tool: ExternalRarTool,
    archive: PathBuf,
    package: PathBuf,
}

impl Case {
    /// A tool of `kind` that runs `body` with `$out`, the staging folder it was given, and
    /// `$here`, the test's folder.
    fn new(kind: RarToolKind, body: &str) -> Self {
        let temp = tempfile::tempdir().expect("temporary directory");
        std::fs::write(temp.path().join("target.txt"), b"untouched").expect("target");
        let package = temp.path().join("package");
        std::fs::create_dir_all(&package).expect("package");
        let archive = package.join("set.rar");
        std::fs::write(&archive, b"read by nobody").expect("archive");
        let executable = temp.path().join("tool");
        std::fs::write(
            &executable,
            format!(
                "#!/bin/sh\nhere=\"${{0%/*}}\"\nfor arg in \"$@\"; do\n  case \"$arg\" in\n    \
                 -op/*) out=\"${{arg#-op}}\" ;;\n    -o/*) out=\"${{arg#-o}}\" ;;\n  esac\ndone\n\
                 {body}\n"
            ),
        )
        .expect("stand-in");
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755))
            .expect("chmod");
        let tool = ExternalRarTool {
            executable,
            kind,
            timeout: Duration::from_secs(30),
        };
        Self {
            temp,
            tool,
            archive,
            package,
        }
    }

    /// The ordinary unpack, into the package folder as the pipeline does it.
    async fn ordinary(&self, limits: ArchiveLimits) -> Result<u64, ExtractionError> {
        let set = ArchiveSet {
            kind: ArchiveKind::Rar,
            base: "set".to_owned(),
            volumes: vec![self.archive.clone()],
        };
        extract_with_passwords(
            ExtractRequest {
                set: &set,
                destination: self.package.clone(),
                limits,
                rar_tool: Some(self.tool.clone()),
                merge: true,
                progress: None,
            },
            &[None],
        )
        .await
        .and_then(|extraction| {
            let staging = extraction.staging.expect("a tree in staging");
            plan_merge(&staging, &self.package, &MergeContext::default())?.carry_out()?;
            Ok(extraction.report.files)
        })
    }

    /// The direct unpack; the stand-in asks for no further volume.
    async fn direct(&self, limits: ArchiveLimits) -> Result<u64, ExtractionError> {
        let (asks, _questions) = mpsc::channel(1);
        extract_rar_direct(DirectRequest {
            tool: &self.tool,
            first_volume: &self.archive,
            parent: &self.package,
            limits,
            password: None,
            asks,
        })
        .await
        .map(|staged| staged.report.files)
    }

    /// The package holds the archive and nothing else: no staging folder, no link, no file.
    fn assert_package_untouched(&self) {
        let names: Vec<_> = std::fs::read_dir(&self.package)
            .expect("package")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        assert_eq!(names, ["set.rar"]);
        assert_eq!(read(&self.temp.path().join("target.txt")), "untouched");
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).expect("read")
}

fn at_most(max_files: u64) -> ArchiveLimits {
    ArchiveLimits {
        max_files,
        ..ArchiveLimits::default()
    }
}

/// `outcome` is a refusal whose reason names `reason`, so a stand-in that failed for another
/// cause does not count.
fn assert_refused(outcome: Result<u64, ExtractionError>, reason: &str) {
    let error = outcome.expect_err("the tree must not be accepted");
    assert!(error.to_string().contains(reason), "{error}");
}

#[tokio::test]
async fn an_ordinary_unpack_checks_the_tree_the_tool_left() {
    for kind in [RarToolKind::Unrar, RarToolKind::SevenZip] {
        let link = Case::new(kind, LINK);
        assert_refused(link.ordinary(at_most(2)).await, "symbolic link");
        link.assert_package_untouched();

        let many = Case::new(kind, THREE_FILES);
        assert_refused(many.ordinary(at_most(2)).await, "file-count limit");
        many.assert_package_untouched();

        let plain = Case::new(kind, ONE_FILE);
        assert_eq!(plain.ordinary(at_most(2)).await.expect("one file"), 1);
        assert!(plain.package.join("a").is_file());
    }
}

#[tokio::test]
async fn a_direct_unpack_checks_the_tree_the_tool_left() {
    let link = Case::new(RarToolKind::Unrar, LINK);
    assert_refused(link.direct(at_most(2)).await, "symbolic link");
    link.assert_package_untouched();

    let many = Case::new(RarToolKind::Unrar, THREE_FILES);
    assert_refused(many.direct(at_most(2)).await, "file-count limit");
    many.assert_package_untouched();

    let plain = Case::new(RarToolKind::Unrar, ONE_FILE);
    assert_eq!(plain.direct(at_most(2)).await.expect("one file"), 1);
}
