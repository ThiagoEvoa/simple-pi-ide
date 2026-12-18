//! Explicit close-one-before-opening handoff. Pi alone interprets/writes history.
use super::{
    AtomicBool, Duration, HistoryMessage, Instant, Ordering, Path, PiChecks, PiLaunch, PiSession,
    SavedSession, ToolAction, ToolStatus, TranscriptEntry, Value, json, tool_content,
};

pub struct ResumedSession {
    pub session: PiSession,
    pub history: Vec<HistoryMessage>,
    pub saved: SavedSession,
}

/// SPI-032: a resumed history either keeps a live Pi session or stays
/// inspectable as a read-only transcript when its saved working folder is
/// gone. The history-only variant uses only the in-memory SDK, never a Pi
/// conversation, and never writes. Both
/// payloads are boxed so neither variant dwarfs the other.
pub enum ResumeOutcome {
    Session(Box<ResumedSession>),
    HistoryOnly(Box<HistoryOnly>),
}

pub struct HistoryOnly {
    pub saved: SavedSession,
    pub history: Vec<HistoryMessage>,
}

impl PiLaunch {
    pub(crate) fn resume(
        &self,
        project: &Path,
        state_dir: &Path,
        selected: &SavedSession,
        checks: &PiChecks,
        cancelled: &AtomicBool,
    ) -> Result<ResumeOutcome, ()> {
        // Refresh association, file, cwd and saved settings after the explicit
        // handoff, rather than trusting a possibly stale discovery result.
        let mut saved = self
            .catalog(
                project,
                state_dir,
                checks,
                cancelled,
                Some(&selected.path),
                !selected.cwd.is_dir(),
            )?
            .into_iter()
            .find(|row| {
                row.id == selected.id && row.path == selected.path && row.cwd == selected.cwd
            })
            .ok_or(())?;
        if cancelled.load(Ordering::Acquire) {
            return Err(());
        }
        // SPI-032: a saved working folder that no longer exists must not block
        // inspection. Use the refreshed SDK-projected history instead of
        // launching Pi there: never recreate the folder, never fall back to
        // the project root, and never open a child that could receive a prompt.
        if !saved.cwd.is_dir() {
            let history = transcript_history(saved.history.take().ok_or(())?)?;
            if cancelled.load(Ordering::Acquire) {
                return Err(());
            }
            return Ok(ResumeOutcome::HistoryOnly(Box::new(HistoryOnly {
                saved,
                history,
            })));
        }
        if let Some(explicit) = &saved.explicit_model
            && Some(explicit) != saved.saved_model.as_ref()
        {
            // Mirror Pi 1.9's logical-vs-physical selection rule. Only when
            // they differ is a no-session catalog preview needed; never guess
            // that an older model_change is still the effective selection.
            let choices = self.inspect(&saved.cwd, checks).map_err(|_| ())?;
            if choices.virtual_models.contains(explicit) {
                saved.saved_model = Some(explicit.clone());
            }
        }
        if cancelled.load(Ordering::Acquire) {
            return Err(());
        }
        let mut session = self
            .open_inner(&saved.cwd, checks, true, Some(&saved))
            .map_err(|_| ())?;
        // This runs on the background executor. Every post-open rejection
        // must finish disposal before the application releases its handoff slot.
        let history = (|| {
            let deadline = Instant::now() + Duration::from_secs(15);
            session.resumed = true;
            session.selections = Some(session.read_selections(deadline).map_err(|_| ())?);
            let (id, file) = session.history_key.as_ref().ok_or(())?;
            if id != &saved.id
                || file.canonicalize().map_err(|_| ())? != saved.path
                || saved
                    .saved_model
                    .as_ref()
                    .is_some_and(|model| session.selections().model.as_ref() != Some(model))
                || saved
                    .saved_thinking
                    .as_ref()
                    .is_some_and(|level| session.selections().thinking.as_ref() != Some(level))
            {
                return Err(());
            }
            let messages = session.resume_messages(deadline)?;
            if cancelled.load(Ordering::Acquire) || !session.working_folder_is_current() {
                return Err(());
            }
            session.bind(state_dir, project).map_err(|_| ())?;
            Ok(messages)
        })();
        let Ok(messages) = history else {
            session.close();
            return Err(());
        };
        Ok(ResumeOutcome::Session(Box::new(ResumedSession {
            session,
            history: messages,
            saved,
        })))
    }
}

