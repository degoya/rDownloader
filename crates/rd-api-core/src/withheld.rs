//! What an answer leaves out for a caller who may not operate the queue: the password of a
//! `{{password}}` marker (RD-1640-03, [`crate::password_markers`]) and the parts of a download
//! address beyond scheme, host, port and file name (RD-1650-28, [`crate::download_addresses`]).
//!
//! The queue scope reads both whole, and with it a signed-in session and `api:*`. For everybody
//! else each answer goes through here once: `auth::require_session` for the REST routes, the
//! event stream for a payload and the MCP server for a tool's answer. An answer with nothing to
//! leave out goes on byte for byte as it came.

use axum::{
    body::Body,
    http::{HeaderMap, Method, header},
    response::{IntoResponse, Response},
};
use rd_core::{AddressNames, Scope, may_hold_address, may_hold_password_marker};
use rd_db::Database;
use serde_json::Value;

use crate::{ApiError, address_names, download_addresses, password_markers};

/// Answers from this size on are rewritten beside the runtime's own threads: a list of twenty
/// thousand rows takes long enough to hold up what else waits there.
const LARGE_ANSWER: usize = 64 * 1024;

/// Which of the two an answer leaves out.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Withheld {
    pub passwords: bool,
    pub addresses: bool,
}

impl Withheld {
    pub const NOTHING: Self = Self {
        passwords: false,
        addresses: false,
    };

    /// Both: what an event is told without.
    pub const BOTH: Self = Self {
        passwords: true,
        addresses: true,
    };

    /// Whether a caller with these scopes operates the queue and so reads everything.
    #[must_use]
    pub fn reads_whole(granted: &[Scope]) -> bool {
        granted.contains(&Scope::Queue)
    }

    /// What the answer of this route, named as the policy table names it, leaves out for a
    /// caller with these scopes.
    #[must_use]
    pub fn on_route(path: &str, method: &Method, granted: &[Scope]) -> Self {
        if Self::reads_whole(granted) {
            return Self::NOTHING;
        }
        Self {
            passwords: password_markers::answers_stored_names(path, method),
            addresses: download_addresses::shortened_on(path, method),
        }
    }

    /// Rewrites every string of `value`, at any depth; whether anything changed. `names` are the
    /// names the database knows for a piece of an address ([`Self::names`]); an address in the
    /// answer itself is seen without them.
    pub fn rewrite_value(self, value: &mut Value, names: &AddressNames) -> bool {
        // The names first, by the whole addresses, and the marker of a file name last, in the
        // form that is left.
        let hidden = self.addresses && address_names::hide(value, names);
        let shortened = self.addresses && download_addresses::shorten_value(value);
        let masked = self.passwords && password_markers::mask_value(value);
        hidden || shortened || masked
    }

    /// The names in `value` that are a piece of an address `value` does not carry beside them:
    /// what [`Self::rewrite_value`] needs for it.
    ///
    /// # Errors
    ///
    /// When the database cannot be read; the answer must not go out then.
    pub async fn names(self, value: &Value, database: &Database) -> anyhow::Result<AddressNames> {
        if !self.addresses {
            return Ok(AddressNames::default());
        }
        let mut names = database.address_names(&address_names::asked(value)).await?;
        address_names::learn(value, &mut names);
        Ok(names)
    }

    /// `text` as it is told, `None` when nothing is left out. A JSON document is rewritten string
    /// by string, anything else as prose.
    #[must_use]
    pub fn rewrite_text(self, text: &str, names: &AddressNames) -> Option<String> {
        // A name or a key is left out of a document that holds no address, too.
        if !self.addresses && !self.concerns(text) {
            return None;
        }
        match serde_json::from_str::<Value>(text) {
            Ok(mut value) => self
                .rewrite_value(&mut value, names)
                .then(|| value.to_string()),
            Err(_) => self.rewrite_prose(text),
        }
    }

