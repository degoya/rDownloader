//! The LinkGrabber: the writer half of `collector_store`, `collector_packages`, `collector_media`
//! and `link_filter_apply`.

use super::{Writer, publish_config, publish_unit_event, send};
use crate::commands::{
    CandidateFieldsCommand, CollectorCheckCommand, CollectorCommand, CollectorEnqueueCommand,
    CollectorIntakeCommand, CollectorMirrorsCommand, CollectorOrderCommand,
};

impl Writer {
    /// Applies the commands this module owns, each group by its own handler; every handler
    /// matches its group's enum exhaustively (RD-1560-31).
    pub(super) async fn handle_collector(&mut self, command: CollectorCommand) {
        match command {
            CollectorCommand::CandidateFields(command) => {
                self.collector_candidate_fields(command).await;
            }
            CollectorCommand::Intake(command) => self.collector_intake(command).await,
            CollectorCommand::Order(command) => self.collector_order(command).await,
            CollectorCommand::Check(command) => self.collector_check(command).await,
            CollectorCommand::Mirrors(command) => self.collector_mirrors(command).await,
            CollectorCommand::Enqueue(command) => self.collector_enqueue(command).await,
        }
    }

    /// The fields of one link candidate: its media, enrichment, provider and sign-in profile.
    async fn collector_candidate_fields(&mut self, command: CandidateFieldsCommand) {
        match command {
            CandidateFieldsCommand::AddMediaCandidates {
                playlist,
                entries,
                reply,
            } => {
                let result = crate::collector_media::add_media_candidates(
                    &mut self.connection,
                    playlist,
                    entries,
                )
                .await;
                publish_config(reply, result, &self.events);
            }
            CandidateFieldsCommand::SetCandidateEnrichment { id, fields, reply } => {
                let result =
                    crate::collector_store::set_enrichment(&mut self.connection, id, &fields).await;
                if let Ok(Some(download)) = &result {
                    self.broadcast_row_changed(*download, "enrichment");
                }
                send(reply, result.map(|_| ()));
            }
            CandidateFieldsCommand::SetCandidateMediaInventory { id, state, reply } => {
                let result =
                    crate::collector_media::set_media_inventory(&mut self.connection, id, *state)
                        .await;
                send(reply, result);
            }
            CandidateFieldsCommand::SetCandidateMediaSelection { id, update, reply } => {
                let result =
                    crate::collector_media::set_media_selection(&mut self.connection, id, *update)
                        .await;
                publish_config(reply, result, &self.events);
            }
            CandidateFieldsCommand::SetCandidateMediaVariant {
                id,
                variant_id,
                reply,
            } => {
                let result = crate::collector_media::set_media_variant(
                    &mut self.connection,
                    id,
                    &variant_id,
                )
                .await;
                publish_config(reply, result, &self.events);
            }
            CandidateFieldsCommand::SetCandidateProvider {
                id,
                provider,
                reply,
            } => {
                let result =
                    crate::collector_media::set_provider(&mut self.connection, id, &provider).await;
                publish_config(reply, result, &self.events);
            }
            CandidateFieldsCommand::SetCandidateAuthProfile {
                id,
                selection,
                reply,
            } => {
                let result =
                    crate::collector_media::set_auth_profile(&mut self.connection, id, selection)
                        .await;
                publish_config(reply, result, &self.events);
            }
        }
    }

    /// Batches coming in, and candidates and packages going away.
    async fn collector_intake(&mut self, command: CollectorIntakeCommand) {
        match command {
            CollectorIntakeCommand::AddCollectorBatch {
                intake,
                secret_fragment_refs,
                by_extension,
                reply,
            } => {
                let result = crate::collector_store::add_batch(
                    &mut self.connection,
                    intake,
                    secret_fragment_refs,
                    by_extension,
                )
                .await
                .map(
                    |(batch, packages, candidates, passwords, events, orphaned)| {
                        for event in events {
                            let _ = self.events.send(event);
                        }
                        (batch, packages, candidates, passwords, orphaned)
                    },
                );
                send(reply, result);
            }
            CollectorIntakeCommand::DeleteCollectorPackage { id, reply } => {
                let result = crate::collector_packages::delete(&mut self.connection, id).await;
                publish_unit_event(reply, result, &self.events);
            }
            CollectorIntakeCommand::RegroupBatches {
                batch_ids,
                drafts,
                reply,
            } => {
                let result =
                    crate::collector_packages::regroup(&mut self.connection, &batch_ids, drafts)
                        .await;
                publish_config(reply, result, &self.events);
            }
            CollectorIntakeCommand::DeleteCandidate { id, reply } => {
                let result =
                    crate::collector_store::delete_candidate(&mut self.connection, id).await;
                publish_unit_event(reply, result, &self.events);
            }
            CollectorIntakeCommand::DeleteCandidates { reply } => {
                let result = crate::collector_store::delete_candidates(&mut self.connection).await;
                publish_config(reply, result, &self.events);
            }
            CollectorIntakeCommand::SettleHandedOverCandidates {
                handed,
                links,
                reply,
            } => {
                let result =
                    crate::collector_hand_over::settle(&mut self.connection, &handed, links).await;
                publish_config(reply, result, &self.events);
            }
        }
    }

