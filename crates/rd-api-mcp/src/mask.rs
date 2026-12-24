//! One mask over every tool answer (RD-120-57).
//!
//! An indexer hit's download address carries the indexer's API key in its query, because that
//! is how the file is fetched later; queued into the LinkGrabber, it becomes a candidate's
//! address and a download's source, in clear. The REST routes hand those rows to the owner's own
//! browser. A tool hands them to a model, which is the first of the owner's four marks.
//!
//! Masking each tool that happens to carry an address today would miss the next one, so every
//! answer passes through here on its way out of `RdMcpServer::call_tool`: every string, at any
//! depth -- text content, structured content, and a JSON-RPC error's message and data. A string
//! that is an address with a host loses its credentials through `rd_core::redact_url`; any other
//! string goes through `rd_core::redact_text`, which finds addresses, `Authorization` lines and
//! `Bearer` values inside prose. Both keep the parameter's name and replace only its value, and
//! both leave a string with nothing to hide byte-for-byte, so ids and every other value a later
//! tool takes as its input come out exactly as they went in. A webhook address of a service that
//! keeps its secret in the path loses that path too (`super::webhook_mask`, RD-1190-21).

use rd_api_core::withheld::Withheld;
use rmcp::model::{CallToolResponse, CallToolResult, ContentBlock};
use serde_json::Value;

/// The answer of one tool call, with every credential in an address masked.
pub(crate) fn mask_response(
    answer: Result<CallToolResponse, rmcp::ErrorData>,
) -> Result<CallToolResponse, rmcp::ErrorData> {
    match answer {
        Ok(CallToolResponse::Complete(mut result)) => {
            mask_result(&mut result);
            Ok(CallToolResponse::Complete(result))
        }
        // No tool produces the other two shapes; a future one would carry no tool output yet.
        Ok(other) => Ok(other),
        Err(mut error) => {
            if let Some(masked) = mask_string(&error.message) {
                error.message = masked.into();
            }
            if let Some(data) = error.data.as_mut() {
                mask_value(data);
            }
            Err(error)
        }
    }
}

/// The caller of the current tool call, as a route's handler is handed it.
pub(crate) fn caller() -> axum::Extension<rd_api_core::auth::Granted> {
    axum::Extension(super::granted_now().into())
}

/// What a tool's answer leaves out for a token that may not operate the queue: the archive
/// password in a stored name (RD-1640-03) and the parts of a download address beyond scheme,
/// host, port and file name (RD-1650-28). A tool follows the routes it reaches.
pub(crate) fn withheld(tool: &str, granted: &[rd_core::Scope]) -> Withheld {
    super::TOOL_POLICY
        .iter()
        .chain(super::TOOL_ALSO_REACHES)
        .filter(|entry| entry.tool == tool)
        .map(|entry| Withheld::on_route(entry.path, &entry.method, granted))
        .fold(Withheld::NOTHING, |all, one| Withheld {
            passwords: all.passwords || one.passwords,
            addresses: all.addresses || one.addresses,
        })
}

/// [`withhold`] with the names in `answer` that are a piece of an address it does not carry beside
/// them, looked up as `require_session` does for the route's answer.
pub(crate) async fn told(
    withheld: Withheld,
    answer: Result<CallToolResponse, rmcp::ErrorData>,
    state: &rd_api_core::AppState,
) -> Result<CallToolResponse, rmcp::ErrorData> {
    if withheld == Withheld::NOTHING {
        return answer;
    }
    let Ok(CallToolResponse::Complete(result)) = &answer else {
        return withhold(withheld, &rd_core::AddressNames::default(), answer);
    };
    let mut documents: Vec<Value> = result
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text(content) => serde_json::from_str(&content.text).ok(),
            _ => None,
        })
        .collect();
    documents.extend(result.structured_content.clone());
    let names = withheld
        .names(&Value::Array(documents), &state.database)
        .await;
    let names = names.map_err(|error| rmcp::ErrorData::internal_error(error.to_string(), None))?;
    withhold(withheld, &names, answer)
}

