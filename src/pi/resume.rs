//! Explicit close-one-before-opening handoff. Pi alone interprets/writes history.
use super::*;

pub(crate) struct ResumedSession {
    pub session: PiSession,
    pub history: Vec<(String, TranscriptEntry)>,
    pub saved: SavedSession,
}

/// SPI-032: a resumed history either keeps a live Pi session or stays
/// inspectable as a read-only transcript when its saved working folder is
/// gone. The history-only variant never spawns Pi and never writes. Both
/// payloads are boxed so neither variant dwarfs the other.
pub(crate) enum ResumeOutcome {
    Session(Box<ResumedSession>),
    HistoryOnly(Box<HistoryOnly>),
}

pub(crate) struct HistoryOnly {
    pub saved: SavedSession,
    pub history: Vec<(String, TranscriptEntry)>,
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
            .catalog(project, state_dir, checks, cancelled, Some(&selected.path))?
            .into_iter()
            .find(|row| {
                row.id == selected.id && row.path == selected.path && row.cwd == selected.cwd
            })
            .ok_or(())?;
        if cancelled.load(Ordering::Acquire) {
            return Err(());
        }
        // SPI-032: a saved working folder that no longer exists must not block
        // inspection. Read the surviving history from its file instead of
        // launching Pi there: never recreate the folder, never fall back to
        // the project root, and never open a child that could receive a prompt.
        if !saved.cwd.is_dir() {
            let history = self.read_saved_history(&saved)?;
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
        Ok(ResumeOutcome::Session(Box::new(ResumedSession {
            session,
            history: messages,
            saved,
        })))
    }

    /// SPI-032: read a saved session's surviving history when its working
    /// folder is missing. A pure read of the history file — no Pi child, no
    /// writes — so nothing can be sent to or through Pi.
    fn read_saved_history(
        &self,
        saved: &SavedSession,
    ) -> Result<Vec<(String, TranscriptEntry)>, ()> {
        // Same bounded read as the discovery adapter's selected-history check.
        const LIMIT: u64 = 32 * 1024 * 1024;
        let metadata = std::fs::metadata(&saved.path).map_err(|_| ())?;
        if !metadata.is_file() || metadata.len() > LIMIT {
            return Err(());
        }
        let content = std::fs::read(&saved.path).map_err(|_| ())?;
        if content.len() as u64 > LIMIT {
            return Err(());
        }
        let text = std::str::from_utf8(&content).map_err(|_| ())?;
        let mut messages = Vec::new();
        let mut header = false;
        for line in text.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let entry: Value = serde_json::from_str(line).map_err(|_| ())?;
            match entry.get("type").and_then(Value::as_str) {
                Some("session") => {
                    // The refreshed catalog row and the file must still
                    // describe the same session before anything is shown.
                    if header || entry.get("id").and_then(Value::as_str) != Some(saved.id.as_str())
                    {
                        return Err(());
                    }
                    header = true;
                }
                Some("message") => messages.push(entry.get("message").cloned().ok_or(())?),
                // Other record types (selection changes, unknown metadata)
                // do not contribute transcript text.
                _ => {}
            }
        }
        if !header {
            return Err(());
        }
        transcript_history(messages)
    }
}

/// Build the inspectable transcript from Pi message records. Shared by the
/// live RPC resume and SPI-032's file-only read so both apply the same
/// policy (no images or private thinking/opaque metadata in the transcript).
fn transcript_history(messages: Vec<Value>) -> Result<Vec<(String, TranscriptEntry)>, ()> {
    let mut history: Vec<(String, TranscriptEntry)> = Vec::new();
    for message in messages {
        let role = message["role"].as_str().ok_or(())?;
        if role == "toolResult" {
            let id = message["toolCallId"].as_str().ok_or(())?;
            if let Some((_, TranscriptEntry::Tool(tool))) = history
                .iter_mut()
                .rev()
                .find(|(_, entry)| matches!(entry, TranscriptEntry::Tool(tool) if tool.id == id))
            {
                tool.status = if message["isError"] == true {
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
                history.push((label.clone(), TranscriptEntry::Text(text.to_owned())));
            }
        } else if let Some(content) = message["content"].as_array() {
            for block in content {
                match block["type"].as_str() {
                    Some("text") => {
                        let text = block["text"].as_str().ok_or(())?;
                        if !text.is_empty() {
                            history.push((label.clone(), TranscriptEntry::Text(text.to_owned())));
                        }
                    }
                    Some("toolCall") if role == "assistant" => {
                        history.push((
                            label.clone(),
                            TranscriptEntry::Tool(ToolAction {
                                id: block["id"].as_str().ok_or(())?.into(),
                                name: block["name"].as_str().ok_or(())?.into(),
                                args: serde_json::to_string(&block["arguments"]).map_err(|_| ())?,
                                status: ToolStatus::Incomplete,
                                progress: Vec::new(),
                                output: None,
                            }),
                        ));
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
    fn resume_messages(&mut self, deadline: Instant) -> Result<Vec<(String, TranscriptEntry)>, ()> {
        self.write(
            json!({"id":"ide-resume-messages", "type":"get_messages"}),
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