    /// The packages' settings and the order and grouping of packages and candidates.
    async fn collector_order(&mut self, command: CollectorOrderCommand) {
        match command {
            CollectorOrderCommand::UpdateCollectorPackages { ids, change, reply } => {
                let result =
                    crate::collector_packages::update(&mut self.connection, &ids, &change).await;
                publish_config(reply, result, &self.events);
            }
            CollectorOrderCommand::ReorderCollectorPackages { ids, reply } => {
                let result = crate::collector_packages::reorder(&mut self.connection, &ids).await;
                publish_unit_event(reply, result, &self.events);
            }
            CollectorOrderCommand::ReorderGrabberEntries {
                entries,
                after,
                reply,
            } => {
                let result = crate::collector_packages::reorder_entries(
                    &mut self.connection,
                    &entries,
                    after,
                )
                .await;
                publish_unit_event(reply, result, &self.events);
            }
            CollectorOrderCommand::ReorderCandidates {
                package_id,
                ids,
                reply,
            } => {
                let result = crate::collector_packages::reorder_candidates(
                    &mut self.connection,
                    package_id,
                    &ids,
                )
                .await;
                publish_unit_event(reply, result, &self.events);
            }
            CollectorOrderCommand::MoveCandidates { ids, target, reply } => {
                let result =
                    crate::collector_packages::move_candidates(&mut self.connection, &ids, target)
                        .await;
                publish_config(reply, result, &self.events);
            }
            CollectorOrderCommand::ApplyLinkFilters { dry_run, reply } => {
                let result =
                    crate::link_filter_apply::apply_link_filters(&mut self.connection, dry_run)
                        .await;
                // A dry run wrote nothing, so it announces nothing.
                if let Ok((_, _, Some(event))) = &result {
                    let _ = self.events.send(event.clone());
                }
                send(
                    reply,
                    result.map(|(outcome, orphaned, _)| (outcome, orphaned)),
                );
            }
            CollectorOrderCommand::ShowFilteredCandidates { ids, reply } => {
                let result =
                    crate::link_filter_apply::show_filtered_candidates(&mut self.connection, &ids)
                        .await;
                publish_config(reply, result, &self.events);
            }
        }
    }

    /// The online check: claiming candidates and recording what it found.
    async fn collector_check(&mut self, command: CollectorCheckCommand) {
        match command {
            CollectorCheckCommand::ClaimCandidatesForCheck { ids, reply } => {
                send(
                    reply,
                    crate::collector_packages::claim_for_check(&mut self.connection, &ids).await,
                );
            }
            CollectorCheckCommand::RecordCandidateCheck {
                id,
                result,
                error,
                was_duplicate,
                cached_by,
                reply,
            } => {
                let outcome = crate::collector_packages::record_check(
                    &mut self.connection,
                    id,
                    result,
                    error,
                    was_duplicate,
                    cached_by,
                )
                .await;
                publish_config(reply, outcome, &self.events);
            }
            CollectorCheckCommand::MarkCandidateUnsupported {
                id,
                message,
                cached_by,
                reply,
            } => {
                let outcome = crate::collector_packages::mark_unsupported(
                    &mut self.connection,
                    id,
                    message,
                    cached_by,
                )
                .await;
                publish_unit_event(reply, outcome, &self.events);
            }
            CollectorCheckCommand::SetCandidateFileName {
                id,
                file_name,
                reply,
            } => {
                let result =
                    crate::collector_packages::set_file_name(&mut self.connection, id, &file_name)
                        .await;
                publish_config(reply, result, &self.events);
            }
        }
    }

    /// Mirror groups: the preference, a pinned link and a dissolved group.
    async fn collector_mirrors(&mut self, command: CollectorMirrorsCommand) {
        match command {
            CollectorMirrorsCommand::SetMirrorPreference { preference, reply } => {
                let result =
                    crate::collector_mirrors::store_preference(&mut self.connection, &preference)
                        .await;
                publish_unit_event(reply, result, &self.events);
            }
            CollectorMirrorsCommand::SetMirrorPin { id, pinned, reply } => {
                let result =
                    crate::collector_mirrors::store_pin(&mut self.connection, id, pinned).await;
                // Publishes only when something changed: a link that is in no mirror group is
                // a refusal, and an event for it would make every listener re-read the list
                // for nothing.
                if let Ok(Some(event)) = &result {
                    let _ = self.events.send(event.clone());
                }
                send(reply, result.map(|event| event.is_some()));
            }
            CollectorMirrorsCommand::DissolveMirrorGroup { id, reply } => {
                let result =
                    crate::collector_mirrors::store_dissolve(&mut self.connection, id).await;
                // Only a dissolve that happened is worth an event; a refusal would make every
                // listener re-read the list to find nothing changed.
                if let Ok((_, Some(event))) = &result {
                    let _ = self.events.send(event.clone());
                }
                send(reply, result.map(|(outcome, _)| outcome));
            }
        }
    }

    /// Handing a package over to the queue.
    async fn collector_enqueue(&mut self, command: CollectorEnqueueCommand) {
        match command {
            CollectorEnqueueCommand::ClaimPackageForEnqueue { id, only, reply } => {
                send(
                    reply,
                    crate::collector_packages::claim_package_for_enqueue(
                        &mut self.connection,
                        id,
                        only.as_deref(),
                    )
                    .await,
                );
            }
            CollectorEnqueueCommand::FinishPackageEnqueue {
                id,
                success,
                restore,
                reply,
            } => {
                let result = crate::collector_packages::finish_package_enqueue(
                    &mut self.connection,
                    id,
                    success,
                    &restore,
                )
                .await;
                publish_unit_event(reply, result, &self.events);
            }
        }
    }
}