    fn rewrite_prose(self, text: &str) -> Option<String> {
        let shortened = self
            .addresses
            .then(|| rd_core::shorten_addresses(text, None))
            .flatten();
        let read = shortened.as_deref().unwrap_or(text);
        if self.passwords && may_hold_password_marker(read) {
            let masked = rd_core::mask_password_marker(read);
            if masked != text {
                return Some(masked);
            }
        }
        shortened
    }

    /// The quick question before the work: whether `text` may hold anything to leave out.
    fn concerns(self, text: &str) -> bool {
        (self.passwords && may_hold_password_marker(text))
            || (self.addresses && may_hold_address(text))
    }

    /// `response` as the caller is told it.
    pub(crate) async fn rewrite_response(
        self,
        response: Response,
        database: &Database,
    ) -> Response {
        if self == Self::NOTHING {
            return response;
        }
        let Some(form) = Form::of(response.headers()) else {
            return response;
        };
        let (mut parts, body) = response.into_parts();
        let bytes = match axum::body::to_bytes(body, usize::MAX).await {
            Ok(bytes) => bytes,
            Err(error) => return ApiError::from(anyhow::Error::new(error)).into_response(),
        };
        match self.rewrite_body(form, bytes.clone(), database).await {
            Ok(Some(text)) => {
                parts.headers.remove(header::CONTENT_LENGTH);
                Response::from_parts(parts, Body::from(text))
            }
            Ok(None) => Response::from_parts(parts, Body::from(bytes)),
            Err(error) => ApiError::from(error).into_response(),
        }
    }

    async fn rewrite_body(
        self,
        form: Form,
        bytes: axum::body::Bytes,
        database: &Database,
    ) -> anyhow::Result<Option<String>> {
        let large = bytes.len() >= LARGE_ANSWER;
        if self.addresses && matches!(form, Form::Document) {
            let source = bytes.clone();
            let parsed = beside(large, move || serde_json::from_slice::<Value>(&source).ok());
            let Some(mut value) = parsed.await? else {
                return Ok(None);
            };
            let names = self.names(&value, database).await?;
            return beside(large, move || {
                self.rewrite_value(&mut value, &names)
                    .then(|| value.to_string())
            })
            .await;
        }
        beside(large, move || {
            let text = std::str::from_utf8(&bytes).ok()?;
            form.told(self, text)
        })
        .await
    }
}

/// Runs `work` here, or beside the runtime's own threads when there is much of it.
async fn beside<T: Send + 'static>(
    large: bool,
    work: impl FnOnce() -> T + Send + 'static,
) -> anyhow::Result<T> {
    if large {
        Ok(tokio::task::spawn_blocking(work).await?)
    } else {
        Ok(work())
    }
}

/// The bodies that carry names and addresses: documents, one document per line, and a table.
#[derive(Clone, Copy)]
enum Form {
    Document,
    Lines,
    Table,
}

impl Form {
    /// `None` for a body that is no such text; the event stream, which never ends, among them.
    fn of(headers: &HeaderMap) -> Option<Self> {
        let content_type = headers.get(header::CONTENT_TYPE)?.to_str().ok()?;
        match content_type.split(';').next()?.trim() {
            "application/json" => Some(Self::Document),
            "application/x-ndjson" => Some(Self::Lines),
            "text/csv" => Some(Self::Table),
            _ => None,
        }
    }

    fn told(self, withheld: Withheld, text: &str) -> Option<String> {
        // A line of an export carries the addresses its name may come from.
        let names = &AddressNames::default();
        match self {
            Self::Document => withheld.rewrite_text(text, names),
            Self::Lines => Some(
                text.split_inclusive('\n')
                    .map(|line| {
                        match line.strip_suffix('\n') {
                            Some(document) => withheld
                                .rewrite_text(document, names)
                                .map(|told| told + "\n"),
                            None => withheld.rewrite_text(line, names),
                        }
                        .unwrap_or_else(|| line.to_owned())
                    })
                    .collect(),
            ),
            Self::Table => Some(table_cells(withheld, text)),
        }
    }
}

