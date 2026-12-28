//! What counts as slow, and what does not.

use std::time::Duration;

use super::rules::{Beside, Held, PaceRules, Sample, Window, drive_is_slow, is_slow};

const MIB: f64 = 1024.0 * 1024.0;

/// A connection that ran at each `(seconds, rate)`, waiting for the hoster and the drive that part
/// of the time.
fn ran(parts: &[(u32, f64)], hoster: f64, drive: f64) -> Window {
    let mut window = Window::default();
    for (seconds, rate) in parts {
        for _ in 0..*seconds {
            let sample = Sample {
                seconds: 1.0,
                bytes: *rate as u64,
                hoster,
                drive,
            };
            window.push(sample, PaceRules::default().slow_for);
        }
    }
    window
}

fn held(rate: f64) -> Held {
    Held {
        rate,
        together: rate,
    }
}

fn alone(rate: f64) -> Beside {
    Beside {
        together: rate,
        others: None,
    }
}

#[test]
fn a_connection_far_below_its_own_speed_for_a_minute_is_slow() {
    let rules = PaceRules::default();
    let slow = 0.25 * MIB;
    let window = ran(&[(30, 30.0 * MIB), (60, slow)], 0.99, 0.0);
    assert!(is_slow(&window, held(30.0 * MIB), alone(slow), &rules));

    // Not before the minute is over, and not when it has just recovered.
    let early = ran(&[(30, 30.0 * MIB), (55, slow)], 0.99, 0.0);
    assert!(!is_slow(&early, held(30.0 * MIB), alone(slow), &rules));
    let back = ran(&[(55, slow), (5, 5.0 * MIB)], 0.99, 0.0);
    assert!(!is_slow(&back, held(30.0 * MIB), alone(5.0 * MIB), &rules));
}

#[test]
fn a_line_that_was_never_fast_is_not_slow() {
    let rules = PaceRules::default();
    let window = ran(&[(60, 0.25 * MIB)], 0.99, 0.0);
    assert!(!is_slow(
        &window,
        held(0.3 * MIB),
        alone(0.25 * MIB),
        &rules
    ));
    // Half the speed is not a tenth of it, and nothing is judged by a few kilobytes.
    assert!(!is_slow(
        &window,
        held(0.5 * MIB),
        alone(0.25 * MIB),
        &rules
    ));
    let trickle = ran(&[(60, 0.01 * MIB)], 0.99, 0.0);
    assert!(!is_slow(
        &trickle,
        held(0.2 * MIB),
        alone(0.01 * MIB),
        &rules
    ));
}

#[test]
fn a_line_other_files_took_over_is_not_slow() {
    let rules = PaceRules::default();
    // One connection had 30 MiB/s to itself; now twenty share them.
    let window = ran(&[(60, 1.5 * MIB)], 0.99, 0.0);
    let shared = Beside {
        together: 30.0 * MIB,
        others: Some(1.5 * MIB),
    };
    assert!(!is_slow(&window, held(30.0 * MIB), shared, &rules));
    // One among others that all run well is slow, although together they lost little.
    let lame = ran(&[(60, 0.1 * MIB)], 0.99, 0.0);
    let ahead = Beside {
        together: 27.0 * MIB,
        others: Some(3.0 * MIB),
    };
    let was = Held {
        rate: 3.0 * MIB,
        together: 30.0 * MIB,
    };
    assert!(is_slow(&lame, was, ahead, &rules));
}

#[test]
fn the_drive_is_named_only_when_it_is_slow_itself() {
    let rules = PaceRules::default();
    let slow = 2.0 * MIB;
    let window = ran(&[(60, slow)], 0.05, 0.9);
    assert!(drive_is_slow(&window, slow, &rules));
    assert!(
        !is_slow(&window, held(30.0 * MIB), alone(slow), &rules),
        "not the hoster's doing"
    );
    // A fast drive on an even faster line, and a drive that is fast for several files together.
    let fast = ran(&[(60, 90.0 * MIB)], 0.05, 0.9);
    assert!(!drive_is_slow(&fast, 90.0 * MIB, &rules));
    assert!(!drive_is_slow(&window, 40.0 * MIB, &rules));
    // The bursts of a cache that is written out every now and then.
    let bursts = ran(&[(30, slow)], 0.6, 0.3);
    assert!(!drive_is_slow(&bursts, slow, &rules));
}

#[test]
fn what_was_measured_under_a_limit_is_not_judged() {
    let rules = PaceRules::default();
    let mut window = ran(&[(60, 0.25 * MIB)], 0.99, 0.0);
    window.clear();
    assert!(window.last(Duration::from_secs(1)).is_none());
    assert!(!is_slow(
        &window,
        held(30.0 * MIB),
        alone(0.25 * MIB),
        &rules
    ));
}
