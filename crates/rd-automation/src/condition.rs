//! The condition tree and the normalised event it is evaluated against.
//!
//! The matching rules are the ones the routing rules already use — case-insensitive, a
//! criterion that is not set does not narrow anything, an invalid regex matches nothing — so
//! a person who has written a category rule already knows how an automation condition
//! behaves. What is added here is composition: `all`, `any` and `not`.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{LazyLock, Mutex, PoisonError},
};

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// A field of the event an automation can look at.
///
/// Deliberately small and flat. Everything here is either already on the event or cheap to
/// look up once per run; nothing invites the engine to go and fetch more of the domain
/// while a condition is being evaluated.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    /// Where the link came in from: `manual`, `clipboard`, `api`, `hot_folder`, …; for
    /// `queue_paused`, who paused the queue: `manual`, `automation`, `schedule`, `stop_mark` or
    /// `game_mode` (RD-1290-04).
    Source,
    /// Host of the source URL.
    Domain,
    /// File extension without the dot.
    Extension,
    /// File or package name.
    Name,
    /// Category name.
    Category,
    /// Download or package state.
    State,
    /// Stable failure code of a failed download.
    FailureCode,
    /// Total size in bytes.
    SizeBytes,
    /// Download kind: `http`, `usenet`, `torrent`, `media`, …
    Kind,
    /// What a storage root did (RD-1270-04): `blocked` when it fell below its free-space
    /// threshold, `released` when it has room again. Only the storage threshold carries it.
    Change,
    /// Which storage target blocked or was released (RD-1270-18): its key, the storage root's id
    /// or `fallback` for the service's download directory (`rd_files::StorageTarget::key`). Only
    /// the storage threshold carries it.
    StorageTarget,
}

impl Field {
    /// Whether the field holds a number rather than text.
    #[must_use]
    pub const fn is_numeric(self) -> bool {
        matches!(self, Self::SizeBytes)
    }
}

/// How a field is compared to a value.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Operator {
    Equals,
    Contains,
    StartsWith,
    EndsWith,
    /// Regular expression, anchored nowhere; an invalid pattern is refused at save time.
    Matches,
    GreaterThan,
    LessThan,
}

/// One comparison.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, ToSchema)]
pub struct Predicate {
    pub field: Field,
    pub operator: Operator,
    pub value: String,
}

/// A condition: a comparison, or a combination of conditions.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum ConditionNode {
    /// Always true. What a new automation starts as, and what "no condition" means.
    #[default]
    Always,
    // `no_recursion` makes the generated schema reference the type instead of inlining it.
    // Without it the OpenAPI generator walks the tree forever and overflows its stack, which
    // is a build-time crash rather than an error message.
    All {
        #[schema(no_recursion)]
        nodes: Vec<ConditionNode>,
    },
    Any {
        #[schema(no_recursion)]
        nodes: Vec<ConditionNode>,
    },
    Not {
        #[schema(no_recursion)]
        node: Box<ConditionNode>,
    },
    Predicate {
        predicate: Predicate,
    },
}

/// Why a condition cannot be stored.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConditionError {
    /// A `matches` predicate carries a pattern the regex engine refuses.
    Regex { value: String },
    /// A numeric operator was used on a text field, or the other way round.
    Operator { field: Field, operator: Operator },
    /// A comparison against a number that is not one.
    Number { value: String },
    /// An empty `all`/`any` list, which would silently mean "always" or "never".
    EmptyGroup,
}

impl std::fmt::Display for ConditionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Regex { value } => write!(f, "not a valid regular expression: {value}"),
            Self::Operator { field, operator } => {
                write!(f, "{operator:?} cannot be used on {field:?}")
            }
            Self::Number { value } => write!(f, "not a number: {value}"),
            Self::EmptyGroup => f.write_str("a group needs at least one condition"),
        }
    }
}

impl ConditionNode {
    /// Nesting depth, counting a bare predicate as one.
    #[must_use]
    pub fn depth(&self) -> usize {
        match self {
            Self::Always | Self::Predicate { .. } => 1,
            Self::Not { node } => 1 + node.depth(),
            Self::All { nodes } | Self::Any { nodes } => {
                1 + nodes.iter().map(Self::depth).max().unwrap_or(0)
            }
        }
    }

