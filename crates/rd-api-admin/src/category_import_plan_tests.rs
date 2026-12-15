//! The plan of a category takeover against the categories and storage roots here (RD-1590-04).

use rd_api_core::foreign_config::ForeignConfig;
use rd_core::{
    Category, CategoryId, DownloadPriority, PostprocessLevel, StorageRootConfig, StorageRootId,
};

use super::*;

const CANARY: &str = "canary-Pl4n-never-shown";

fn root(path: &str, is_default: bool) -> StorageRootConfig {
    StorageRootConfig {
        id: StorageRootId::new(),
        name: path.to_owned(),
        path: path.to_owned(),
        is_default,
        minimum_free_bytes: None,
    }
}

fn category(name: &str, root: StorageRootId, relative: &str, is_default: bool) -> Category {
    serde_json::from_value(serde_json::json!({
        "id": CategoryId::new(),
        "name": name,
        "color": "#38BDF8",
        "storage_root_id": root,
        "relative_path": relative,
        "is_default": is_default,
    }))
    .expect("category")
}

fn fixture() -> String {
    format!(
        "[misc]
complete_dir = /srv/downloads/complete
[servers]
[[news]]
host = news.example.test
username = someone
password = {CANARY}
[categories]
[[*]]
name = *
pp = 3
dir = \"\"
[[movies]]
name = movies
pp = 2
dir = films
priority = 1
script = notify.py
[[SERIES]]
name = SERIES
dir = /elsewhere/series
[[music]]
name = music
dir = /media/music
[[audio]]
name = audio
dir = /media/music
"
    )
}

fn plan_for<'a>(plans: &'a [CategoryImportCandidate], key: &str) -> &'a CategoryImportCandidate {
    plans.iter().find(|plan| plan.key == key).expect("planned")
}

#[test]
fn folders_conflicts_and_the_default_suggestion() {
    let downloads = root("/srv/downloads", true);
    let media = root("/media", false);
    let roots = vec![downloads.clone(), media.clone()];
    let existing = vec![
        category("General", downloads.id, "", true),
        category("Series", downloads.id, "tv", false),
    ];
    let config = ForeignConfig::from_text(&fixture()).expect("recognised");
    let plans = candidates(&config.categories(), &existing, &roots);

    let default = plan_for(&plans, "*");
    assert_eq!(default.status, CategoryImportStatus::DefaultSuggestion);
    assert!(!default.selected);
    assert_eq!(
        default.existing.as_ref().map(|known| known.id),
        Some(existing[0].id)
    );
    assert_eq!(default.relative_path, "complete");

    let movies = plan_for(&plans, "movies");
    assert_eq!(movies.status, CategoryImportStatus::Ready);
    assert!(movies.selected);
    assert!(movies.on_storage_root);
    assert_eq!(movies.storage_root_id, Some(downloads.id));
    assert_eq!(movies.relative_path, "complete/films");
    assert_eq!(movies.postprocess_level, Some(PostprocessLevel::Unpack));
    assert_eq!(movies.default_priority, Some(DownloadPriority::High));
    assert_eq!(movies.script.as_deref(), Some("notify.py"));

    // Same name in another case: a conflict, skipped at first, and its folder is elsewhere.
    let series = plan_for(&plans, "SERIES");
    assert_eq!(series.status, CategoryImportStatus::Conflict);
    assert!(!series.selected);
    assert_eq!(
        series.existing.as_ref().map(|known| known.id),
        Some(existing[1].id)
    );
    assert!(!series.on_storage_root);
    assert_eq!(series.storage_root_id, Some(downloads.id));
    assert_eq!(series.relative_path, "SERIES");
    assert!(series.hints.contains(&HINT_FOLDER_OUTSIDE.to_owned()));

    // The deepest root wins, and two categories on one folder get a hint each.
    let music = plan_for(&plans, "music");
    assert_eq!(music.storage_root_id, Some(media.id));
    assert_eq!(music.relative_path, "music");
    assert!(music.hints.contains(&HINT_FOLDER_SHARED.to_owned()));
    assert!(
        plan_for(&plans, "audio")
            .hints
            .contains(&HINT_FOLDER_SHARED.to_owned())
    );
    assert!(!movies.hints.contains(&HINT_FOLDER_SHARED.to_owned()));
}

#[test]
fn a_folder_on_no_root_is_a_suggestion_on_the_default_root() {
    let downloads = root("/srv/downloads", true);
    let config = ForeignConfig::from_text(
        "[categories]\n[[tv]]\nname = tv\ndir = /mnt/other/tv\n[[rel]]\nname = rel\ndir = rel\n",
    )
    .expect("recognised");
    let plans = candidates(&config.categories(), &[], std::slice::from_ref(&downloads));
    let tv = plan_for(&plans, "tv");
    assert_eq!(tv.status, CategoryImportStatus::Outside);
    assert!(tv.selected);
    assert_eq!(tv.storage_root_id, Some(downloads.id));
    assert_eq!(tv.relative_path, "tv");
    assert_eq!(tv.source_folder.as_deref(), Some("/mnt/other/tv"));
    // No `complete_dir`: the folder is unknown, still a suggestion.
    assert_eq!(
        plan_for(&plans, "rel").status,
        CategoryImportStatus::Outside
    );
}

#[test]
fn without_a_storage_root_nothing_can_be_created() {
    let config = ForeignConfig::from_text("Category1.Name=Movies\nCategory1.DestDir=/x\n")
        .expect("recognised");
    let plans = candidates(&config.categories(), &[], &[]);
    assert_eq!(plans[0].status, CategoryImportStatus::Refused);
    assert_eq!(plans[0].reason.as_deref(), Some(REFUSAL_NO_STORAGE_ROOT));
    assert!(!plans[0].selected);
}

#[test]
fn the_preview_never_carries_a_password_of_the_same_file() {
    let downloads = root("/srv/downloads", true);
    let config = ForeignConfig::from_text(&fixture()).expect("recognised");
    let plans = candidates(&config.categories(), &[], &[downloads]);
    let answered = serde_json::to_string(&plans).expect("json");
    assert!(!answered.contains(CANARY));
}

#[test]
fn a_root_path_prefix_is_no_parent() {
    let roots = vec![root("/srv/down", true)];
    assert_eq!(on_root("/srv/downloads/x", &roots), None);
    assert_eq!(
        on_root("/srv/down/x/y", &roots).map(|(_, relative)| relative),
        Some("x/y".to_owned())
    );
}
