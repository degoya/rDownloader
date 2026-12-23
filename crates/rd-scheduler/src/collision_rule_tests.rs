//! What the rule makes of each of its values.

use rd_core::{CollisionPolicy, CollisionPolicySource};

use super::{Applied, Rule, for_existing};

/// What the rule means for a file of an NZB's set (RD-1620-24): the five values,
/// minus the two ways it could break the set.
#[test]
fn a_set_is_never_broken_by_the_rule() {
    let configured = |policy| Applied {
        policy,
        source: Some(CollisionPolicySource::Global),
    };
    let answered = |policy| Applied {
        policy,
        source: None,
    };
    let stranger = Rule::Set {
        own_name: false,
        alone: false,
    };
    for policy in CollisionPolicy::ALL {
        assert_eq!(Rule::File.policy(&configured(policy)), policy);
        assert_eq!(stranger.policy(&answered(policy)), policy);
        let expected = match policy {
            CollisionPolicy::Skip => CollisionPolicy::Compare,
            other => other,
        };
        assert_eq!(stranger.policy(&configured(policy)), expected);
        let own = Rule::Set {
            own_name: true,
            alone: false,
        };
        assert_eq!(own.policy(&configured(policy)), CollisionPolicy::Rename);
        assert_eq!(own.policy(&answered(policy)), CollisionPolicy::Rename);
    }
}

#[test]
fn a_directory_in_the_way_is_never_overwritten_or_compared() {
    let directory = tempfile::tempdir().expect("tempdir");
    let file = directory.path().join("file.bin");
    std::fs::write(&file, b"x").expect("write");
    let as_directory = std::fs::metadata(directory.path()).expect("meta");
    let as_file = std::fs::metadata(&file).expect("meta");
    for policy in CollisionPolicy::ALL {
        let expected = match policy {
            CollisionPolicy::Overwrite | CollisionPolicy::Compare => CollisionPolicy::Rename,
            other => other,
        };
        assert_eq!(for_existing(policy, &as_directory), expected);
        assert_eq!(for_existing(policy, &as_file), policy);
    }
}
