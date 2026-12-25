//! Which of the seven step kinds runs, and how the run ends; what each kind does is in
//! `step_kinds.rs` (RD-1280-08).
//!
//! Every step either writes a variable or refuses. There is no step that half-succeeds: a
//! `regex` that matched nothing is a page whose structure changed, and saying so is the whole
//! point of RD-110-09's `strukturell` verdict. The one exception is the package name, which
//! is a hint rather than a result — a rule that found its links but not its title yields the
//! links and no name.

use std::collections::{BTreeMap, HashSet};

use url::Url;

use super::{
    MAX_ADDRESS_BYTES,
    error::RunError,
    guard::{is_public, literal_address},
    matching::search,
    ports::Method,
    run::{Run, check_count},
    value::{ExpandError, Expansion, PAGE_URL_VARIABLE, Value},
};
use crate::{
    format::PackageSource,
    step::{LINKS_VARIABLE, PAGE_VARIABLE, Step},
};

#[path = "step_kinds.rs"]
mod kinds;

/// The longest package name a run yields, in characters -- the length a package name may have
/// in the queue.
pub(crate) const MAX_PACKAGE_NAME_CHARS: usize = 200;

/// The title of a page.
const TITLE_PATTERN: &str = "(?is)<title[^>]*>(.*?)</title>";

impl Run<'_> {
    /// Runs one step of the rule.
    pub(crate) async fn step(&mut self, index: usize, step: &Step) -> Result<(), RunError> {
        self.check_time()?;
        match step {
            Step::Fetch { url, into } => self.fetch_step(index, url, into).await,
            Step::FetchJson { url, path, into } => {
                self.fetch_json_step(index, url, path, into).await
            }
            Step::Regex {
                pattern,
                from,
                into,
                all,
            } => self.regex_step(index, pattern, from, into, *all).await,
            Step::Decode {
                encoding,
                from,
                into,
            } => self.decode_step(index, *encoding, from, into),
            Step::Form {
                url,
                fields,
                into,
                json,
            } => self.form_step(index, url, fields, into, *json).await,
            Step::Redirect { from, into } => self.redirect_step(index, from, into).await,
            Step::Captcha {
                challenge,
                sitekey,
                into,
                page,
                invisible,
            } => {
                self.captcha_step(index, challenge, sitekey, into, page, *invisible)
                    .await
            }
        }
    }

    /// The links the run produced: absolute, deduplicated, in the order the rule found them.
    pub(crate) fn links(&self) -> Result<Vec<String>, RunError> {
        let value = self
            .variables
            .get(LINKS_VARIABLE)
            .ok_or(RunError::NoLinks)?;
        if value.iter().count() > self.limits.max_links {
            return Err(RunError::LimitLinks(self.limits.max_links));
        }
        let links = self.absolute_links(value);
        if links.is_empty() {
            return Err(RunError::NoLinks);
        }
        Ok(links)
    }

    /// What a link variable holds, as links: absolute against the page in hand, http(s)
    /// only, never on a literal local address, deduplicated, in order. Empty when nothing
    /// survives.
    pub(crate) fn absolute_links(&self, value: &Value) -> Vec<String> {
        let base = self
            .current_page(0)
            .unwrap_or_else(|_| self.address.clone());
        let mut links: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        for text in value.iter() {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(url) = base.join(trimmed) else {
                continue;
            };
            if !matches!(url.scheme(), "http" | "https") {
                continue;
            }
            // A rule's *output* is not fetched here, it is handed to the download engine —
            // so a link on a literal local address would point that engine at this machine.
            // Dropped rather than delivered; if nothing survives, the run refuses as empty.
            if literal_address(&url).is_some_and(|address| !is_public(address)) {
                continue;
            }
            let link = url.to_string();
            if seen.insert(link.clone()) {
                links.push(link);
            }
        }
        links
    }

    /// The package name, or `None` when the source found nothing.
    pub(crate) async fn package_name(&self) -> Option<String> {
        self.package_from(&self.rule.package).await
    }

    /// What `source` reads from the variables in hand, whitespace collapsed; `None` when it
    /// finds nothing. A group (RD-1170-02) reads its own source the same way.
    pub(crate) async fn package_from(&self, source: &PackageSource) -> Option<String> {
        let found = match source {
            PackageSource::Title => {
                let page = self.variables.get(PAGE_VARIABLE)?.first()?.to_owned();
                self.first_match(TITLE_PATTERN, Value::One(page)).await?
            }
            PackageSource::Regex { pattern, source } => {
                let value = self
                    .variables
                    .get(source.as_deref().unwrap_or(PAGE_VARIABLE))?
                    .clone();
                self.first_match(pattern, value).await?
            }
            PackageSource::Variable { name } => self.variables.get(name)?.first()?.to_owned(),
        };
        // Cut to what a package name may be in the queue (RD-1190-22): a page returned it whole,
        // up to the body limit, and the trial run handed that back.
        let cleaned = found
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(MAX_PACKAGE_NAME_CHARS)
            .collect::<String>();
        let cleaned = cleaned.trim_end();
        (!cleaned.is_empty()).then(|| cleaned.to_owned())
    }

    /// The first capture of `pattern` in the first text that has one. `None` when the time ran
    /// out too: the name is a hint, and the run's own check says so next.
    async fn first_match(&self, pattern: &str, value: Value) -> Option<String> {
        search(pattern, value, false, || self.check_time().is_err())
            .await
            .ok()?
            .into_iter()
            .next()
    }

    fn expand(
        &self,
        index: usize,
        kind: &'static str,
        template: &str,
        max_bytes: usize,
    ) -> Result<String, RunError> {
        self.variables
            .expand(template, max_bytes)
            .map_err(|error| expand_refused(index, kind, error))
    }

    /// An address for each entry of a list, for the two steps that run once per entry
    /// (RD-180-18): one more than the run may ask, so a longer list still ends as over the page
    /// limit, and no address is built that could never be asked.
    fn expand_each(
        &self,
        index: usize,
        kind: &'static str,
        template: &str,
    ) -> Result<Expansion, RunError> {
        self.variables
            .expand_each(
                template,
                MAX_ADDRESS_BYTES,
                (self.limits.max_pages as usize).saturating_add(1),
            )
            .map_err(|error| expand_refused(index, kind, error))
    }

    /// One GET per entry of a list placeholder (RD-180-18), with what `parse` makes of each
    /// answer collected in order into one list.
    ///
    /// Every target is resolved before the first request, against the page the step started
    /// from, so a relative template does not drift onto the page the previous entry fetched.
    /// The entries are siblings: each sits one request below that page, and the run goes on
    /// from the deepest of them. Every request passes `fetch_page` and so every bolt and
    /// budget on its own; `max_pages` is what ends a list longer than the run may ask.
    async fn fetch_each(
        &mut self,
        index: usize,
        kind: &'static str,
        entries: &[String],
        parse: impl Fn(String) -> Result<Value, RunError>,
    ) -> Result<Value, RunError> {
        let targets = entries
            .iter()
            .map(|entry| self.target(index, kind, entry))
            .collect::<Result<Vec<_>, _>>()?;
        let start = self.depth;
        let mut deepest = start;
        let mut found = Vec::new();
        for target in targets {
            self.depth = start;
            let (_, response) = self
                .fetch_page(target, Method::Get, BTreeMap::new(), false)
                .await?;
            deepest = deepest.max(self.depth);
            found.extend(parse(response.body)?.iter().map(str::to_owned));
            check_count(index, found.len())?;
        }
        self.depth = deepest;
        Ok(Value::list(found))
    }

    pub(crate) fn read(
        &self,
        index: usize,
        kind: &'static str,
        name: &str,
    ) -> Result<Value, RunError> {
        let value = self
            .variables
            .get(name)
            .cloned()
            .ok_or_else(|| RunError::Structure {
                step: index,
                kind,
                detail: format!("nothing has written the variable {name:?}"),
            })?;
        if value.is_empty() {
            return Err(RunError::Structure {
                step: index,
                kind,
                detail: format!("the variable {name:?} is empty"),
            });
        }
        Ok(value)
    }

    /// An address from a rule, absolute or relative to the page in hand.
    fn target(&self, index: usize, kind: &'static str, text: &str) -> Result<Url, RunError> {
        let trimmed = text.trim();
        if trimmed.len() > MAX_ADDRESS_BYTES {
            return Err(expand_refused(
                index,
                kind,
                ExpandError::TooLong(MAX_ADDRESS_BYTES),
            ));
        }
        if let Ok(url) = Url::parse(trimmed) {
            return Ok(url);
        }
        self.current_page(index)?
            .join(trimmed)
            .map_err(|error| RunError::Structure {
                step: index,
                kind,
                detail: format!("{trimmed:?} is not an address: {error}"),
            })
    }

    fn current_page(&self, index: usize) -> Result<Url, RunError> {
        let text = self
            .variables
            .get(PAGE_URL_VARIABLE)
            .and_then(Value::first)
            .unwrap_or_default();
        Url::parse(text).map_err(|error| RunError::Structure {
            step: index,
            kind: "page",
            detail: format!("the current page address is unusable: {error}"),
        })
    }
}

