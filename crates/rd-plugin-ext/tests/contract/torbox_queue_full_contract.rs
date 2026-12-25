//! A create call TorBox refuses because its own queue is full (RD-1680-01).
//!
//! The published document (<https://api.torbox.app/openapi.json>, read on 2026-12-25) gives
//! `400 DIFF_ISSUE` with "You have reached the maximum queued downloads limit of 1000" for all
//! three kinds, and the same word with "Download already queued". The sentence is not read, so
//! what the account holds tells the two apart.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use rd_core::{AccountId, Failure};
use rd_plugin_api::{
    ClientIdentity, HostHttpRequest, HostHttpResponse, ResolvedHeader, ResolverHost,
};
use rd_plugin_ext::{JobRefusal, PollOutcome, RemoteJobRunners, StartOutcome};
use rd_plugin_host::{
    PluginManifest,
    extension::{RemoteJobHandle, RemoteJobPlugin, RemoteJobSource},
};
use serde_json::{Value, json};

use crate::common::remote_job::magnet;

const MANIFEST: &str = include_str!("../../../../plugins/torbox-jobs/manifest.toml");
const PLUGIN_ID: &str = "019d0000-0000-7000-8000-00000000011e";
const FULL: &str = "torbox_jobs.queue_full";
const KINDS: [&str; 3] = ["torrent", "usenet", "webdl"];

const NZB: &[u8] = br#"<?xml version="1.0"?>
<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb"><file poster="x" date="1" subject="y"/></nzb>"#;

/// The source of each kind, in the order of [`KINDS`].
fn sources() -> [RemoteJobSource; 3] {
    [
        magnet(),
        RemoteJobSource::Container(NZB.to_vec()),
        RemoteJobSource::Address("https://example.invalid/Example.bin".to_owned()),
    ]
}

#[derive(Default)]
struct Account {
    /// How many foreign jobs of each kind are parked.
    parked: Mutex<[usize; 3]>,
    /// The digest of a job of ours that is parked as well, last in its queue.
    ours: Mutex<Option<(usize, String)>>,
    /// The word a create call is refused with, its status and the `Retry-After` beside it.
    refusal: Mutex<(u16, &'static str, Option<u64>)>,
    creates: Mutex<usize>,
}

impl Account {
    fn queue(&self, kind: Option<&str>, limit: Option<&str>) -> (u16, Value) {
        let kind = kind.unwrap_or("torrent");
        let index = KINDS
            .iter()
            .position(|known| *known == kind)
            .expect("one of the kinds");
        let mut entries: Vec<Value> = (0..self.parked.lock().expect("parked")[index])
            .map(|number| json!({"id": number, "hash": "0".repeat(40), "name": "Else"}))
            .collect();
        if let Some((ours, digest)) = &*self.ours.lock().expect("ours")
            && *ours == index
        {
            entries.push(json!({"id": 77_777, "hash": digest, "name": "Example.Release"}));
        }
        entries.truncate(limit.map_or(1000, |limit| limit.parse().expect("a number")));
        if entries.is_empty() {
            return not_found();
        }
        (
            200,
            json!({"success": true, "error": null, "data": entries}),
        )
    }
}

fn not_found() -> (u16, Value) {
    (
        404,
        json!({"success": true, "error": "ITEM_NOT_FOUND", "data": null}),
    )
}

#[async_trait]
impl ResolverHost for Account {
    async fn http_request(
        &self,
        _client: &ClientIdentity,
        request: HostHttpRequest,
    ) -> Result<HostHttpResponse, Failure> {
        let path = request.url.path().to_owned();
        let asked = |name: &str| {
            request
                .query
                .iter()
                .find(|parameter| parameter.name == name)
                .map(|parameter| parameter.value_template.as_str())
        };
        let mut headers = Vec::new();
        let (status, body) = if path.contains("/create") {
            *self.creates.lock().expect("creates") += 1;
            let (status, word, retry_after) = *self.refusal.lock().expect("refusal");
            headers.extend(retry_after.map(|seconds| ResolvedHeader {
                name: "Retry-After".to_owned(),
                value: seconds.to_string(),
            }));
            (
                status,
                json!({"success": false, "error": word, "detail": "prose", "data": null}),
            )
        } else if path.ends_with("/queued/getqueued") {
            self.queue(asked("type"), asked("limit"))
        } else {
            not_found()
        };
        Ok(HostHttpResponse {
            status,
            final_url: request.url.clone(),
            headers,
            body: body.to_string().into_bytes(),
        })
    }

    async fn secret_available(&self, _account_id: AccountId, reference: &str) -> bool {
        reference == "torbox_api_key"
    }
}

/// One source, the account it goes to, and the plugin between them.
struct Case {
    account: Arc<Account>,
    runners: RemoteJobRunners,
    source: RemoteJobSource,
    key: String,
}

impl Case {
    async fn new(source: RemoteJobSource, parked: [usize; 3]) -> Self {
        let account = Arc::new(Account::default());
        *account.parked.lock().expect("parked") = parked;
        let case_account = Arc::clone(&account);
        let manifest: PluginManifest = toml::from_str(MANIFEST).expect("the plugin manifest");
        let component = rd_plugin_host::artifact::component("rd-plugin-torbox-jobs");
        let plugin = RemoteJobPlugin::new(manifest, &component, Some(case_account as _))
            .expect("the plugin builds");
        let runners = RemoteJobRunners::from_plugins(vec![plugin]);
        let StartOutcome::Identified { content_key, .. } =
            runners.identify("torbox", &source).await
        else {
            panic!("one of TorBox's sources");
        };
        let case = Self {
            account,
            runners,
            source,
            key: content_key,
        };
        case.refuses(400, "DIFF_ISSUE", None);
        case
    }

