//! Follow-up work that keeps a finished package on the list, waiting and running (RD-1730-05):
//! the steps of the pipeline, moves, automations and the stop mark. `finished_package` has the
//! files' side and the removal itself.

use std::collections::HashMap;

use rd_core::{EventId, PostprocessKind, PostprocessState, StorageOperationKind};

use super::finished_package::{Case, DONE};
use crate::{NewRun, NewStorageOperation, PackageHold, StopMarkTarget, StorageOperationOutcome};

#[tokio::test]
async fn a_waiting_or_running_step_keeps_it() {
    for kind in [
        PostprocessKind::Par2,
        PostprocessKind::ExtractZip,
        PostprocessKind::ExtractSevenZip,
        PostprocessKind::ExtractRar,
        PostprocessKind::MalwareScan,
        PostprocessKind::PluginStep,
        PostprocessKind::Script,
        PostprocessKind::Upload,
        PostprocessKind::Sort,
    ] {
        let case = Case::new(&DONE).await;
        case.database
            .enqueue_postprocess_steps(
                case.package.to_string(),
                vec![(kind, "release".to_owned(), 0)],
            )
            .await
            .expect("queue the step");
        // Whatever the step writes onto the package: only the step itself is asked about here.
        case.complete().await;
        case.stays_for(PackageHold::Postprocess).await;

        case.step(kind, PostprocessState::Running).await;
        case.complete().await;
        case.stays_for(PackageHold::Postprocess).await;

        case.step(kind, PostprocessState::Completed).await;
        case.complete().await;
        case.goes().await;
    }
}

#[tokio::test]
async fn a_move_of_the_folder_keeps_it_until_it_settled() {
    let case = Case::new(&DONE).await;
    let target = "/elsewhere/release".to_owned();
    case.database
        .update_packages(
            vec![case.package],
            crate::PackageChange {
                category: Some(crate::CategoryAssignment {
                    category_id: None,
                    destinations: HashMap::from([(case.package, target.clone())]),
                }),
                ..Default::default()
            },
        )
        .await
        .expect("new folder");
    case.stays_for(PackageHold::Move).await;

    assert!(
        case.database
            .settle_package_move(case.package, target)
            .await
            .expect("settled")
    );
    case.goes().await;
}

#[tokio::test]
async fn a_file_on_its_way_keeps_it() {
    // Named by its package or by its file alone, as a link to a duplicate is.
    for by_package in [true, false] {
        let case = Case::new(&DONE).await;
        let operation = case
            .database
            .start_storage_operation(NewStorageOperation {
                kind: StorageOperationKind::Move,
                package_id: by_package.then_some(case.package),
                download_id: (!by_package).then_some(case.file),
                source_path: "/from/0.bin".to_owned(),
                target_path: "/to/0.bin".to_owned(),
                size_bytes: None,
            })
            .await
            .expect("operation");
        case.stays_for(PackageHold::Storage).await;

        case.database
            .finish_storage_operation(operation, StorageOperationOutcome::completed(None, None))
            .await
            .expect("finished");
        case.goes().await;
    }
}

#[tokio::test]
async fn an_automation_that_is_not_through_keeps_it() {
    use rd_automation::RunState;

    let case = Case::new(&DONE).await;
    let automation = case
        .database
        .upsert_automation(
            None,
            crate::NewAutomation {
                name: "After a package".to_owned(),
                enabled: true,
                trigger: rd_automation::Trigger::PackageCompleted,
                schedule: None,
                condition: rd_automation::ConditionNode::Always,
                actions: vec![rd_automation::Action::PausePackage],
            },
        )
        .await
        .expect("automation");
    let version = case
        .database
        .automation_versions(automation.id)
        .await
        .expect("versions")
        .remove(0);
    let event = EventId::new();
    assert!(
        case.database
            .queue_automation_run(NewRun {
                automation_id: automation.id,
                automation_version_id: version.id,
                event_id: event.to_string(),
                package_id: Some(case.package),
                idempotency_key: rd_automation::idempotency_key(version.id, &event),
            })
            .await
            .expect("queue")
    );
    case.stays_for(PackageHold::Automation).await;

    let run = case
        .database
        .automation_runs(Some(automation.id), 1)
        .await
        .expect("runs")
        .remove(0);
    for state in [RunState::Running, RunState::Retrying, RunState::Completed] {
        case.database
            .record_automation_attempt(run.id, state, 0, 1, None, None)
            .await
            .expect("attempt");
        if state != RunState::Completed {
            case.stays_for(PackageHold::Automation).await;
        }
    }
    case.goes().await;
}

#[tokio::test]
async fn the_stop_mark_keeps_it_until_the_queue_stopped() {
    let case = Case::new(&DONE).await;
    for target in [
        StopMarkTarget::Package(case.package),
        StopMarkTarget::Download(case.file),
    ] {
        case.database.set_stop_mark(target).await.expect("mark");
        case.stays_for(PackageHold::StopMark).await;
    }
    case.database.clear_stop_mark(None).await.expect("clear");
    case.goes().await;
}
