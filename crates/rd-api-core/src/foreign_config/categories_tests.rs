//! The category readers on fixture text written for these tests (RD-1590-04).

use rd_core::{DownloadPriority, PostprocessLevel};

use super::super::ForeignConfig;
use super::*;

/// A server's password in the same file; nothing the categories give back may carry it.
const CANARY: &str = "canary-Cat7-never-shown";

fn sabnzbd_fixture() -> String {
    format!(
        "__version__ = 19
[misc]
complete_dir = /srv/sab/complete
[servers]
[[news.example.test]]
host = news.example.test
username = someone
password = {CANARY}
[categories]
[[*]]
name = *
order = 0
pp = 3
script = None
dir = \"\"
priority = 0
[[movies]]
name = movies
order = 1
pp = 0
script = notify.py
dir = films
priority = -1
newzbin = Movies > HD
[[series]]
name = Series
order = 2
pp = 1
script = None
dir = /mnt/tv/series*
priority = 1
[[music]]
name = music
pp = 2
dir = C:\\Music
priority = 2
[[books]]
name = books
pp = \"\"
dir = books/
priority = -2
[[software]]
name = software
pp = 3
priority = -100
"
    )
}

fn by_key<'a>(categories: &'a [ForeignCategory], key: &str) -> &'a ForeignCategory {
    categories
        .iter()
        .find(|category| category.key == key)
        .expect("category in the file")
}

#[test]
fn sabnzbd_categories_map_folder_postprocessing_priority_and_script() {
    let config = ForeignConfig::from_text(&sabnzbd_fixture()).expect("recognised");
    let categories = config.categories();
    assert_eq!(categories.len(), 6);

    let default = by_key(&categories, "*");
    assert!(default.is_default);
    assert_eq!(default.folder.as_deref(), Some("/srv/sab/complete"));
    assert_eq!(default.postprocess_level, Some(PostprocessLevel::Delete));

    let movies = by_key(&categories, "movies");
    assert!(!movies.is_default);
    assert_eq!(movies.folder.as_deref(), Some("/srv/sab/complete/films"));
    assert_eq!(movies.postprocess_level, Some(PostprocessLevel::None));
    assert_eq!(movies.default_priority, Some(DownloadPriority::Low));
    assert_eq!(movies.script.as_deref(), Some("notify.py"));
    assert_eq!(movies.ignored, vec!["newzbin"]);

    let series = by_key(&categories, "series");
    assert_eq!(series.name, "Series");
    assert_eq!(series.folder.as_deref(), Some("/mnt/tv/series"));
    assert_eq!(series.hints, vec![HINT_NO_JOB_FOLDER]);
    assert_eq!(series.postprocess_level, Some(PostprocessLevel::Repair));
    assert_eq!(series.default_priority, Some(DownloadPriority::High));
    assert_eq!(series.script, None);

    let music = by_key(&categories, "music");
    assert_eq!(music.folder.as_deref(), Some("C:\\Music"));
    assert_eq!(music.postprocess_level, Some(PostprocessLevel::Unpack));
    assert_eq!(music.default_priority, Some(DownloadPriority::High));
    assert_eq!(music.hints, vec![HINT_PRIORITY_FORCED]);

    let books = by_key(&categories, "books");
    assert_eq!(books.folder.as_deref(), Some("/srv/sab/complete/books"));
    assert_eq!(books.postprocess_level, None);
    assert_eq!(books.default_priority, None);
    assert_eq!(books.hints, vec![HINT_PRIORITY_PAUSED]);

    let software = by_key(&categories, "software");
    assert_eq!(software.default_priority, None);
    assert!(software.hints.is_empty());
    assert!(categories.iter().all(|category| category.refusal.is_none()));
}

#[test]
fn a_relative_complete_dir_leaves_relative_folders_unresolved() {
    let text = "[misc]\ncomplete_dir = Downloads/complete\n[categories]\n[[tv]]\nname = tv\ndir = tv\n[[abs]]\nname = abs\ndir = /data/abs\n";
    let categories = ForeignConfig::from_text(text)
        .expect("recognised")
        .categories();
    assert_eq!(by_key(&categories, "tv").folder, None);
    assert_eq!(
        by_key(&categories, "tv").hints,
        vec![HINT_FOLDER_UNRESOLVED]
    );
    assert_eq!(
        by_key(&categories, "abs").folder.as_deref(),
        Some("/data/abs")
    );
}

#[test]
fn nzbget_categories_with_a_gap_global_folder_unpack_and_aliases() {
    let text = format!(
        "MainDir=/srv/nzbget
DestDir=${{MainDir}}/dst
Server1.Host=news.example.test
Server1.Password={CANARY}
Category1.Name=Movies
Category1.DestDir=
Category1.Unpack=yes
Category1.Extensions=notify.py, clean.sh
Category1.Aliases=movies*, film?
Category3.Name=Series
Category3.DestDir=/mnt/tv
Category3.Unpack=no
Category4.Name=Other
Category4.DestDir=${{Unknown}}/other
"
    );
    let categories = ForeignConfig::from_text(&text)
        .expect("recognised")
        .categories();
    let keys: Vec<&str> = categories
        .iter()
        .map(|category| category.key.as_str())
        .collect();
    assert_eq!(keys, ["Category1", "Category3", "Category4"]);

    let movies = by_key(&categories, "Category1");
    assert_eq!(movies.folder.as_deref(), Some("/srv/nzbget/dst/Movies"));
    assert_eq!(movies.postprocess_level, Some(PostprocessLevel::Unpack));
    assert_eq!(movies.script.as_deref(), Some("notify.py, clean.sh"));
    assert_eq!(movies.ignored, vec!["Aliases"]);
    assert_eq!(movies.default_priority, None);

    let series = by_key(&categories, "Category3");
    assert_eq!(series.folder.as_deref(), Some("/mnt/tv"));
    assert_eq!(series.postprocess_level, Some(PostprocessLevel::Repair));

    let other = by_key(&categories, "Category4");
    assert_eq!(other.folder, None);
    assert_eq!(other.hints, vec![HINT_FOLDER_UNRESOLVED]);
    assert_eq!(other.postprocess_level, None);
}

#[test]
fn an_unnamed_nzbget_category_is_refused() {
    let categories = ForeignConfig::from_text("Category2.DestDir=/x\n")
        .expect("recognised")
        .categories();
    assert_eq!(categories[0].refusal, Some(REFUSAL_NAME_MISSING));
}

#[test]
fn nothing_a_category_holds_carries_the_password() {
    for text in [
        sabnzbd_fixture(),
        format!("Server1.Password={CANARY}\nCategory1.Name=a\n"),
    ] {
        let categories = ForeignConfig::from_text(&text)
            .expect("recognised")
            .categories();
        assert!(!format!("{categories:?}").contains(CANARY));
    }
}

#[test]
fn absolute_paths_of_either_system() {
    for absolute in ["/x", "\\\\server\\share", "C:\\x", "d:/x"] {
        assert!(is_absolute(absolute), "{absolute}");
    }
    for relative in ["x", "x/y", "C:", "", "\\x"] {
        assert!(!is_absolute(relative), "{relative}");
    }
}
