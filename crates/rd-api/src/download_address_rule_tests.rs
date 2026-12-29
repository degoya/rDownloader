//! Every answer with a download address has a decision who reads it whole (RD-1650-28).
//!
//! The OpenAPI document is walked: a text field whose name or format says "address", reached from
//! an answer of a route a caller without `api:queue` may call, stands in one of the two tables
//! below, and a route that answers a download address shortens it or is named with a reason. A new
//! field or a new route of that kind turns this red until it is decided
//! (`rd_api_core::download_addresses`).

use std::collections::{BTreeMap, BTreeSet};

use axum::http::Method;
use rd_api_core::{download_addresses::shortened_on, scope_policy};
use rd_core::Scope;
use serde_json::Value;

/// Parts of a field's name that say it holds an address.
const WORDS: &[&str] = &[
    "url", "uri", "link", "magnet", "referr", "address", "href", "endpoint", "source",
];

/// The fields that hold a download address.
const DOWNLOAD_ADDRESSES: &[&str] = &[
    "CandidateSource.url",
    "CapturedRequest.effective_url",
    "CapturedRequest.referrer",
    "CollectorPickResponse.address",
    "DownloadFile.source",
    "DownloadSourceView.url",
    "HistoryEntry.sources",
    "IndexerSearchHit.magnet",
    "LinkCandidate.url",
    "MediaInfo.page_url",
    "MediaSelection.page_url",
    "PendingWidget.page_url",
    "ReplayPreviewResponse.effective_url",
    "ReplayPreviewResponse.url",
    "SubscriptionItem.url",
    "TrackerView.url",
];

