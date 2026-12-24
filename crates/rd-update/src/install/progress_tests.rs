use super::*;
use crate::install::UpdaterLock;

const SILENCE: Duration = Duration::from_secs(90);

/// A data directory with its `update` folder.
fn data() -> tempfile::TempDir {
    let directory = tempfile::tempdir().expect("tempdir");
    fs::create_dir_all(update_dir(directory.path())).expect("folder");
    directory
}

fn report(data: &Path, count: u64) {
    fs::write(update_dir(data).join(PROGRESS_FILE), format!("7 {count}\n")).expect("report");
}

/// Looks every second from `from` to `to`, with a report every `every` seconds; when it gave up.
fn watched(watch: &mut StartWatch, data: &Path, from: u64, to: u64, every: u64) -> Option<u64> {
    (from..=to).find(|second| {
        if every > 0 && second.is_multiple_of(every) {
            report(data, *second);
        }
        watch.given_up(Duration::from_secs(*second)).is_some()
    })
}

#[test]
fn a_silent_start_is_given_up_after_the_time_the_plan_allows() {
    let directory = data();
    let mut watch = StartWatch::begin(directory.path(), SILENCE);
    assert_eq!(
        watched(&mut watch, directory.path(), 0, 600, 0),
        Some(SILENCE.as_secs())
    );
}

#[test]
fn a_migration_of_three_minutes_is_waited_for() {
    let directory = data();
    let mut watch = StartWatch::begin(directory.path(), SILENCE);
    assert_eq!(watched(&mut watch, directory.path(), 0, 180, 1), None);
    // The rest of the start has as long again.
    assert_eq!(watched(&mut watch, directory.path(), 181, 260, 0), None);
}

#[test]
fn a_start_that_hangs_after_some_progress_is_given_up() {
    let directory = data();
    let mut watch = StartWatch::begin(directory.path(), SILENCE);
    assert_eq!(watched(&mut watch, directory.path(), 0, 120, 60), None);
    assert_eq!(
        watched(&mut watch, directory.path(), 121, 600, 0),
        Some(120 + SILENCE.as_secs())
    );
}

#[test]
fn progress_without_end_is_given_up_too() {
    let directory = data();
    let mut watch = StartWatch::begin(directory.path(), SILENCE);
    let longest = LONGEST_START.as_secs();
    assert_eq!(
        watched(&mut watch, directory.path(), 0, 2 * longest, 1),
        Some(longest)
    );
}

#[test]
fn what_an_earlier_start_reported_is_no_progress_of_this_one() {
    let directory = data();
    report(directory.path(), 3);
    let mut watch = StartWatch::begin(directory.path(), SILENCE);
    assert_eq!(
        watched(&mut watch, directory.path(), 0, 600, 0),
        Some(SILENCE.as_secs())
    );
}

#[test]
fn a_start_reports_only_to_an_updater_that_waits_and_not_at_every_call() {
    let directory = data();
    let path = update_dir(directory.path()).join(PROGRESS_FILE);
    assert!(StartReport::begin(directory.path()).is_none());
    assert!(!path.exists());

    let _lock = UpdaterLock::acquire(directory.path())
        .expect("lock")
        .expect("free");
    let start = StartReport::begin(directory.path()).expect("an updater waits");
    start.step();
    let first = fs::read_to_string(&path).expect("report");
    assert_eq!(first, format!("{} 1\n", std::process::id()));
    for _ in 0..1000 {
        start.step();
    }
    let reported = start.reported.lock().expect("reported").0;
    assert!(reported < 1000, "{reported} reports in a moment");
    // The time of the last report is forgotten instead of waited for.
    start.reported.lock().expect("reported").1 = None;
    start.step();
    assert_ne!(fs::read_to_string(&path).expect("report"), first);
}
