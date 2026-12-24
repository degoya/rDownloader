//! Names in an answer that are a piece of a download address, told as the host (RD-1650-28).
//!
//! The address decides ([`rd_core::AddressNames`]). It stands in the same object, in another row
//! of the same answer (the links of a LinkGrabber package), or in the database under an id the
//! object carries ([`rd_db::Database::address_names`]); [`asked`] says which ids those are.

use std::collections::BTreeSet;

use rd_core::AddressNames;
use serde_json::{Map, Value};

/// The fields that name a file, a package or a source.
const NAMES: &[&str] = &[
    "file_name",
    "name",
    "package_name",
    "playlist_title",
    "queue_name",
    "source_name",
    "target_name",
    "title",
];

/// The fields that hold a path, whose folders are called after packages.
const PATHS: &[&str] = &[
    "destination",
    "output_path",
    "path",
    "source_path",
    "target_path",
];

/// The ids an object names itself and its package by.
const IDS: &[&str] = &[
    "id",
    "download_id",
    "candidate_id",
    "package_id",
    "owner_id",
];

/// The ids under which the address behind a name has to be looked up.
#[must_use]
pub fn asked(value: &Value) -> Vec<String> {
    let mut ids = BTreeSet::new();
    collect(value, false, &[], &mut ids);
    ids.into_iter().collect()
}

fn collect(value: &Value, addressed: bool, outer: &[String], asked: &mut BTreeSet<String>) {
    match value {
        Value::Array(items) => {
            for item in items {
                collect(item, addressed, outer, asked);
            }
        }
        Value::Object(map) => {
            let addressed = addressed || addresses(map).next().is_some();
            let ids = ids_with(map, outer);
            let has = |fields: &[&str]| {
                fields
                    .iter()
                    .any(|field| map.get(*field).is_some_and(Value::is_string))
            };
            // The address of a file says nothing of the package's name.
            if has(&["package_name"]) || (!addressed && (has(NAMES) || has(PATHS))) {
                asked.extend(ids.iter().cloned());
            }
            for nested in map.values() {
                collect(nested, addressed, &ids, asked);
            }
        }
        _ => {}
    }
}

/// The ids an object is known by: its own, then those of what it is a part of.
fn ids_with(map: &Map<String, Value>, outer: &[String]) -> Vec<String> {
    IDS.iter()
        .filter_map(|field| map.get(*field)?.as_str().map(str::to_owned))
        .chain(outer.iter().cloned())
        .collect()
}

/// Learns the addresses rows of the answer carry, for the package each names.
pub fn learn(value: &Value, names: &mut AddressNames) {
    match value {
        Value::Array(items) => items.iter().for_each(|item| learn(item, names)),
        Value::Object(map) => {
            if let Some(package) = map.get("package_id").and_then(Value::as_str) {
                addresses(map).for_each(|address| names.learn(package, address));
            }
            map.values().for_each(|nested| learn(nested, names));
        }
        _ => {}
    }
}

/// Tells the host instead of each name that is a piece of an address; whether anything changed.
pub fn hide(value: &mut Value, names: &AddressNames) -> bool {
    hide_within(value, names, &AddressNames::default(), &[])
}

fn hide_within(
    value: &mut Value,
    names: &AddressNames,
    above: &AddressNames,
    outer: &[String],
) -> bool {
    match value {
        Value::Array(items) => items.iter_mut().fold(false, |changed, item| {
            hide_within(item, names, above, outer) | changed
        }),
        Value::Object(map) => hide_in(map, names, above, outer),
        _ => false,
    }
}

fn hide_in(
    map: &mut Map<String, Value>,
    names: &AddressNames,
    above: &AddressNames,
    outer: &[String],
) -> bool {
    let own = own(map);
    // A part of a row -- a recorded segment, the chosen format -- is named like the row.
    let own = if own.is_empty() { above } else { &own };
    let ids = ids_with(map, outer);
    let mut changed = false;
    for (field, nested) in map.iter_mut() {
        let Value::String(text) = nested else {
            changed |= hide_within(nested, names, own, &ids);
            continue;
        };
        let told = if NAMES.contains(&field.as_str()) {
            own.host_for("", text)
                .or_else(|| ids.iter().find_map(|id| names.host_for(id, text)))
                .map(str::to_owned)
        } else if PATHS.contains(&field.as_str()) {
            own.path_for("", text)
                .or_else(|| ids.iter().find_map(|id| names.path_for(id, text)))
        } else {
            None
        };
        if let Some(told) = told {
            *text = told;
            changed = true;
        }
    }
    changed
}

/// What the addresses an object carries itself give as names.
fn own(map: &Map<String, Value>) -> AddressNames {
    AddressNames::of(addresses(map))
}

/// The strings of an object that are an address, not a text that quotes one.
pub(crate) fn addresses(map: &Map<String, Value>) -> impl Iterator<Item = &str> {
    map.values()
        .flat_map(|value| match value {
            Value::Array(items) => items.as_slice(),
            one => std::slice::from_ref(one),
        })
        .filter_map(Value::as_str)
        .filter(|text| text.contains("://") && !text.contains(char::is_whitespace))
}

#[cfg(test)]
mod tests {
    use rd_core::AddressNames;
    use serde_json::json;

    use super::{asked, hide, learn};

    #[test]
    fn a_name_beside_its_address_is_told_as_the_host() {
        let mut answer = json!([
            { "id": "a", "source": "https://hoster.test/x/Ab12", "file_name": "Ab12",
              "segments": [{ "file_name": "ab12" }] },
            { "id": "b", "source": "https://hoster.test/x/Movie.mkv", "file_name": "Movie.mkv" },
            { "id": 7, "name": "Ab12", "destination": "/srv/Ab12",
              "sources": ["https://other.test/Ab12"] },
        ]);
        assert!(asked(&answer).is_empty(), "every address is there");
        assert!(hide(&mut answer, &AddressNames::default()));
        assert_eq!(answer[0]["file_name"], "hoster.test");
        assert_eq!(answer[0]["segments"][0]["file_name"], "hoster.test");
        assert_eq!(answer[1]["file_name"], "Movie.mkv");
        assert_eq!(answer[2]["name"], "other.test");
        assert_eq!(answer[2]["destination"], "/srv/other.test");
    }

    #[test]
    fn a_name_without_its_address_is_asked_for_by_its_ids() {
        let mut answer = json!({
            "packages": [{ "id": "p", "name": "Ab12" }],
            "candidates": [{ "id": "c", "package_id": "p", "url": "https://hoster.test/Ab12" }],
        });
        assert_eq!(asked(&answer), ["p"]);
        let mut names = AddressNames::default();
        learn(&answer, &mut names);
        assert!(hide(&mut answer, &names));
        assert_eq!(answer["packages"][0]["name"], "hoster.test");

        // A step of a package's work is found by the package's id.
        let mut steps = json!({ "package_id": "p", "steps": [{ "output_path": "/srv/Ab12/x" }] });
        assert_eq!(asked(&steps), ["p"]);
        assert!(hide(&mut steps, &names));
        assert_eq!(steps["steps"][0]["output_path"], "/srv/hoster.test/x");
    }
}