/// What a template that could not be expanded means for the run.
fn expand_refused(step: usize, kind: &'static str, error: ExpandError) -> RunError {
    let detail = match error {
        ExpandError::Missing(name) => format!("nothing has written the variable {name:?}"),
        ExpandError::SeveralLists(names) => format!(
            "the variables {names:?} are all lists; an address runs over one list, not several"
        ),
        ExpandError::TooLong(limit) => {
            return RunError::LimitSize {
                step,
                detail: format!("{limit} bytes in one {kind} value"),
            };
        }
    };
    RunError::Structure { step, kind, detail }
}

/// The first capture group of a match, or the whole match when the pattern has no group.
pub(crate) fn first_capture(captures: regex::Captures<'_>) -> Option<String> {
    captures
        .get(1)
        .or_else(|| captures.get(0))
        .map(|group| group.as_str().to_owned())
}

/// The value a JSON pointer names, as a string or a list of strings.
fn json_at(index: usize, body: &str, pointer: &str) -> Result<Value, RunError> {
    let structure = |detail: String| RunError::Structure {
        step: index,
        kind: "fetch-json",
        detail,
    };
    let document: serde_json::Value =
        serde_json::from_str(body).map_err(|error| structure(format!("not JSON: {error}")))?;
    let value = if pointer.is_empty() {
        &document
    } else {
        document
            .pointer(pointer)
            .ok_or_else(|| structure(format!("{pointer:?} names nothing in the answer")))?
    };
    match value {
        serde_json::Value::Array(items) => {
            check_count(index, items.len())?;
            let mut strings = Vec::with_capacity(items.len());
            for item in items {
                strings.push(scalar(item).ok_or_else(|| {
                    structure(format!(
                        "{pointer:?} holds a list with a value that is not text"
                    ))
                })?);
            }
            Ok(Value::list(strings))
        }
        other => scalar(other)
            .map(Value::One)
            .ok_or_else(|| structure(format!("{pointer:?} is not text"))),
    }
}

/// A JSON scalar as the text a later step can work on; a list or an object is not one.
fn scalar(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Number(number) => Some(number.to_string()),
        serde_json::Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}
