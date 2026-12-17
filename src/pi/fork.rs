//! SPI-045: parse Pi's fork-selection data (`get_fork_messages` result) and
//! the confirmed-fork result (`fork` result). Both come from Pi's own RPC
//! data; the IDE never reconstructs or edits session history to present or
//! create them. A malformed or missing shape is an honest failure, never a
//! guessed fork point.

use serde_json::Value;

/// One user turn offered as a fork point, exactly as Pi reports it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ForkMessage {
    /// The entry Pi would fork from (a user message entry id).
    pub entry_id: String,
    /// The user message text Pi reported for this fork point.
    pub text: String,
}

/// The outcome of a confirmed fork. `cancelled` is true when the user
/// canceled at Pi's `session_before_fork` prompt; no session change occurs
/// in that case and the source session is left exactly as it was.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ForkResult {
    pub cancelled: bool,
    /// The selected user message text Pi echoed for the fork.
    pub text: String,
}

/// SPI-045: honest outcomes for fork reads and confirmation. None of them
/// change the source session or its history.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ForkFailure {
    /// A read-only RPC failed or answered with a shape that was not parsed.
    Unavailable,
    /// Pi may have created the fork, but its identity/history or the local
    /// project association could not be confirmed. Never retry automatically.
    Unconfirmed,
}

impl ForkFailure {
    pub(crate) const fn message(self) -> &'static str {
        match self {
            Self::Unavailable => {
                "Pi could not answer the fork request. Nothing about the session was changed; close and retry, or inspect the session in Pi."
            }
            Self::Unconfirmed => {
                "Could not confirm the fork's identity, history or project association. Pi may have created a new session. This connection was closed; inspect saved sessions and reopen the intended one before continuing. Nothing was sent to the model."
            }
        }
    }
}

/// Parse a verified `get_fork_messages` response payload. A malformed or
/// missing shape is an honest failure, never a guessed fork point.
pub(crate) fn parse_fork_messages(data: &Value) -> Result<Vec<ForkMessage>, ForkFailure> {
    let messages = data
        .get("messages")
        .and_then(Value::as_array)
        .ok_or(ForkFailure::Unavailable)?;
    let mut result = Vec::with_capacity(messages.len());
    for message in messages {
        let entry_id = message
            .get("entryId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or(ForkFailure::Unavailable)?;
        // Pi only lists user messages that carry text, so a missing text is
        // tolerated as empty rather than inventing content.
        let text = message.get("text").and_then(Value::as_str).unwrap_or("");
        result.push(ForkMessage {
            entry_id: entry_id.to_owned(),
            text: text.to_owned(),
        });
    }
    Ok(result)
}

/// Parse a verified `fork` response payload. `cancelled` must be present and
/// boolean; the echoed text is optional (a canceled fork carries none).
pub(crate) fn parse_fork_result(data: &Value) -> Result<ForkResult, ForkFailure> {
    let cancelled = data
        .get("cancelled")
        .and_then(Value::as_bool)
        .ok_or(ForkFailure::Unavailable)?;
    let text = data.get("text").and_then(Value::as_str).unwrap_or("");
    Ok(ForkResult {
        cancelled,
        text: text.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_fork_points_from_verified_payload() {
        let data = json!({"messages": [
            {"entryId": "u1", "text": "first question"},
            {"entryId": "u2", "text": "second question"}
        ]});
        let messages = parse_fork_messages(&data).expect("payload parses");
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].entry_id, "u1");
        assert_eq!(messages[0].text, "first question");
        assert_eq!(messages[1].entry_id, "u2");
    }

    #[test]
    fn malformed_fork_payloads_fail_honestly() {
        // A missing messages list, a non-array, or a missing/empty entry id
        // is never guessed into a fork point.
        assert!(parse_fork_messages(&json!({})).is_err());
        assert!(parse_fork_messages(&json!({"messages": "nope"})).is_err());
        assert!(parse_fork_messages(&json!({"messages": [{"text": "x"}]})).is_err());
        assert!(parse_fork_messages(&json!({"messages": [{"entryId": "", "text": "x"}]})).is_err());
    }

    #[test]
    fn parses_confirmed_and_canceled_fork_results() {
        let confirmed = parse_fork_result(&json!({"text": "first question", "cancelled": false}))
            .expect("confirmed parses");
        assert!(!confirmed.cancelled);
        assert_eq!(confirmed.text, "first question");
        // A canceled fork carries no echoed text; cancelled must be explicit.
        let canceled = parse_fork_result(&json!({"cancelled": true})).expect("canceled parses");
        assert!(canceled.cancelled);
        assert_eq!(canceled.text, "");
        // A missing/non-boolean cancelled flag is an honest failure.
        assert!(parse_fork_result(&json!({"text": "x"})).is_err());
        assert!(parse_fork_result(&json!({"cancelled": "yes"})).is_err());
    }
}