/// The fields that hold none, and what they hold.
const OTHER: &[(&str, &str)] = &[
    ("AboutLink.url", "rDownloader's own pages"),
    (
        "Action.links",
        "what an automation adds, as its author wrote it",
    ),
    (
        "AuditRecordResponse.client_address",
        "the address of a machine",
    ),
    ("AuthFlow.verification_url", "opened to sign in"),
    (
        "AuthProfileTestResponse.url",
        "the address the caller asked to test",
    ),
    ("BundleAreaAction.links", "what an automation adds"),
    ("BundleAreaStreamChannel.url", "a settings backup"),
    (
        "BundleAreaSubscription.source_categories",
        "a category's name",
    ),
    ("BundleAreaSubscription.url", "a settings backup"),
    ("BundleIndexer.url", "a settings backup"),
    ("BundleProxyProfile.endpoint", "a settings backup"),
    ("BundleStreamChannel.url", "a settings backup"),
    ("BundleSubscription.source_categories", "a category's name"),
    ("BundleSubscription.url", "a settings backup"),
    (
        "CaptchaConfigResponse.endpoint",
        "a stored entry, edited as it is read",
    ),
    (
        "CaptureShortcuts.add_all_from_linkgrabber",
        "a key combination",
    ),
    (
        "CaptureShortcuts.add_all_from_linkgrabber_paused",
        "a key combination",
    ),
    ("CaptureShortcuts.link", "a key combination"),
    ("CategoryImportCandidate.source_folder", "a path on disk"),
    ("CategoryMapping.source_category", "a category's name"),
    ("CollectorBatch.source_label", "a name"),
    ("Indexer.url", "a stored entry, edited as it is read"),
    ("IndexerSearchHit.cover_url", "a picture beside a hit"),
    (
        "InstalledPluginResponse.support_url",
        "the publisher's page",
    ),
    (
        "LogoutResponse.provider_logout_url",
        "opened to sign in or out",
    ),
    (
        "MalwareScannerTestResponse.address",
        "the scanner the settings name",
    ),
    (
        "ManagedToolsResponse.manifest_url",
        "where the helper programs come from",
    ),
    ("NetworkInterface.addresses", "the address of a machine"),
    (
        "NotificationTarget.endpoint",
        "a stored entry, edited as it is read",
    ),
    ("NzbImport.source_path", "a path on disk"),
    (
        "ObjectStorageProfile.endpoint",
        "a stored entry, edited as it is read",
    ),
    ("OidcIdentity.linked_at", "a time"),
    (
        "OidcLinkStart.authorization_url",
        "opened to sign in or out",
    ),
    ("OidcSettings.redirect_uri", "opened to sign in or out"),
    ("OidcStartResponse.authorization_url", "opened to sign in"),
    (
        "PluginRepositoryResponse.url",
        "a stored entry, edited as it is read",
    ),
    (
        "PluginClaimsResponse.links",
        "the links a plugin takes, as its manifest names them",
    ),
    ("PostprocessStep.source_path", "a path on disk"),
    (
        "ProxyProfile.endpoint",
        "a stored entry, edited as it is read",
    ),
    ("ReconnectAttempt.new_address", "the address of a machine"),
    ("ReconnectAttempt.old_address", "the address of a machine"),
    ("RemoteJob.source_name", "a name"),
    ("SettingsResponse.clamd_address", "a setting"),
    ("SettingsResponse.dlc_service_endpoint", "a setting"),
    ("SettingsResponse.external_url", "a setting"),
    ("SettingsResponse.managed_tools_manifest_url", "a setting"),
    ("SettingsResponse.otlp_endpoint", "a setting"),
    ("SettingsResponse.reconnect_ip_check_urls", "a setting"),
    ("SettingsResponse.record_streamlink_executable", "a setting"),
    ("SettingsResponse.torrent_ip_blocklist_url", "a setting"),
    ("StorageOperationResponse.source_path", "a path on disk"),
    ("StreamChannel.url", "a stored entry, edited as it is read"),
    ("Subscription.source_categories", "a category's name"),
    ("Subscription.url", "a stored entry, edited as it is read"),
    ("SubscriptionItem.source_category", "a category's name"),
    (
        "TestSiteRuleResponse.address",
        "the page the caller asked to test",
    ),
    (
        "TestedGroupLinkResponse.url",
        "the page the caller asked to test",
    ),
    (
        "TestedLinkResponse.url",
        "the page the caller asked to test",
    ),
    ("ThirdPartyPackage.source", "a name"),
    ("TorrentNetworkStatus.ip_blocklist_url", "a setting"),
    ("TorrentPeerEntry.address", "the address of a machine"),
    ("TotpEnrolment.provisioning_uri", "opened to sign in or out"),
    ("UpdateOffer.changelog_url", "a release of rDownloader"),
    ("UpdateOffer.download_url", "a release of rDownloader"),
    ("UpdateOffer.release_url", "a release of rDownloader"),
    (
        "WebPushSubscription.endpoint",
        "a stored entry, edited as it is read",
    ),
];

/// Routes that answer a download address whole to a caller who may not operate the queue.
const WHOLE: &[(&str, &str, &str)] = &[
    (
        "GET",
        "/api/v1/capture/captchas",
        "the page has to be opened to solve the captcha",
    ),
    (
        "POST",
        "/api/v1/indexers/search",
        "a hit is handed back to be grabbed; its key is already replaced",
    ),
];

type Fields = BTreeSet<String>;

/// Whether the schema is a text, a list of texts or a map to texts.
fn is_text(schema: &Value) -> bool {
    let named = |name: &str| match &schema["type"] {
        Value::String(kind) => kind == name,
        Value::Array(kinds) => kinds.iter().any(|kind| kind == name),
        _ => false,
    };
    named("string")
        || (named("array") && is_text(&schema["items"]))
        || (named("object")
            && schema.get("properties").is_none()
            && is_text(&schema["additionalProperties"]))
}

fn is_uri(schema: &Value) -> bool {
    schema["format"] == "uri" || schema.get("items").is_some_and(is_uri)
}

