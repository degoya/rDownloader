//! The categories of `sabnzbd.ini` and `nzbget.conf` (RD-1590-04), read from the same file as the
//! servers and mapped onto the fields here. A category holds no secret; the servers' passwords in
//! the same file are not read here at all.
//!
//! SABnzbd: `[categories]`, one `[[name]]` each, `*` being its default category. `dir` is relative
//! to `complete_dir` in `[misc]` or absolute; a `*` at its end means "no folder per job". `pp` 0–3
//! is nothing/repair/unpack/delete; `priority` −100 is the default, −2 paused, −1 low, 0 normal,
//! 1 high, 2 forced. NZBGet: `CategoryN.Name`, `.DestDir` (empty: the global `DestDir` with a
//! folder named after the category), `.Unpack`, `.Extensions` (scripts) and `.Aliases`.

use rd_core::{DownloadPriority, PostprocessLevel};

use super::{configobj, nzbget, text_of};

/// The file's default category (`*`); shown as a suggestion for the default here.
pub const DEFAULT_CATEGORY_KEY: &str = "*";

/// SABnzbd's `*` at the end of `dir`: its jobs share the folder; here every package has its own.
pub const HINT_NO_JOB_FOLDER: &str = "category_import.no_job_folder";
/// Paused (−2) has no counterpart; the category gets no default priority.
pub const HINT_PRIORITY_PAUSED: &str = "category_import.priority_paused";
/// Forced (2) has no counterpart; it becomes high.
pub const HINT_PRIORITY_FORCED: &str = "category_import.priority_forced";
/// The folder could not be worked out from the file (a relative base or a variable).
pub const HINT_FOLDER_UNRESOLVED: &str = "category_import.folder_unresolved";
/// The category has no name.
pub const REFUSAL_NAME_MISSING: &str = "category_import.name_missing";

/// One category as the other program configured it.
#[derive(Debug, Default)]
pub struct ForeignCategory {
    /// The SABnzbd section name or `CategoryN` in NZBGet; stable for the same file.
    pub key: String,
    pub name: String,
    /// The folder as an absolute path when the file lets it be worked out.
    pub folder: Option<String>,
    pub postprocess_level: Option<PostprocessLevel>,
    pub default_priority: Option<DownloadPriority>,
    /// The script the category runs, named only: scripts are not taken over.
    pub script: Option<String>,
    /// SABnzbd's `*`: shown as a suggestion for the default category, never created.
    pub is_default: bool,
    /// Notes for the preview, as stable codes under `category_import.`.
    pub hints: Vec<&'static str>,
    /// Settings with nothing to map onto here, by their names in the file.
    pub ignored: Vec<&'static str>,
    pub refusal: Option<&'static str>,
}

pub(super) fn from_sabnzbd(text: &str) -> Vec<ForeignCategory> {
    let document = configobj::parse(text);
    let base = document
        .section("misc")
        .and_then(|misc| misc.get("complete_dir"))
        .map(str::trim)
        .filter(|value| is_absolute(value));
    let Some(section) = document.section("categories") else {
        return Vec::new();
    };
    section
        .children
        .iter()
        .map(|category| sabnzbd_category(category, base))
        .collect()
}

fn sabnzbd_category(section: &configobj::Section<'_>, base: Option<&str>) -> ForeignCategory {
    let get = |key: &str| text_of(section.get(key));
    let mut hints = Vec::new();
    let name = get("name").unwrap_or_else(|| section.name.trim().to_owned());
    let mut dir = get("dir").unwrap_or_default();
    if let Some(stripped) = dir.strip_suffix('*') {
        hints.push(HINT_NO_JOB_FOLDER);
        dir = stripped.trim_end_matches(['/', '\\']).to_owned();
    }
    let folder = if is_absolute(&dir) {
        Some(dir)
    } else if let Some(base) = base {
        Some(join(base, &dir))
    } else {
        hints.push(HINT_FOLDER_UNRESOLVED);
        None
    };
    let postprocess_level = match get("pp").as_deref() {
        Some("0") => Some(PostprocessLevel::None),
        Some("1") => Some(PostprocessLevel::Repair),
        Some("2") => Some(PostprocessLevel::Unpack),
        Some("3") => Some(PostprocessLevel::Delete),
        _ => None,
    };
    let default_priority = match get("priority").as_deref() {
        Some("-1") => Some(DownloadPriority::Low),
        Some("0") => Some(DownloadPriority::Normal),
        Some("1") => Some(DownloadPriority::High),
        Some("2") => {
            hints.push(HINT_PRIORITY_FORCED);
            Some(DownloadPriority::High)
        }
        Some("-2") => {
            hints.push(HINT_PRIORITY_PAUSED);
            None
        }
        _ => None,
    };
    let script = get("script").filter(|value| !value.eq_ignore_ascii_case("none"));
    // `order` only sorts SABnzbd's list; the list here is sorted by name, so it is not named.
    let ignored = if get("newzbin").is_some() {
        vec!["newzbin"]
    } else {
        Vec::new()
    };
    let is_default = section.name.trim() == DEFAULT_CATEGORY_KEY;
    ForeignCategory {
        key: section.name.trim().to_owned(),
        refusal: name.is_empty().then_some(REFUSAL_NAME_MISSING),
        name,
        folder,
        postprocess_level,
        default_priority,
        script,
        is_default,
        hints,
        ignored,
    }
}

