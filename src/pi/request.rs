//! Private, serial request/response envelope and bounded pipe I/O.
//!
//! The chat runtime still owns the session. `&mut PiSession` prevents a second
//! reader/request from competing on its pipes. This is not a multiplexer: idle
//! feature requests ignore unrelated IDs/events, as before, under ONE deadline.
//! Streaming retains its event loop and stop polling through `read_inner`.
use super::{Duration, Instant, MAX_RECORD, PiSession, Read, TurnError, Value, Write, json};

pub(super) enum RequestReply {
    Accepted(Value),
    /// A validated success:false envelope, not proof of mutation rollback.
    /// `error` is the raw diagnostic the peer sent; command boundaries may
    /// only match it against their own allowlist and must never surface it
    /// verbatim as user text.
    Rejected(Option<String>),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum RequestFailure {
    /// No bytes from THIS request were written. Earlier operations may have run.
    NotSent,
    /// Some/all bytes were written, or the response was lost/malformed. Never
    /// retry a mutation or infer that Pi left its history unchanged from this.
    PossiblySent,
}

struct WriteFailure {
    error: TurnError,
    written: usize,
}

impl PiSession {
    pub(super) fn request(
        &mut self,
        namespace: &str,
        command: &str,
        mut payload: Value,
        deadline: Instant,
    ) -> Result<RequestReply, RequestFailure> {
        let fields = payload.as_object_mut().ok_or(RequestFailure::NotSent)?;
        let id = format!("ide-{namespace}-{}", self.next_request);
        self.next_request = self
            .next_request
            .checked_add(1)
            .ok_or(RequestFailure::NotSent)?;
        fields.insert("id".into(), json!(id));
        fields.insert("type".into(), json!(command));
        // Bound request records too, before any pipe side effect. Existing run
        // writes keep their established limits; this is the idle request slice.
        let mut bytes = serde_json::to_vec(&payload).map_err(|_| RequestFailure::NotSent)?;
        if bytes.len() > MAX_RECORD {
            return Err(RequestFailure::NotSent);
        }
        bytes.push(b'\n');
        self.write_bytes(&bytes, deadline).map_err(|failure| {
            if failure.written == 0 {
                RequestFailure::NotSent
            } else {
                RequestFailure::PossiblySent
            }
        })?;
        loop {
            let response = self
                .read(deadline)
                .map_err(|_| RequestFailure::PossiblySent)?;
            if response.get("id").and_then(Value::as_str) != Some(&id) {
                continue;
            }
            if response.get("type").and_then(Value::as_str) != Some("response")
                || response.get("command").and_then(Value::as_str) != Some(command)
            {
                return Err(RequestFailure::PossiblySent);
            }
            return match response.get("success").and_then(Value::as_bool) {
                Some(true) => Ok(RequestReply::Accepted(
                    response.get("data").cloned().unwrap_or(Value::Null),
                )),
                Some(false) => Ok(RequestReply::Rejected(
                    response
                        .get("error")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                )),
                None => Err(RequestFailure::PossiblySent),
            };
        }
    }

    pub(super) fn write(&mut self, value: &Value, deadline: Instant) -> Result<(), TurnError> {
        let mut bytes = serde_json::to_vec(value).map_err(|_| TurnError::Failed)?;
        bytes.push(b'\n');
        self.write_bytes(&bytes, deadline)
            .map_err(|failure| failure.error)
    }

    fn write_bytes(&mut self, bytes: &[u8], deadline: Instant) -> Result<(), WriteFailure> {
        let mut written = 0;
        while written < bytes.len() {
            self.check_deadline(deadline)
                .map_err(|error| WriteFailure { error, written })?;
            match self.stdin.write(&bytes[written..]) {
                Ok(0) => {
                    return Err(WriteFailure {
                        error: TurnError::Failed,
                        written,
                    });
                }
                Ok(count) => written += count,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => {
                    return Err(WriteFailure {
                        error: TurnError::Failed,
                        written,
                    });
                }
            }
        }
        Ok(())
    }
    fn check_deadline(&self, deadline: Instant) -> Result<(), TurnError> {
        if self.process.checks.is_closed() {
            return Err(TurnError::Failed);
        }
        if Instant::now() >= deadline {
            return Err(TurnError::TimedOut);
        }
        Ok(())
    }

    pub(super) fn read(&mut self, deadline: Instant) -> Result<Value, TurnError> {
        self.read_inner(deadline, |_| Ok(()))
    }

    /// Reads one record while a run is active. Between polls, drains pending
    /// stop requests so an `abort` reaches Pi promptly even while the agent is
    /// silent (SPI-024).
    pub(super) fn read_inner(
        &mut self,
        deadline: Instant,
        mut poll: impl FnMut(&mut Self) -> Result<(), TurnError>,
    ) -> Result<Value, TurnError> {
        let mut buffer = [0; 8192];
        loop {
            self.check_deadline(deadline)?;
            poll(self)?;
            if let Some(newline) = self.pending.iter().position(|byte| *byte == b'\n') {
                if newline > MAX_RECORD {
                    return Err(TurnError::TranscriptLimit);
                }
                let line: Vec<u8> = self.pending.drain(..=newline).collect();
                return serde_json::from_slice(&line).map_err(|_| TurnError::Failed);
            }
            if self.pending.len() > MAX_RECORD {
                return Err(TurnError::TranscriptLimit);
            }
            match self.stdout.read(&mut buffer) {
                Ok(0) => return Err(TurnError::Failed),
                Ok(count) => self.pending.extend_from_slice(&buffer[..count]),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return Err(TurnError::Failed),
            }
        }
    }
}