    /// Checks every predicate so an unevaluatable condition never reaches the database.
    pub fn validate(&self) -> Result<(), ConditionError> {
        match self {
            Self::Always => Ok(()),
            Self::Not { node } => node.validate(),
            Self::All { nodes } | Self::Any { nodes } => {
                if nodes.is_empty() {
                    return Err(ConditionError::EmptyGroup);
                }
                nodes.iter().try_for_each(Self::validate)
            }
            Self::Predicate { predicate } => predicate.validate(),
        }
    }

    /// Whether a comparison anywhere in the tree looks at `field`, negated or not.
    #[must_use]
    pub fn mentions(&self, field: Field) -> bool {
        match self {
            Self::Always => false,
            Self::Not { node } => node.mentions(field),
            Self::All { nodes } | Self::Any { nodes } => {
                nodes.iter().any(|node| node.mentions(field))
            }
            Self::Predicate { predicate } => predicate.field == field,
        }
    }

    /// Whether the event satisfies this condition.
    #[must_use]
    pub fn matches(&self, event: &EventContext) -> bool {
        match self {
            Self::Always => true,
            Self::Not { node } => !node.matches(event),
            Self::All { nodes } => nodes.iter().all(|node| node.matches(event)),
            Self::Any { nodes } => nodes.iter().any(|node| node.matches(event)),
            Self::Predicate { predicate } => predicate.matches(event),
        }
    }
}

impl Predicate {
    fn validate(&self) -> Result<(), ConditionError> {
        let numeric_operator = matches!(self.operator, Operator::GreaterThan | Operator::LessThan);
        if numeric_operator != self.field.is_numeric() {
            return Err(ConditionError::Operator {
                field: self.field,
                operator: self.operator,
            });
        }
        if numeric_operator && self.value.trim().parse::<u64>().is_err() {
            return Err(ConditionError::Number {
                value: self.value.clone(),
            });
        }
        if self.operator == Operator::Matches && regex::Regex::new(&self.value).is_err() {
            return Err(ConditionError::Regex {
                value: self.value.clone(),
            });
        }
        Ok(())
    }

    fn matches(&self, event: &EventContext) -> bool {
        if self.field.is_numeric() {
            let Some(actual) = event.numbers.get(&self.field).copied() else {
                return false;
            };
            let Ok(expected) = self.value.trim().parse::<u64>() else {
                return false;
            };
            return match self.operator {
                Operator::GreaterThan => actual > expected,
                Operator::LessThan => actual < expected,
                _ => false,
            };
        }
        // A field the event does not carry never matches — not even a `not equals` written
        // as `not(equals)`, because the enclosing `Not` inverts the result and that is where
        // "the event says nothing about this" is supposed to be decided by the author.
        let Some(actual) = event.text.get(&self.field) else {
            return false;
        };
        // An invalid pattern cannot get here: it is refused at save time.
        if self.operator == Operator::Matches {
            return pattern_matches(&self.value, actual);
        }
        let actual = actual.to_lowercase();
        let expected = self.value.to_lowercase();
        match self.operator {
            Operator::Equals => actual == expected,
            Operator::Contains => actual.contains(&expected),
            Operator::StartsWith => actual.starts_with(&expected),
            Operator::EndsWith => actual.ends_with(&expected),
            Operator::Matches | Operator::GreaterThan | Operator::LessThan => false,
        }
    }
}

/// Compiled `matches` patterns, keyed by their text (audit 1.9.1, INTAKE-10).
///
/// The automations are read afresh for every event, so without this a pattern was compiled
/// once per event and automation. Emptied when full: the patterns in use are the handful the
/// stored automations carry, and an edited one simply stops being asked for.
static PATTERNS: LazyLock<Mutex<HashMap<String, Pattern>>> = LazyLock::new(Mutex::default);
const MAX_CACHED_PATTERNS: usize = 64;

/// One `matches` pattern, compiled the two ways it is asked.
#[derive(Clone)]
struct Pattern {
    /// As written, asked about the lower-cased text. Kept beside the other because ignoring case
    /// can also narrow a pattern: `^[^A-Z]+$` matches every lower-cased name, and no name at all
    /// once its class covers both cases.
    as_written: regex::Regex,
    /// Regardless of case, asked about the text as it is, so that `S\d\dE\d\d` finds a name in
    /// either spelling. `None` for a pattern that only fits the engine's size limit as written.
    any_case: Option<regex::Regex>,
}