pub(super) fn from_nzbget(text: &str) -> Vec<ForeignCategory> {
    let globals = global_options(text);
    let main_dir = nzbget::field(&globals, "MainDir").map(str::trim);
    let dest_dir = nzbget::field(&globals, "DestDir").map(str::trim);
    let append = nzbget::field(&globals, "AppendCategoryDir")
        .is_none_or(|value| !value.trim().eq_ignore_ascii_case("no"));
    nzbget::numbered(text, "Category")
        .into_iter()
        .map(|(number, options)| {
            let get = |field: &str| text_of(nzbget::field(&options, field));
            let mut hints = Vec::new();
            let name = get("Name").unwrap_or_default();
            let written = match get("DestDir") {
                Some(own) => Some(own),
                None => dest_dir.filter(|value| !value.is_empty()).map(|global| {
                    if append {
                        join(global, &name)
                    } else {
                        global.to_owned()
                    }
                }),
            };
            let folder = written
                .map(|value| expand_main_dir(&value, main_dir))
                .filter(|value| is_absolute(value) && !value.contains("${"));
            if folder.is_none() {
                hints.push(HINT_FOLDER_UNRESOLVED);
            }
            let postprocess_level = get("Unpack").map(|value| {
                if value.eq_ignore_ascii_case("yes") {
                    PostprocessLevel::Unpack
                } else {
                    PostprocessLevel::Repair
                }
            });
            let mut ignored = Vec::new();
            if get("Aliases").is_some() {
                ignored.push("Aliases");
            }
            ForeignCategory {
                key: format!("Category{number}"),
                refusal: name.is_empty().then_some(REFUSAL_NAME_MISSING),
                name,
                folder,
                postprocess_level,
                default_priority: None,
                script: get("Extensions"),
                is_default: false,
                hints,
                ignored,
            }
        })
        .collect()
}

/// The options outside the numbered blocks, such as `MainDir` and `DestDir`.
fn global_options(text: &str) -> Vec<(&str, &str)> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| line.split_once('='))
        .map(|(name, value)| (name.trim(), value.trim()))
        .filter(|(name, _)| !nzbget::is_numbered_option(name))
        .collect()
}

/// NZBGet writes `${MainDir}` into its paths; any other variable stays and leaves the folder
/// unresolved.
fn expand_main_dir(value: &str, main_dir: Option<&str>) -> String {
    match main_dir {
        Some(main) if !main.contains("${") => value.replace("${MainDir}", main),
        _ => value.to_owned(),
    }
}

/// `/x`, `\\server\x` and `C:\x` or `C:/x` are absolute, whatever machine wrote them.
pub(crate) fn is_absolute(value: &str) -> bool {
    let bytes = value.as_bytes();
    value.starts_with('/')
        || value.starts_with("\\\\")
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\'))
}

/// `base` and `relative` with the separator `base` uses; an empty `relative` is `base`.
fn join(base: &str, relative: &str) -> String {
    let relative = relative.trim_matches(['/', '\\']);
    if relative.is_empty() {
        return base.to_owned();
    }
    let separator = if base.contains('\\') && !base.contains('/') {
        '\\'
    } else {
        '/'
    };
    format!(
        "{}{separator}{relative}",
        base.trim_end_matches(['/', '\\'])
    )
}

#[cfg(test)]
#[path = "categories_tests.rs"]
mod tests;