/// Build the inspectable transcript from Pi message records. Shared by the
/// live RPC resume and SPI-032's read-only SDK projection so both apply the same
/// policy (no images or private thinking/opaque metadata in the transcript).
fn transcript_history(messages: Vec<Value>) -> Result<Vec<HistoryMessage>, ()> {
    let mut history: Vec<HistoryMessage> = Vec::new();
    for message in messages {
        let role = message["role"].as_str().ok_or(())?;
        // Pi custom messages may participate in context without being visible.
        if role == "custom" && message["display"] == false {
            continue;
        }
        // The session file carries an RFC3339 timestamp per message; keep it
        // verbatim for the transcript's in-bubble clock and day chips.
        let timestamp = message["timestamp"]
            .as_str()
            .filter(|timestamp| !timestamp.is_empty())
            .map(str::to_owned);
        if role == "toolResult" {
            let id = message["toolCallId"].as_str().ok_or(())?;
            if let Some(tool) =
                history
                    .iter_mut()
                    .rev()
                    .find_map(|record| match &mut record.entry {
                        TranscriptEntry::Tool(tool) if tool.id == id => Some(tool),
                        _ => None,
                    })
            {
                if message["toolName"].as_str() != Some(tool.name.as_str()) {
                    return Err(());
                }
                tool.status = if message["isError"].as_bool().ok_or(())? {
                    ToolStatus::Error
                } else {
                    ToolStatus::Completed
                };
                tool.output = Some(tool_content(&message).map_err(|_| ())?);
            }
            continue;
        }
        let label = match role {
            "user" => "You".to_owned(),
            "assistant" => match (message["provider"].as_str(), message["model"].as_str()) {
                (Some(provider), Some(model)) => {
                    format!("Pi · {provider}/{model} · saved history")
                }
                _ => "Pi · saved history".to_owned(),
            },
            _ => "Pi · saved context".to_owned(),
        };
        if let Some(text) = message["content"].as_str() {
            if !text.is_empty() {
                history.push(HistoryMessage {
                    role: label,
                    timestamp,
                    entry: TranscriptEntry::Text(text.to_owned()),
                });
            }
        } else if let Some(content) = message["content"].as_array() {
            for block in content {
                match block["type"].as_str() {
                    Some("text") => {
                        let text = block["text"].as_str().ok_or(())?;
                        if !text.is_empty() {
                            history.push(HistoryMessage {
                                role: label.clone(),
                                timestamp: timestamp.clone(),
                                entry: TranscriptEntry::Text(text.to_owned()),
                            });
                        }
                    }
                    Some("toolCall") if role == "assistant" => {
                        history.push(HistoryMessage {
                            role: label.clone(),
                            timestamp: timestamp.clone(),
                            entry: TranscriptEntry::Tool(ToolAction {
                                id: block["id"].as_str().ok_or(())?.into(),
                                name: block["name"].as_str().ok_or(())?.into(),
                                args: serde_json::to_string(&block["arguments"]).map_err(|_| ())?,
                                file_target: ToolAction::file_target(
                                    block["name"].as_str().ok_or(())?,
                                    &block["arguments"],
                                ),
                                status: ToolStatus::Incomplete,
                                progress: Vec::new(),
                                output: None,
                            }),
                        });
                    }
                    // Images and private thinking/opaque metadata are not
                    // transcript text; same policy as live streaming.
                    _ => {}
                }
            }
        }
    }
    Ok(history)
}

impl PiSession {
    /// SPI-062: retained outside the request primitive. A fixed-id
    /// `get_messages` used for resume/fork identity refresh; its `()` error
    /// is the feature's own outcome, not the transport primitive's.
    pub(super) fn resume_messages(&mut self, deadline: Instant) -> Result<Vec<HistoryMessage>, ()> {
        self.write(
            &json!({"id":"ide-resume-messages", "type":"get_messages"}),
            deadline,
        )
        .map_err(|_| ())?;
        let messages = loop {
            let record = self.read(deadline).map_err(|_| ())?;
            if record["type"] != "response" || record["id"] != "ide-resume-messages" {
                continue;
            }
            if record["command"] != "get_messages" || record["success"] != true {
                return Err(());
            }
            break record
                .pointer("/data/messages")
                .and_then(Value::as_array)
                .cloned()
                .ok_or(())?;
        };
        transcript_history(messages)
    }
}