impl Pattern {
    fn new(pattern: &str) -> Option<Self> {
        Some(Self {
            as_written: regex::Regex::new(pattern).ok()?,
            any_case: regex::RegexBuilder::new(pattern)
                .case_insensitive(true)
                .build()
                .ok(),
        })
    }

    fn is_match(&self, text: &str) -> bool {
        self.any_case
            .as_ref()
            .is_some_and(|regex| regex.is_match(text))
            || self.as_written.is_match(&text.to_lowercase())
    }
}

/// Whether `pattern` matches `text`, regardless of case like every other text comparison; a
/// pattern that does not compile matches nothing.
fn pattern_matches(pattern: &str, text: &str) -> bool {
    let cached = PATTERNS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(pattern)
        .cloned();
    if let Some(compiled) = cached {
        return compiled.is_match(text);
    }
    let Some(compiled) = Pattern::new(pattern) else {
        return false;
    };
    let matched = compiled.is_match(text);
    let mut cache = PATTERNS.lock().unwrap_or_else(PoisonError::into_inner);
    if cache.len() >= MAX_CACHED_PATTERNS {
        cache.clear();
    }
    cache.insert(pattern.to_owned(), compiled);
    matched
}

/// The normalised view of an event that conditions are evaluated against.
///
/// Built once per run. Whatever the engine could not determine is simply absent, and an
/// absent field never satisfies a predicate.
#[derive(Clone, Debug, Default)]
pub struct EventContext {
    pub text: BTreeMap<Field, String>,
    pub numbers: BTreeMap<Field, u64>,
}

impl EventContext {
    /// Records a text field, ignoring an empty value so "" cannot match `contains`.
    pub fn set(&mut self, field: Field, value: impl Into<String>) {
        let value = value.into();
        if !value.trim().is_empty() {
            self.text.insert(field, value);
        }
    }

    /// Records a numeric field.
    pub fn set_number(&mut self, field: Field, value: u64) {
        self.numbers.insert(field, value);
    }
}

#[cfg(test)]
mod tests {
    use super::{ConditionNode, EventContext, Field, Operator, Predicate, pattern_matches};

    #[test]
    fn a_cached_pattern_matches_as_a_fresh_one_and_an_invalid_one_never() {
        for _ in 0..2 {
            assert!(pattern_matches(r"s\d\de\d\d", "show s01e02.mkv"));
            assert!(!pattern_matches(r"s\d\de\d\d", "show 2026.mkv"));
            assert!(!pattern_matches("(unclosed", "(unclosed"));
        }
    }

    fn name_matches(pattern: &str, name: &str) -> bool {
        let mut event = EventContext::default();
        event.set(Field::Name, name);
        let condition = ConditionNode::Predicate {
            predicate: Predicate {
                field: Field::Name,
                operator: Operator::Matches,
                value: pattern.to_owned(),
            },
        };
        assert_eq!(condition.validate(), Ok(()));
        condition.matches(&event)
    }

    /// The other text operators ignore case, and so does a pattern: its capitals used to be
    /// compared with a lower-cased text and never matched.
    #[test]
    fn a_pattern_with_capitals_matches_regardless_of_case() {
        for name in ["Show.S01E02.mkv", "show.s01e02.mkv", "SHOW.S01E02.MKV"] {
            assert!(name_matches(r"S\d\dE\d\d", name), "{name}");
            assert!(name_matches(r"s\d\de\d\d", name), "{name}");
            assert!(name_matches(r"^Show\.", name), "{name}");
        }
        assert!(!name_matches(r"S\d\dE\d\d", "Show.2026.mkv"));
    }

    /// A stored pattern that matched the lower-cased text goes on matching.
    #[test]
    fn a_pattern_written_for_lower_case_keeps_matching() {
        assert!(name_matches(r"^[^A-Z]+$", "Show.Name"));
        assert!(name_matches(r"^\P{Lu}+$", "Show.Name"));
        assert!(name_matches(r"(?-i:show)", "Show.Name"));
    }
}
