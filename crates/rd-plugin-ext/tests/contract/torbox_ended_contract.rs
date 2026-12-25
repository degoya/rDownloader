//! What TorBox has given up, and what the account held before we asked (RD-1670-02).
//!
//! The states are the ones the published document (<https://api.torbox.app/openapi.json>, read
//! on 2026-12-25) names at each kind's `mylist`. For a create call that meets content already
//! waiting it gives `400`, `DIFF_ISSUE` and "Download already queued."; the same word also says
//! that the queue is full. `DUPLICATE_ITEM` is in its list of errors as "This item already
//! exists.", without a create call as the example.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use rd_core::{AccountId, Failure};
use rd_plugin_api::{ClientIdentity, HostHttpRequest, HostHttpResponse, ResolverHost};
use rd_plugin_ext::{PollOutcome, RemoteJobRunners, StartOutcome};
use rd_plugin_host::{
    PluginManifest,
    extension::{RemoteJobPlugin, RemoteJobSource},
};
use serde_json::{Value, json};

use crate::common::remote_job::magnet;

const MANIFEST: &str = include_str!("../../../../plugins/torbox-jobs/manifest.toml");
const PLUGIN_ID: &str = "019d0000-0000-7000-8000-00000000011e";
const API: &str = "/v1/api";
const QUEUED_ID: u64 = 77;
const JOB_ID: u64 = 4711;
const OLD_JOB_ID: u64 = 12;

const NZB: &[u8] = br#"<?xml version="1.0"?>
<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb"><file poster="x" date="1" subject="y"/></nzb>"#;

