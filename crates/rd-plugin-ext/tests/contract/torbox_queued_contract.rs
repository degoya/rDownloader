//! A job TorBox parks instead of starting, driven through the real component (RD-1660-05).
//!
//! With every download slot taken TorBox accepts a job, puts it in the account's queue and
//! answers the create call with a `queued_id` and no job identifier. Later it starts the job by
//! itself: the entry leaves `queued/getqueued` and appears in the kind's `mylist` under an
//! identifier of its own. The mock keeps one job and moves it between the two places the way
//! the published document (<https://api.torbox.app/openapi.json>) describes them, so a test
//! reads like the account: queued, started, finished, gone.
//!
//! The document's `404` with `ITEM_NOT_FOUND` for a list that holds nothing and its `files:
//! null` for a download that has not finished are answered as written there.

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
/// The number the queue knows the parked job by, and the one the job gets once it starts.
const QUEUED_ID: u64 = 77;
const JOB_ID: u64 = 4711;

const NZB: &[u8] = br#"<?xml version="1.0"?>
<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb"><file poster="x" date="1" subject="y"/></nzb>"#;

/// One of TorBox's three kinds of job, with the words its endpoints spell it by.
struct Case {
    source: RemoteJobSource,
    area: &'static str,
    create: &'static str,
    /// What `getqueued` calls the kind.
    queue_type: &'static str,
    request_id: &'static str,
    control: &'static str,
    control_id: &'static str,
}

fn cases() -> [Case; 3] {
    [
        Case {
            source: magnet(),
            area: "torrents",
            create: "createtorrent",
            queue_type: "torrent",
            request_id: "torrent_id",
            control: "controltorrent",
            control_id: "torrent_id",
        },
        Case {
            source: RemoteJobSource::Container(NZB.to_vec()),
            area: "usenet",
            create: "createusenetdownload",
            queue_type: "usenet",
            request_id: "usenet_id",
            control: "controlusenetdownload",
            control_id: "usenet_id",
        },
        Case {
            source: RemoteJobSource::Address("https://example.invalid/Example.bin".to_owned()),
            area: "webdl",
            create: "createwebdownload",
            queue_type: "webdl",
            request_id: "web_id",
            control: "controlwebdownload",
            control_id: "webdl_id",
        },
    ]
}

/// Where the account's one job is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Place {
    Nowhere,
    Queued,
    Running,
    Finished,
}

#[derive(Clone, Debug)]
struct Recorded {
    path: String,
    body: String,
}

struct Account {
    area: &'static str,
    create: &'static str,
    queue_type: &'static str,
    /// The digest the plugin derived, which TorBox lists the job under.
    digest: Mutex<String>,
    place: Mutex<Place>,
    /// Whether the create answer names the parked job at all.
    names_it: bool,
    /// TorBox starts the parked job right after the next look at the list.
    starts_after_next_list: Mutex<bool>,
    requests: Mutex<Vec<Recorded>>,
}

impl Account {
    fn new(case: &Case, place: Place, names_it: bool) -> Arc<Self> {
        Arc::new(Self {
            area: case.area,
            create: case.create,
            queue_type: case.queue_type,
            digest: Mutex::new(String::new()),
            place: Mutex::new(place),
            names_it,
            starts_after_next_list: Mutex::new(false),
            requests: Mutex::new(Vec::new()),
        })
    }

    fn put(&self, place: Place) {
        *self.place.lock().expect("place") = place;
    }

    fn place(&self) -> Place {
        *self.place.lock().expect("place")
    }

    fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().expect("requests").clone()
    }

    /// How many jobs the plugin asked TorBox to create.
    fn created(&self) -> usize {
        self.requests()
            .iter()
            .filter(|request| request.path.contains("/create"))
            .count()
    }

    fn job(&self, place: Place) -> Value {
        let finished = place == Place::Finished;
        json!({
            "id": JOB_ID,
            "hash": self.digest.lock().expect("digest").clone(),
            "name": "Example.Release",
            "download_state": if finished { "completed" } else { "downloading" },
            "progress": if finished { 1.0 } else { 0.5 },
            "download_finished": finished,
            "download_present": finished,
            "files": if finished {
                json!([{"id": 0, "name": "Example.Release/a.bin", "short_name": "a.bin", "size": 3}])
            } else {
                Value::Null
            },
        })
    }

    fn list(&self, id: Option<&str>) -> (u16, Value) {
        let place = self.place();
        let held = matches!(place, Place::Running | Place::Finished);
        let answer = match id {
            Some(id) if held && id == JOB_ID.to_string() => found(self.job(place)),
            None if held => found(json!([
                {"id": 9, "hash": "0".repeat(40), "name": "Else", "files": null},
                self.job(place),
            ])),
            _ => not_found(),
        };
        if id.is_none() && std::mem::take(&mut *self.starts_after_next_list.lock().expect("start"))
        {
            self.put(Place::Running);
        }
        answer
    }

    fn queue(&self, id: Option<&str>, kind: Option<&str>) -> (u16, Value) {
        let entry = json!({
            "id": QUEUED_ID,
            "hash": self.digest.lock().expect("digest").clone(),
            "name": "Example.Release",
            "type": self.queue_type,
            "magnet": null,
        });
        // Without a `type` the endpoint answers about torrents.
        if self.place() != Place::Queued || kind.unwrap_or("torrent") != self.queue_type {
            return not_found();
        }
        match id {
            Some(id) if id == QUEUED_ID.to_string() => found(entry),
            Some(_) => not_found(),
            None => found(json!([entry])),
        }
    }

    fn create(&self) -> (u16, Value) {
        let mut data = json!({
            "hash": self.digest.lock().expect("digest").clone(),
            "name": "Example.Release",
        });
        if self.names_it {
            data["queued_id"] = json!(QUEUED_ID);
            self.put(Place::Queued);
        }
        found(data)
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

#[async_trait]
impl ResolverHost for Account {
    async fn http_request(
        &self,
        _client: &ClientIdentity,
        request: HostHttpRequest,
    ) -> Result<HostHttpResponse, Failure> {
        let path = request.url.path().to_owned();
        self.requests.lock().expect("requests").push(Recorded {
            path: path.clone(),
            body: String::from_utf8_lossy(&request.body).into_owned(),
        });
        let asked = |name: &str| {
            request
                .query
                .iter()
                .find(|parameter| parameter.name == name)
                .map(|parameter| parameter.value_template.as_str())
        };
        let area = format!("{API}/{}", self.area);
        let (status, body) = if path == format!("{area}/{}", self.create) {
            self.create()
        } else if path == format!("{area}/mylist") {
            self.list(asked("id"))
        } else if path == format!("{API}/queued/getqueued") {
            self.queue(asked("id"), asked("type"))
        } else if path.contains("/control") {
            self.put(Place::Nowhere);
            found(Value::Null)
        } else {
            (
                404,
                json!({"success": false, "error": "ENDPOINT_NOT_FOUND"}),
            )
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

/// The plugin over this account, and the content key it derives for the case's source.
async fn runners(account: &Arc<Account>, case: &Case) -> (RemoteJobRunners, String) {
    let manifest: PluginManifest = toml::from_str(MANIFEST).expect("the plugin manifest");
    let component = rd_plugin_host::artifact::component("rd-plugin-torbox-jobs");
    let plugin = RemoteJobPlugin::new(manifest, &component, Some(Arc::clone(account) as _))
        .expect("the plugin builds");
    let runners = RemoteJobRunners::from_plugins(vec![plugin]);
    let StartOutcome::Identified { content_key, .. } =
        runners.identify("torbox", &case.source).await
    else {
        panic!("{} is one of TorBox's sources", case.area);
    };
    let (_, digest) = content_key.split_once(':').expect("the kind in front");
    *account.digest.lock().expect("digest") = digest.to_owned();
    (runners, content_key)
}

/// The answer names only a `queued_id`: the job waits while it is parked, runs on once TorBox
/// starts it, and is created exactly once.
#[tokio::test]
async fn a_parked_job_waits_and_runs_on_once_torbox_starts_it() {
    for case in cases() {
        let account = Account::new(&case, Place::Nowhere, true);
        let (runners, key) = runners(&account, &case).await;
        let id = AccountId::new();
        let handle = runners
            .submit(PLUGIN_ID, id, &case.source, &key)
            .await
            .unwrap_or_else(|refusal| panic!("{}: a parked job is a job: {refusal:?}", case.area));

        for _ in 0..2 {
            assert!(
                matches!(
                    runners.poll(PLUGIN_ID, id, &handle).await,
                    PollOutcome::Preparing {
                        retry_after_seconds: Some(_)
                    }
                ),
                "{} waits in the queue",
                case.area
            );
        }

        account.put(Place::Running);
        let PollOutcome::Working(work) = runners.poll(PLUGIN_ID, id, &handle).await else {
            panic!("{} runs once TorBox started it", case.area);
        };
        assert_eq!(work.progress_permille, Some(500));

        account.put(Place::Finished);
        let PollOutcome::Ready(artifacts) = runners.poll(PLUGIN_ID, id, &handle).await else {
            panic!("{} finishes", case.area);
        };
        // The started job's own identifier, never the queue's.
        assert_eq!(
            artifacts[0].url.as_str(),
            format!(
                "https://api.torbox.app{API}/{}/requestdl?{}={JOB_ID}&file_id=0",
                case.area, case.request_id
            )
        );
        assert_eq!(account.created(), 1, "{}", case.area);
    }
}

/// The create answer got lost while TorBox parked the job: the adoption check finds it in the
/// queue, so nothing is submitted a second time.
#[tokio::test]
async fn a_parked_job_whose_answer_was_lost_is_adopted_from_the_queue() {
    for case in cases() {
        let account = Account::new(&case, Place::Queued, true);
        let (runners, key) = runners(&account, &case).await;
        let id = AccountId::new();
        let handle = runners
            .adopt(PLUGIN_ID, id, &key)
            .await
            .unwrap_or_else(|refusal| panic!("{}: {refusal:?}", case.area))
            .unwrap_or_else(|| panic!("{}: found in the queue", case.area));
        assert!(matches!(
            runners.poll(PLUGIN_ID, id, &handle).await,
            PollOutcome::Preparing { .. }
        ));
        account.put(Place::Running);
        assert!(matches!(
            runners.poll(PLUGIN_ID, id, &handle).await,
            PollOutcome::Working(_)
        ));
        assert_eq!(account.created(), 0, "{}", case.area);
    }
}

/// An account that holds nothing answers `404`, which is "no such job" and not a refusal.
#[tokio::test]
async fn an_account_that_holds_nothing_has_nothing_to_adopt() {
    for case in cases() {
        let account = Account::new(&case, Place::Nowhere, true);
        let (runners, key) = runners(&account, &case).await;
        let adopted = runners
            .adopt(PLUGIN_ID, AccountId::new(), &key)
            .await
            .unwrap_or_else(|refusal| panic!("{}: {refusal:?}", case.area));
        assert_eq!(adopted, None, "{}", case.area);
    }
}

/// TorBox starts the job between the look at the list and the look at the queue: it is in
/// neither answer, and it is not gone.
#[tokio::test]
async fn a_job_that_starts_between_two_looks_is_not_lost() {
    for case in cases() {
        let account = Account::new(&case, Place::Nowhere, true);
        let (runners, key) = runners(&account, &case).await;
        let id = AccountId::new();
        let handle = runners
            .submit(PLUGIN_ID, id, &case.source, &key)
            .await
            .unwrap_or_else(|refusal| panic!("{}: {refusal:?}", case.area));
        *account.starts_after_next_list.lock().expect("start") = true;
        assert!(
            matches!(
                runners.poll(PLUGIN_ID, id, &handle).await,
                PollOutcome::Working(_)
            ),
            "{}",
            case.area
        );
    }
}

/// Somebody removed the parked job at TorBox: that ends the row, as it does for a started job.
#[tokio::test]
async fn a_parked_job_removed_at_torbox_ends() {
    for case in cases() {
        let account = Account::new(&case, Place::Nowhere, true);
        let (runners, key) = runners(&account, &case).await;
        let id = AccountId::new();
        let handle = runners
            .submit(PLUGIN_ID, id, &case.source, &key)
            .await
            .unwrap_or_else(|refusal| panic!("{}: {refusal:?}", case.area));
        account.put(Place::Nowhere);
        let PollOutcome::Refused(refusal) = runners.poll(PLUGIN_ID, id, &handle).await else {
            panic!("{}: expected an end", case.area);
        };
        assert_eq!(refusal.code, "torbox_jobs.job_gone");
        assert!(!refusal.retryable);
    }
}

/// An answer without any identifier is still a failure: there is nothing to wait for.
#[tokio::test]
async fn an_answer_without_any_identifier_still_fails() {
    for case in cases() {
        let account = Account::new(&case, Place::Nowhere, false);
        let (runners, key) = runners(&account, &case).await;
        let refusal = runners
            .submit(PLUGIN_ID, AccountId::new(), &case.source, &key)
            .await
            .expect_err("nothing was named");
        assert_eq!(refusal.code, "torbox_jobs.no_job_id", "{}", case.area);
        assert!(!refusal.retryable);
    }
}

/// A confirmed removal reaches the job where it is: in the queue while it is parked, under its
/// own identifier once it started.
#[tokio::test]
async fn a_parked_job_is_removed_where_it_is() {
    for case in cases() {
        for (place, path, field, expected) in [
            (
                Place::Queued,
                format!("{API}/queued/controlqueued"),
                "queued_id",
                QUEUED_ID,
            ),
            (
                Place::Running,
                format!("{API}/{}/{}", case.area, case.control),
                case.control_id,
                JOB_ID,
            ),
        ] {
            let account = Account::new(&case, Place::Nowhere, true);
            let (runners, key) = runners(&account, &case).await;
            let id = AccountId::new();
            let handle = runners
                .submit(PLUGIN_ID, id, &case.source, &key)
                .await
                .unwrap_or_else(|refusal| panic!("{}: {refusal:?}", case.area));
            account.put(place);
            runners
                .discard(PLUGIN_ID, id, &handle)
                .await
                .unwrap_or_else(|refusal| panic!("{}: {refusal:?}", case.area));
            let sent = account.requests().last().cloned().expect("the removal");
            assert_eq!(sent.path, path);
            let body: Value = serde_json::from_str(&sent.body).expect("a JSON body");
            assert_eq!(body["operation"], "delete");
            let named = &body[field];
            assert!(
                named.as_u64() == Some(expected)
                    || named.as_str() == Some(expected.to_string().as_str()),
                "{body}"
            );
        }
    }
}
