//! Store, instance and call in one place, and the execution history kept there (RD-1560-12).
//!
//! Every extension type used to instantiate its component and call the guest on its own,
//! thirty times over, and none of them wrote the history `GET /plugins/{id}/executions`
//! reads: a crawler that ran out of fuel or a notifier that trapped left no trace a person
//! could quote, unlike a resolver. [`ExtensionRuntime::invoke`] is now the one way a wrapper
//! reaches its guest, and it files every call.

use std::{future::Future, sync::Arc};

use anyhow::Result;
use rd_core::Failure;
use wasmtime::Store;

use super::{
    AuthProvider, ExtensionRuntime, FolderCrawler, IntakeParser, MetadataEnricher, NotifierPlugin,
    OAuthProvider, PostprocessPlugin, RemoteJobPlugin, StoragePlugin, StreamTransformProvider,
    bindings,
};
use crate::{
    ExecutionLog,
    component::{
        component_failure_of, from_wit_failure, rdownloader::plugin::types::Failure as WitFailure,
    },
    runtime::PluginStoreState,
};

/// A typed pre-instance of one extension world: what [`ExtensionRuntime::invoke`] instantiates.
pub(crate) trait WorldPre {
    /// The instantiated world, whose exports the call reaches.
    type Instance;

    /// Instantiates the component in `store`.
    fn instantiate_in(
        &self,
        store: &mut Store<PluginStoreState>,
    ) -> impl Future<Output = wasmtime::Result<Self::Instance>> + Send;
}

macro_rules! world_pre {
    ($($module:ident :: $pre:ident => $instance:ident),* $(,)?) => {
        $(
            impl WorldPre for bindings::$module::$pre<PluginStoreState> {
                type Instance = bindings::$module::$instance;

                async fn instantiate_in(
                    &self,
                    store: &mut Store<PluginStoreState>,
                ) -> wasmtime::Result<Self::Instance> {
                    self.instantiate_async(store).await
                }
            }
        )*
    };
}

world_pre!(
    intake::IntakePluginPre => IntakePlugin,
    intake_mirrors::IntakeMirrorsPluginPre => IntakeMirrorsPlugin,
    auth::AuthPluginPre => AuthPlugin,
    oauth::OauthPluginPre => OauthPlugin,
    crawler::CrawlerPluginPre => CrawlerPlugin,
    remote_job::RemoteJobPluginPre => RemoteJobPlugin,
    enricher::EnricherPluginPre => EnricherPlugin,
    notifier::NotifierPluginPre => NotifierPlugin,
    stream_transform::StreamTransformPluginPre => StreamTransformPlugin,
    postprocess::PostprocessPluginPre => PostprocessPlugin,
    storage::StoragePluginPre => StoragePlugin,
);

/// What a guest's answer says about how the call went, for the execution history.
///
/// A call that returned is `ok` unless the answer is the plugin's own refusal: the error of a
/// `result`, or a step or upload that ended `failed`. Those are filed as the resolver files
/// its refusals, by the code the plugin gave.
pub(crate) trait Answer {
    /// The plugin's refusal, if the answer is one.
    fn refusal(&self) -> Option<Failure> {
        None
    }
}

impl Answer for bool {}
impl Answer for () {}
impl<T> Answer for Vec<T> {}

impl<T: Answer> Answer for Option<T> {
    fn refusal(&self) -> Option<Failure> {
        self.as_ref().and_then(Answer::refusal)
    }
}

impl<T> Answer for Result<T, WitFailure> {
    fn refusal(&self) -> Option<Failure> {
        self.as_ref().err().cloned().map(from_wit_failure)
    }
}

impl Answer for bindings::postprocess::exports::rdownloader::plugin::postprocess::StepEnd {
    fn refusal(&self) -> Option<Failure> {
        match self {
            Self::Failed(failure) => Some(from_wit_failure(failure.clone())),
            _ => None,
        }
    }
}

impl Answer for bindings::storage::exports::rdownloader::plugin::storage::UploadEnd {
    fn refusal(&self) -> Option<Failure> {
        match self {
            Self::Failed(failure) => Some(from_wit_failure(failure.clone())),
            _ => None,
        }
    }
}

impl ExtensionRuntime {
    /// Instantiates `pre` in `store`, makes the guest call `call` and files the invocation as
    /// `operation` in this plugin's execution history.
    ///
    /// A trap, a timeout, exhausted fuel or memory is filed by the code the resolver files it
    /// under (`component_failure_of`), and the error itself goes back to the caller unchanged.
    /// The store stays the caller's: which one an invocation gets -- its reach, its secret, its
    /// package -- differs per type and is decided before this is called.
    pub(crate) async fn invoke<'s, P, T, F, Fut>(
        &self,
        operation: &'static str,
        store: &'s mut Store<PluginStoreState>,
        pre: &P,
        call: F,
    ) -> Result<T>
    where
        P: WorldPre,
        T: Answer,
        F: FnOnce(&'s mut Store<PluginStoreState>, P::Instance) -> Fut,
        Fut: Future<Output = wasmtime::Result<T>>,
    {
        let invocation = self.log.begin_for(&self.manifest, operation);
        let instance = pre.instantiate_in(&mut *store).await;
        let answer = match instance {
            Ok(instance) => call(store, instance).await,
            Err(error) => Err(error),
        };
        let filed = match &answer {
            Ok(answer) => answer.refusal().map_or(Ok(()), Err),
            Err(error) => Err(component_failure_of(error)),
        };
        self.log.finish(invocation, &filed);
        Ok(answer?)
    }
}

/// `with_execution_log` for every extension wrapper, the way the resolver and the transfer
/// backend have it: the history is filed through the runtime the wrapper holds.
macro_rules! records_executions {
    ($($wrapper:ty),* $(,)?) => {
        $(
            impl $wrapper {
                /// Records this plugin's invocations in the plugin execution history.
                #[must_use]
                pub fn with_execution_log(mut self, log: Arc<ExecutionLog>) -> Self {
                    self.runtime.log = log;
                    self
                }
            }
        )*
    };
}

records_executions!(
    AuthProvider,
    OAuthProvider,
    FolderCrawler,
    IntakeParser,
    MetadataEnricher,
    NotifierPlugin,
    PostprocessPlugin,
    RemoteJobPlugin,
    StoragePlugin,
    StreamTransformProvider,
);