/// The source and the endpoint area of each of TorBox's three kinds.
fn cases() -> [(RemoteJobSource, &'static str); 3] {
    [
        (magnet(), "torrents"),
        (RemoteJobSource::Container(NZB.to_vec()), "usenet"),
        (
            RemoteJobSource::Address("https://example.invalid/Example.bin".to_owned()),
            "webdl",
        ),
    ]
}

/// One account: what it lists, what it has parked, and what it says to a create call.
#[derive(Default)]
struct Account {
    digest: Mutex<String>,
    /// Identifier and `download_state` of each listed job, all of the same content.
    listed: Mutex<Vec<(u64, &'static str)>>,
    parked: Mutex<bool>,
    create: Mutex<Option<(u16, Value)>>,
    /// Answers every look at the list with a spent request budget.
    busy: Mutex<bool>,
    paths: Mutex<Vec<String>>,
}

impl Account {
    fn lists(&self, jobs: &[(u64, &'static str)]) {
        *self.listed.lock().expect("listed") = jobs.to_vec();
    }

    fn parks(&self) {
        *self.parked.lock().expect("parked") = true;
    }

    fn answers_create(&self, status: u16, body: Value) {
        *self.create.lock().expect("create") = Some((status, body));
    }

    fn asked(&self, part: &str) -> usize {
        self.paths
            .lock()
            .expect("paths")
            .iter()
            .filter(|path| path.contains(part))
            .count()
    }

    fn list(&self, id: Option<&str>) -> (u16, Value) {
        if *self.busy.lock().expect("busy") {
            return (429, json!({"success": false, "error": null, "data": null}));
        }
        let hash = self.digest.lock().expect("digest").clone();
        let jobs: Vec<Value> = self
            .listed
            .lock()
            .expect("listed")
            .iter()
            .filter(|(job, _)| id.is_none_or(|id| id == job.to_string()))
            .map(|(job, state)| {
                json!({
                    "id": job, "hash": hash, "name": "Example.Release", "download_state": state,
                    "progress": 0.5, "download_finished": false, "download_present": false,
                    "files": null,
                })
            })
            .collect();
        match (id, jobs.as_slice()) {
            (_, []) => not_found(),
            (Some(_), [job, ..]) => found(job.clone()),
            (None, _) => found(Value::Array(jobs)),
        }
    }

    fn queue(&self) -> (u16, Value) {
        if !*self.parked.lock().expect("parked") {
            return not_found();
        }
        let hash = self.digest.lock().expect("digest").clone();
        found(json!([{"id": QUEUED_ID, "hash": hash, "name": "Example.Release"}]))
    }
}

fn found(data: Value) -> (u16, Value) {
    (200, json!({"success": true, "error": null, "data": data}))
}

fn not_found() -> (u16, Value) {
    (
        404,
        json!({"success": true, "error": "ITEM_NOT_FOUND", "data": null}),
    )
}

fn refused(word: &str) -> Value {
    json!({"success": false, "error": word, "detail": "prose", "data": null})
}

#[async_trait]
impl ResolverHost for Account {
    async fn http_request(
        &self,
        _client: &ClientIdentity,
        request: HostHttpRequest,
    ) -> Result<HostHttpResponse, Failure> {
        let path = request.url.path().to_owned();
        self.paths.lock().expect("paths").push(path.clone());
        let id = request
            .query
            .iter()
            .find(|parameter| parameter.name == "id")
            .map(|parameter| parameter.value_template.as_str());
        let (status, body) = if path.contains("/create") {
            let answer = self.create.lock().expect("create").clone();
            answer.expect("a create answer")
        } else if path.ends_with("/mylist") {
            self.list(id)
        } else if path == format!("{API}/queued/getqueued") {
            self.queue()
        } else {
            (404, refused("ENDPOINT_NOT_FOUND"))
        };
        Ok(HostHttpResponse {
            status,
            final_url: request.url.clone(),
            headers: Vec::new(),
            body: body.to_string().into_bytes(),
        })
    }

    async fn secret_available(&self, _account_id: AccountId, reference: &str) -> bool {
        reference == "torbox_api_key"
    }
}

/// An account, the plugin over it, and the content key the plugin derives for `source`.
async fn account(source: &RemoteJobSource) -> (Arc<Account>, RemoteJobRunners, String) {
    let account = Arc::new(Account::default());
    let manifest: PluginManifest = toml::from_str(MANIFEST).expect("the plugin manifest");
    let component = rd_plugin_host::artifact::component("rd-plugin-torbox-jobs");
    let plugin = RemoteJobPlugin::new(manifest, &component, Some(Arc::clone(&account) as _))
        .expect("the plugin builds");
    let runners = RemoteJobRunners::from_plugins(vec![plugin]);
    let StartOutcome::Identified { content_key, .. } = runners.identify("torbox", source).await
    else {
        panic!("one of TorBox's sources");
    };
    let (_, digest) = content_key.split_once(':').expect("the kind in front");
    *account.digest.lock().expect("digest") = digest.to_owned();
    (account, runners, content_key)
}

/// A job that was running and that TorBox then lists under `state`, polled once.
async fn polled_in(source: &RemoteJobSource, state: &'static str) -> PollOutcome {
    let (account, runners, key) = account(source).await;
    account.lists(&[(JOB_ID, "downloading")]);
    let id = AccountId::new();
    let handle = runners
        .adopt(PLUGIN_ID, id, &key)
        .await
        .expect("an answer")
        .expect("the running job");
    account.lists(&[(JOB_ID, state)]);
    runners.poll(PLUGIN_ID, id, &handle).await
}

#[tokio::test]
async fn a_job_torbox_has_given_up_ends_under_a_hint_that_fits() {
    for (source, area) in cases() {
        for (state, code) in [
            ("failed", "torbox_jobs.job_failed"),
            ("failed (encrypted)", "torbox_jobs.job_failed"),
            ("failed (Mediafire Download)", "torbox_jobs.job_failed"),
            ("missing", "torbox_jobs.job_gone"),
            ("expired", "torbox_jobs.job_gone"),
            ("reported missing", "torbox_jobs.job_gone"),
        ] {
            let PollOutcome::Refused(refusal) = polled_in(&source, state).await else {
                panic!("{area}: \"{state}\" is an end");
            };
            assert_eq!(refusal.code, code, "{area}: {state}");
            assert!(!refusal.retryable, "{area}: {state}");
            // The reason is the provider's text and is not shown.
            assert!(!refusal.message.contains("Mediafire"), "{area}: {state}");
        }
    }
}

#[tokio::test]
async fn an_unknown_word_and_a_stalled_job_go_on() {
    for (source, area) in cases() {
        assert!(
            matches!(
                polled_in(&source, "teleporting").await,
                PollOutcome::Preparing { .. }
            ),
            "{area}"
        );
        assert!(
            matches!(
                polled_in(&source, "stalled (no seeds)").await,
                PollOutcome::Working(_)
            ),
            "{area}"
        );
    }
}

/// The person added the same content at TorBox: the create call is refused, and the job that is
/// there is followed instead, whether it runs or waits in the queue.
#[tokio::test]
async fn a_job_the_account_already_holds_is_taken_over() {
    for (source, area) in cases() {
        for (status, word) in [(400, "DIFF_ISSUE"), (409, "DUPLICATE_ITEM")] {
            for parked in [false, true] {
                let (account, runners, key) = account(&source).await;
                account.answers_create(status, refused(word));
                if parked {
                    account.parks();
                } else {
                    account.lists(&[(JOB_ID, "downloading")]);
                }
                let id = AccountId::new();
                let handle = runners
                    .submit(PLUGIN_ID, id, &source, &key)
                    .await
                    .unwrap_or_else(|refusal| panic!("{area}, {word}, {parked}: {refusal:?}"));
                let polled = runners.poll(PLUGIN_ID, id, &handle).await;
                if parked {
                    assert!(matches!(polled, PollOutcome::Preparing { .. }), "{area}");
                } else {
                    assert_eq!(handle.remote_id, JOB_ID.to_string(), "{area}");
                    assert!(matches!(polled, PollOutcome::Working(_)), "{area}");
                }
                assert_eq!(account.asked("/create"), 1, "{area}: nothing is sent twice");
            }
        }
    }
}

/// Nothing to take over -- a full queue answers with the same word, and a job that has ended is
/// no job to follow -- leaves the refusal as it was.
#[tokio::test]
async fn a_refusal_stays_one_when_there_is_no_job_to_take_over() {
    for (source, area) in cases() {
        for (status, word, code) in [
            // A word the plugin has no hint for is reported under its HTTP status.
            (400, "DIFF_ISSUE", "torbox_jobs.http_error"),
            (409, "DUPLICATE_ITEM", "torbox_jobs.job_exists"),
        ] {
            for ended in [None, Some((OLD_JOB_ID, "expired"))] {
                let (account, runners, key) = account(&source).await;
                account.answers_create(status, refused(word));
                account.lists(ended.as_slice());
                let refusal = runners
                    .submit(PLUGIN_ID, AccountId::new(), &source, &key)
                    .await
                    .expect_err("nothing to follow");
                assert_eq!(refusal.code, code, "{area}: {word}, {ended:?}");
                assert!(!refusal.retryable, "{area}: {word}, {ended:?}");
            }
        }
    }
}

/// Every other refusal costs no further request.
#[tokio::test]
async fn another_refusal_looks_for_nothing() {
    let (source, _) = &cases()[0];
    let (account, runners, key) = account(source).await;
    account.answers_create(400, refused("DOWNLOAD_TOO_LARGE"));
    account.lists(&[(JOB_ID, "downloading")]);
    let refusal = runners
        .submit(PLUGIN_ID, AccountId::new(), source, &key)
        .await
        .expect_err("too large");
    assert_eq!(refusal.code, "torbox_jobs.too_large");
    assert_eq!(account.asked("/mylist"), 0);
}

/// The look itself meets a spent request budget: that is a wait, after which the host asks what
/// the account holds, and not the end of the job.
#[tokio::test]
async fn a_look_that_has_to_wait_does_not_end_the_job() {
    let (source, _) = &cases()[0];
    let (account, runners, key) = account(source).await;
    account.answers_create(409, refused("DUPLICATE_ITEM"));
    *account.busy.lock().expect("busy") = true;
    let refusal = runners
        .submit(PLUGIN_ID, AccountId::new(), source, &key)
        .await
        .expect_err("nothing is known yet");
    assert!(refusal.retryable, "{refusal:?}");
}

/// An older, ended job of the same content does not stand in for the one that is parked.
#[tokio::test]
async fn an_ended_job_does_not_hide_a_parked_one() {
    for (source, area) in cases() {
        let (account, runners, key) = account(&source).await;
        let (status, body) = found(json!({"queued_id": QUEUED_ID}));
        account.answers_create(status, body);
        account.lists(&[(OLD_JOB_ID, "expired")]);
        account.parks();
        let id = AccountId::new();
        let handle = runners
            .submit(PLUGIN_ID, id, &source, &key)
            .await
            .unwrap_or_else(|refusal| panic!("{area}: {refusal:?}"));
        assert!(
            matches!(
                runners.poll(PLUGIN_ID, id, &handle).await,
                PollOutcome::Preparing { .. }
            ),
            "{area}: still parked"
        );
        // It started: the running job is the one that is read, wherever it stands in the list.
        *account.parked.lock().expect("parked") = false;
        account.lists(&[(OLD_JOB_ID, "expired"), (JOB_ID, "downloading")]);
        assert!(
            matches!(
                runners.poll(PLUGIN_ID, id, &handle).await,
                PollOutcome::Working(_)
            ),
            "{area}: started"
        );
        // Once only ended jobs are left, so has this one.
        account.lists(&[(JOB_ID, "failed (uploading)")]);
        let PollOutcome::Refused(refusal) = runners.poll(PLUGIN_ID, id, &handle).await else {
            panic!("{area}: ended");
        };
        assert_eq!(refusal.code, "torbox_jobs.job_failed", "{area}");
    }
}

/// After a submit without an answer the host asks what the account holds. A job that has ended
/// is nothing to continue; the content is handed over again instead.
#[tokio::test]
async fn an_ended_job_is_not_adopted() {
    for (source, area) in cases() {
        let (account, runners, key) = account(&source).await;
        account.lists(&[(OLD_JOB_ID, "missing")]);
        let adopted = runners
            .adopt(PLUGIN_ID, AccountId::new(), &key)
            .await
            .unwrap_or_else(|refusal| panic!("{area}: {refusal:?}"));
        assert_eq!(adopted, None, "{area}");
    }
}