/// `answer` without what `withheld` names; a refusal that quotes an address included.
pub(crate) fn withhold(
    withheld: Withheld,
    names: &rd_core::AddressNames,
    mut answer: Result<CallToolResponse, rmcp::ErrorData>,
) -> Result<CallToolResponse, rmcp::ErrorData> {
    match &mut answer {
        Ok(CallToolResponse::Complete(result)) => {
            for block in &mut result.content {
                if let ContentBlock::Text(content) = block
                    && let Some(told) = withheld.rewrite_text(&content.text, names)
                {
                    content.text = told;
                }
            }
            if let Some(structured) = result.structured_content.as_mut() {
                withheld.rewrite_value(structured, names);
            }
        }
        Ok(_) => {}
        Err(error) => {
            if let Some(told) = withheld.rewrite_text(&error.message, names) {
                error.message = told.into();
            }
            if let Some(data) = error.data.as_mut() {
                withheld.rewrite_value(data, names);
            }
        }
    }
    answer
}

fn mask_result(result: &mut CallToolResult) {
    for block in &mut result.content {
        if let ContentBlock::Text(content) = block {
            if let Some(masked) = mask_text(&content.text) {
                content.text = masked;
            }
        } else if let Ok(mut value) = serde_json::to_value(&*block)
            && mask_value(&mut value)
            && let Ok(masked) = serde_json::from_value(value)
        {
            *block = masked;
        }
    }
    if let Some(structured) = result.structured_content.as_mut() {
        mask_value(structured);
    }
}

/// A text block: nearly always a JSON document (`error::json_result`), walked value by value
/// so an address is recognised whole; anything else as prose.
fn mask_text(text: &str) -> Option<String> {
    match serde_json::from_str::<Value>(text) {
        Ok(mut value) => {
            if !mask_value(&mut value) {
                return None;
            }
            // `json_result` writes pretty JSON; an unchanged answer is never rewritten at all.
            serde_json::to_string_pretty(&value).ok()
        }
        Err(_) => mask_string(text),
    }
}