    fn refuses(&self, status: u16, word: &'static str, retry_after: Option<u64>) {
        *self.account.refusal.lock().expect("refusal") = (status, word, retry_after);
    }

    async fn submit(&self) -> Result<RemoteJobHandle, JobRefusal> {
        self.runners
            .submit(PLUGIN_ID, AccountId::new(), &self.source, &self.key)
            .await
    }

    async fn adopt(&self) -> Result<Option<RemoteJobHandle>, JobRefusal> {
        self.runners
            .adopt(PLUGIN_ID, AccountId::new(), &self.key)
            .await
    }

    fn creates(&self) -> usize {
        *self.account.creates.lock().expect("creates")
    }
}

/// The three queues share one limit, so a queue is full whatever it is filled with.
#[tokio::test]
async fn a_full_queue_is_a_wait() {
    for (index, source) in sources().into_iter().enumerate() {
        let mut own = [0; 3];
        own[index] = 1000;
        // Slots free up while the plugin looks, so a few missing entries are still a full queue.
        for parked in [own, [400, 300, 300], [330, 320, 320]] {
            let case = Case::new(source.clone(), parked).await;
            let refusal = case.submit().await.expect_err("no room");
            assert_eq!(refusal.code, FULL, "{} {parked:?}", KINDS[index]);
            assert!(refusal.retryable, "{} {parked:?}", KINDS[index]);
            assert_eq!(refusal.retry_after_seconds, Some(900));
            assert_eq!(case.creates(), 1, "one create call and no loop");
        }
    }
}

#[tokio::test]
async fn a_wait_torbox_names_is_the_one_that_is_used() {
    let [source, ..] = sources();
    let case = Case::new(source, [1000, 0, 0]).await;
    case.refuses(400, "DIFF_ISSUE", Some(1800));
    let refusal = case.submit().await.expect_err("no room");
    assert_eq!(refusal.code, FULL);
    assert_eq!(refusal.retry_after_seconds, Some(1800));
}

/// The same word with room in the queue and no job to follow says nothing that waiting could
/// change, and every other refusal is what it was, however full the queue is.
#[tokio::test]
async fn a_refusal_that_is_not_about_the_queue_ends_the_job() {
    for source in sources() {
        for (parked, status, word, code) in [
            ([0; 3], 400, "DIFF_ISSUE", "torbox_jobs.http_error"),
            ([300; 3], 400, "DIFF_ISSUE", "torbox_jobs.http_error"),
            (
                [1000, 0, 0],
                409,
                "DUPLICATE_ITEM",
                "torbox_jobs.job_exists",
            ),
            (
                [1000, 0, 0],
                400,
                "DOWNLOAD_TOO_LARGE",
                "torbox_jobs.too_large",
            ),
        ] {
            let case = Case::new(source.clone(), parked).await;
            case.refuses(status, word, None);
            let refusal = case.submit().await.expect_err("refused");
            assert_eq!(refusal.code, code, "{word} {parked:?}");
            assert!(!refusal.retryable, "{word} {parked:?}");
        }
    }
}

/// "Download already queued", in a queue that is full: the job that is there is followed.
#[tokio::test]
async fn a_job_in_a_full_queue_is_taken_over() {
    for (index, source) in sources().into_iter().enumerate() {
        let mut parked = [0; 3];
        parked[index] = 999;
        let case = Case::new(source, parked).await;
        let (_, digest) = case.key.split_once(':').expect("the kind in front");
        *case.account.ours.lock().expect("ours") = Some((index, digest.to_owned()));
        let handle = case.submit().await.expect("the parked job");
        let polled = case
            .runners
            .poll(PLUGIN_ID, AccountId::new(), &handle)
            .await;
        assert!(matches!(polled, PollOutcome::Preparing { .. }));
        let adopted = case.adopt().await.expect("an answer").expect("the job");
        assert_eq!(adopted.remote_id, handle.remote_id);
        assert_eq!(case.creates(), 1);
    }
}

/// The look before the next hand-over sees whether there is room at all, which spares the
/// create call TorBox counts per hour. Only a queue at its limit is certain to refuse one.
#[tokio::test]
async fn the_look_before_the_next_hand_over_waits_on_while_the_queue_is_full() {
    for (index, source) in sources().into_iter().enumerate() {
        let mut parked = [0; 3];
        parked[index] = 1000;
        let case = Case::new(source, parked).await;
        let refusal = case.adopt().await.expect_err("no room");
        assert_eq!(refusal.code, FULL, "{}", KINDS[index]);
        assert!(refusal.retryable);
        case.account.parked.lock().expect("parked")[index] = 999;
        assert_eq!(case.adopt().await, Ok(None), "{}", KINDS[index]);
        assert_eq!(case.creates(), 0);
    }
}

/// The limit is one for the three queues together, so the look adds them up as well.
#[tokio::test]
async fn the_look_before_the_next_hand_over_counts_all_three_queues() {
    for (index, source) in sources().into_iter().enumerate() {
        let case = Case::new(source, [400, 300, 300]).await;
        let refusal = case.adopt().await.expect_err("no room");
        assert_eq!(refusal.code, FULL, "{}", KINDS[index]);
        assert!(refusal.retryable);
        case.account.parked.lock().expect("parked")[2] = 299;
        assert_eq!(case.adopt().await, Ok(None), "{}", KINDS[index]);
        assert_eq!(case.creates(), 0);
    }
}