/// Collects the address fields `schema` reaches, as `Schema.field`.
fn collect(
    schema: &Value,
    owner: &str,
    schemas: &Value,
    seen: &mut BTreeSet<String>,
    found: &mut Fields,
) {
    if let Some(reference) = schema["$ref"].as_str() {
        let name = reference.rsplit('/').next().unwrap_or_default();
        if seen.insert(name.to_owned()) {
            collect(&schemas[name], name, schemas, seen, found);
        }
        return;
    }
    for (field, nested) in schema["properties"].as_object().into_iter().flatten() {
        let named = WORDS.iter().any(|word| field.contains(word));
        if is_uri(nested) || (named && is_text(nested)) {
            found.insert(format!("{owner}.{field}"));
        }
        collect(nested, owner, schemas, seen, found);
    }
    for part in ["allOf", "oneOf", "anyOf"] {
        for nested in schema[part].as_array().into_iter().flatten() {
            collect(nested, owner, schemas, seen, found);
        }
    }
    for part in ["items", "additionalProperties"] {
        if let Some(nested) = schema.get(part) {
            collect(nested, owner, schemas, seen, found);
        }
    }
}

/// The address fields of every route a caller without the queue scope may call.
fn answers() -> BTreeMap<(String, String), Fields> {
    let document = crate::openapi_document().expect("the document");
    let document = serde_json::to_value(document).expect("json");
    let schemas = &document["components"]["schemas"];
    let mut answers = BTreeMap::new();
    for (path, operations) in document["paths"].as_object().expect("paths") {
        for (method, operation) in operations.as_object().expect("operations") {
            let Some(responses) = operation["responses"].as_object() else {
                continue;
            };
            let method = method.to_uppercase();
            let asked = Method::from_bytes(method.as_bytes()).expect("a method");
            let queue = scope_policy::Requirement::Scope(Scope::Queue);
            if scope_policy::requirement(path, &asked) == Some(queue) {
                continue;
            }
            let mut found = Fields::new();
            for response in responses.values() {
                for body in response["content"].as_object().into_iter().flatten() {
                    let mut seen = BTreeSet::new();
                    collect(
                        &body.1["schema"],
                        "(inline)",
                        schemas,
                        &mut seen,
                        &mut found,
                    );
                }
            }
            if !found.is_empty() {
                answers.insert((method, path.clone()), found);
            }
        }
    }
    answers
}

#[test]
fn every_address_field_says_what_it_holds() {
    let found: Fields = answers().into_values().flatten().collect();
    let decided: Fields = DOWNLOAD_ADDRESSES
        .iter()
        .chain(OTHER.iter().map(|(field, _)| field))
        .map(|field| (*field).to_owned())
        .collect();
    let open: Vec<_> = found.difference(&decided).collect();
    assert!(
        open.is_empty(),
        "{open:?}: a download address goes into DOWNLOAD_ADDRESSES, anything else into OTHER"
    );
    let stale: Vec<_> = decided.difference(&found).collect();
    assert!(stale.is_empty(), "{stale:?}: no answer has these fields");
    assert_eq!(
        decided.len(),
        DOWNLOAD_ADDRESSES.len() + OTHER.len(),
        "a field stands in one table, once"
    );
}

#[test]
fn every_answer_with_a_download_address_shortens_it() {
    let answers = answers();
    let carries = |fields: &Fields| {
        DOWNLOAD_ADDRESSES
            .iter()
            .any(|field| fields.contains(*field))
    };
    for ((method, path), fields) in &answers {
        if !carries(fields) {
            continue;
        }
        let asked = Method::from_bytes(method.as_bytes()).expect("a method");
        let whole = WHOLE
            .iter()
            .any(|(by, route, _)| by == method && route == path);
        assert_ne!(
            shortened_on(path, &asked),
            whole,
            "{method} {path} answers {fields:?}: it belongs into \
             rd_api_core::download_addresses, or into WHOLE with a reason"
        );
    }
    for (method, path, _) in WHOLE {
        let fields = answers.get(&((*method).to_owned(), (*path).to_owned()));
        assert!(fields.is_some_and(carries), "{method} {path}: a stale row");
    }
}
