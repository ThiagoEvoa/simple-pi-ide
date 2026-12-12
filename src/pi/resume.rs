//! Explicit close-one-before-opening handoff. Pi alone interprets/writes history.
use super::*;

pub(crate) struct ResumedSession {
    pub session: PiSession,
    pub history: Vec<(String, TranscriptEntry)>,
    pub saved: SavedSession,
}

impl PiLaunch {
    pub(crate) fn resume(
        &self,
        project: &Path,
        state_dir: &Path,
        selected: &SavedSession,
        checks: &PiChecks,
        cancelled: &AtomicBool,
    ) -> Result<ResumedSession, ()> {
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
        Ok(ResumedSession {
            session,
            history: messages,
            saved,
        })
    }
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
        let mut history: Vec<(String, TranscriptEntry)> = Vec::new();
        for message in messages {
            let role = message["role"].as_str().ok_or(())?;
            if role == "toolResult" {
                let id = message["toolCallId"].as_str().ok_or(())?;
                if let Some((_, TranscriptEntry::Tool(tool))) = history.iter_mut().rev().find(
                    |(_, entry)| matches!(entry, TranscriptEntry::Tool(tool) if tool.id == id),
                ) {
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
                                history
                                    .push((label.clone(), TranscriptEntry::Text(text.to_owned())));
                            }
                        }
                        Some("toolCall") if role == "assistant" => {
                            history.push((
                                label.clone(),
                                TranscriptEntry::Tool(ToolAction {
                                    id: block["id"].as_str().ok_or(())?.into(),
                                    name: block["name"].as_str().ok_or(())?.into(),
                                    args: serde_json::to_string(&block["arguments"])
                                        .map_err(|_| ())?,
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
}