/// Masks every string in `value`, keys included; whether anything changed.
pub(crate) fn mask_value(value: &mut Value) -> bool {
    match value {
        Value::String(text) => match mask_string(text) {
            Some(masked) => {
                *text = masked;
                true
            }
            None => false,
        },
        Value::Array(items) => items
            .iter_mut()
            .fold(false, |changed, item| mask_value(item) | changed),
        Value::Object(map) => {
            let mut changed = false;
            if map.keys().any(|key| mask_string(key).is_some()) {
                let entries = std::mem::take(map);
                for (key, nested) in entries {
                    map.insert(mask_string(&key).unwrap_or(key), nested);
                }
                changed = true;
            }
            map.values_mut()
                .fold(changed, |changed, nested| mask_value(nested) | changed)
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

/// The masked string, or `None` when it has nothing to hide.
fn mask_string(text: &str) -> Option<String> {
    // Any scheme with a host, so `nntp://user:pass@host` and `davs://…?token=` are covered too,
    // which the prose scan's short list of schemes would not find.
    let masked = match url::Url::parse(text) {
        Ok(address) if address.has_host() => {
            let masked = rd_core::redact_url(&address);
            if masked == address.as_str() {
                // Nothing in the user info or the query; a webhook's path may still be a key.
                return super::webhook_mask::mask_known(&address);
            }
            masked
        }
        _ => rd_core::redact_text(text),
    };
    // A Slack, Discord or Teams webhook keeps its secret in the path (RD-1190-21).
    let masked = super::webhook_mask::mask_in_text(&masked).unwrap_or(masked);
    (masked != text).then_some(masked)
}

#[cfg(test)]
mod tests {
    use super::{mask_response, mask_value, withheld, withhold};
    use rd_api_core::withheld::Withheld;
    use rd_core::AddressNames;
    use rmcp::model::{CallToolResponse, CallToolResult, ContentBlock};

    const KEY: &str = "0123456789abcdef";

    #[test]
    fn a_tool_over_a_route_that_answers_names_follows_that_route() {
        use rd_core::Scope;
        for (tool, scope) in [
            ("list_downloads", Scope::Read),
            ("get_torrent_details", Scope::Read),
            ("list_subscription_items", Scope::Config),
            ("readd_history_entry", Scope::Intake),
        ] {
            assert_eq!(withheld(tool, &[scope]), Withheld::BOTH, "{tool}");
            let whole = withheld(tool, &[scope, Scope::Queue]);
            assert_eq!(whole, Withheld::NOTHING, "{tool}");
        }
        for tool in ["collect_links", "add_downloads", "list_remote_jobs"] {
            let told = withheld(tool, &[Scope::Intake, Scope::Secrets]);
            assert!(told.addresses, "{tool}");
        }
        let settings = withheld("get_settings", &[Scope::Config]);
        assert_eq!(settings, Withheld::NOTHING, "a template keeps its braces");
        assert!(!withheld("get_about", &[Scope::Read]).addresses);
    }

    #[test]
    fn text_and_errors_tell_an_address_shortened() {
        let address = format!("https://hoster.example/{KEY}/a.rar");
        let text = format!("{{\"source\":\"{address}\"}}");
        let answer = Ok(CallToolResult::success(vec![ContentBlock::text(text)]).into());
        assert_eq!(
            text_of(withhold(Withheld::BOTH, &AddressNames::default(), answer)),
            r#"{"source":"https://hoster.example/a.rar"}"#
        );
        let error = rmcp::ErrorData::internal_error(
            format!("failed on {address}"),
            Some(serde_json::json!({ "url": address })),
        );
        let Err(error) = withhold(Withheld::BOTH, &AddressNames::default(), Err(error)) else {
            panic!("still an error");
        };
        let rendered = serde_json::to_string(&error).expect("serialises");
        assert!(!rendered.contains(KEY), "{rendered}");
    }

    fn text_of(answer: Result<CallToolResponse, rmcp::ErrorData>) -> String {
        match answer {
            Ok(CallToolResponse::Complete(result)) => match &result.content[0] {
                ContentBlock::Text(content) => content.text.clone(),
                _ => panic!("a text block"),
            },
            _ => panic!("a complete answer"),
        }
    }

    #[test]
    fn an_address_loses_its_key_at_any_depth_and_an_id_stays() {
        let mut answer = serde_json::json!({
            "items": [{
                "id": "0192f0c4-0000-7000-8000-00000000abcd",
                "url": format!("https://indexer.example/api?t=get&id=7&apikey={KEY}"),
                "note": format!("fetched https://indexer.example/getnzb?r=1&token={KEY} ok"),
                "server": format!("nntp://user:{KEY}@news.example:563"),
            }],
            "plain": "https://example.com/a?page=2",
        });
        let before = answer.clone();
        assert!(mask_value(&mut answer));
        let rendered = answer.to_string();
        assert!(!rendered.contains(KEY), "{rendered}");
        assert_eq!(answer["items"][0]["id"], before["items"][0]["id"]);
        assert_eq!(answer["plain"], before["plain"]);
        assert!(rendered.contains("apikey="), "the name stays: {rendered}");
    }

    #[test]
    fn an_answer_with_nothing_to_hide_is_not_rewritten() {
        // Compact on purpose: re-serialising would make it pretty, so equality proves no rewrite.
        let text = r#"{"id":"abc","url":"https://Example.COM"}"#;
        let answer = Ok(CallToolResult::success(vec![ContentBlock::text(text)]).into());
        assert_eq!(text_of(mask_response(answer)), text);
    }

    #[test]
    fn a_webhook_s_path_secret_is_masked_as_a_value_and_inside_prose() {
        let hook = format!("https://hooks.slack.com/services/T0/B0/{KEY}");
        let mut answer = serde_json::json!({
            "endpoint": hook,
            "detail": format!("POST {hook} failed: 404"),
        });
        assert!(mask_value(&mut answer));
        let rendered = answer.to_string();
        assert!(!rendered.contains(KEY), "{rendered}");
        assert_eq!(answer["endpoint"], "https://hooks.slack.com/[redacted]");
    }

    #[test]
    fn text_structured_content_and_errors_are_all_masked() {
        let address = format!("https://indexer.example/api?apikey={KEY}");
        let mut result = CallToolResult::success(vec![ContentBlock::text(format!(
            "{{\"url\":\"{address}\"}}"
        ))]);
        result.structured_content = Some(serde_json::json!({ "url": address }));
        let Ok(CallToolResponse::Complete(masked)) = mask_response(Ok(result.into())) else {
            panic!("a complete answer");
        };
        let rendered = serde_json::to_string(&masked).expect("serialises");
        assert!(!rendered.contains(KEY), "{rendered}");

        let prose = Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "could not fetch {address}"
        ))])
        .into());
        assert!(!text_of(mask_response(prose)).contains(KEY));

        let error = rmcp::ErrorData::internal_error(
            format!("failed on {address}"),
            Some(serde_json::json!({ "url": address })),
        );
        let Err(error) = mask_response(Err(error)) else {
            panic!("still an error");
        };
        let rendered = serde_json::to_string(&error).expect("serialises");
        assert!(!rendered.contains(KEY), "{rendered}");
    }
}