/// A CSV table rewritten cell by cell, so a marker without its end never reaches into the next
/// one and an address does not take the separator behind it along.
fn table_cells(withheld: Withheld, table: &str) -> String {
    let mut quoted = false;
    let mut told = String::with_capacity(table.len());
    for cell in table.split_inclusive(|character: char| {
        if character == '"' {
            quoted = !quoted;
        }
        !quoted && matches!(character, ',' | '\n')
    }) {
        let text = cell.trim_end_matches([',', '\r', '\n']);
        match withheld.rewrite_prose(text) {
            Some(rewritten) => {
                told.push_str(&rewritten);
                told.push_str(&cell[text.len()..]);
            }
            None => told.push_str(cell),
        }
    }
    told
}

#[cfg(test)]
mod tests {
    use rd_core::AddressNames;

    use super::{Form, Withheld};

    const PASSWORDS: Withheld = Withheld {
        passwords: true,
        addresses: false,
    };

    #[test]
    fn an_export_keeps_its_lines_and_cells() {
        let lines = "{\"name\":\"A{{one}}\"}\n{\"name\":\"B\"}\n";
        assert_eq!(
            Form::Lines.told(PASSWORDS, lines).as_deref(),
            Some("{\"name\":\"A{{[redacted]}}\"}\n{\"name\":\"B\"}\n")
        );
        let table = "A{{one}},\"B{{t,\"\"wo}}\",C{{open,D}}\r\nE,{{f}}\r\n";
        assert_eq!(
            Form::Table.told(PASSWORDS, table).as_deref(),
            Some("A{{[redacted]}},\"B{{[redacted]}}\",C{{open,D}}\r\nE,{{[redacted]}}\r\n")
        );
    }

    #[test]
    fn an_export_shortens_its_addresses_in_place() {
        let table = "https://h.test/one/a.rar?k=1,\"https://h.test/one,two https://i.test/b.rar?k=2\",c\r\n";
        assert_eq!(
            Form::Table.told(Withheld::BOTH, table).as_deref(),
            Some("https://h.test/a.rar,\"https://h.test/ https://i.test/b.rar\",c\r\n")
        );
        let lines = "{\"sources\":[\"https://h.test/one/a.rar?k=1\"]}\n{\"name\":\"B\"}\n";
        assert_eq!(
            Form::Lines.told(Withheld::BOTH, lines).as_deref(),
            Some("{\"sources\":[\"https://h.test/a.rar\"]}\n{\"name\":\"B\"}\n")
        );
    }

    #[test]
    fn an_answer_with_nothing_to_leave_out_is_not_rewritten() {
        for text in [
            r#"{ "source": "https://h.test/a.rar" }"#,
            r#"{ "path": "/srv/a.rar" }"#,
            "",
        ] {
            assert_eq!(
                Withheld::BOTH.rewrite_text(text, &AddressNames::default()),
                None,
                "{text}"
            );
        }
        let addressed = r#"{"source":"https://h.test/one/a.rar"}"#;
        assert_eq!(
            Withheld::NOTHING.rewrite_text(addressed, &AddressNames::default()),
            None
        );
        assert_eq!(
            PASSWORDS.rewrite_text(addressed, &AddressNames::default()),
            None
        );
    }

    #[test]
    fn a_marked_name_is_masked_in_the_shortened_address() {
        let text = r#"{"source":"https://h.test/one/A%7B%7Bs3cret%7D%7D.rar?k=1"}"#;
        assert_eq!(
            Withheld::BOTH
                .rewrite_text(text, &AddressNames::default())
                .as_deref(),
            Some(r#"{"source":"https://h.test/A%7B%7B[redacted]%7D%7D.rar"}"#)
        );
    }
}
