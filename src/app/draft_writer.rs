//! One bounded mailbox and one owned drain job. Snapshots are coherent UI
//! captures; encoding and atomic replacement happen only on the background executor.
use crate::local_state::{self, StoredDraft};
use futures::channel::oneshot;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct State {
    latest: Arc<Vec<StoredDraft>>,
    revision: u64,
    persisted: u64,
    running: bool,
    waiters: Vec<(u64, oneshot::Sender<Result<u64, ()>>)>,
}

pub(super) struct DraftWriter {
    path: PathBuf,
    state: Mutex<State>,
    executor: gpui::BackgroundExecutor,
    #[cfg(test)]
    gate: Mutex<Option<oneshot::Receiver<()>>>,
    #[cfg(test)]
    written: Mutex<Vec<u64>>,
}

impl DraftWriter {
    pub(super) fn new(path: PathBuf, executor: gpui::BackgroundExecutor) -> Arc<Self> {
        Arc::new(Self {
            path,
            state: Mutex::new(State::default()),
            executor,
            #[cfg(test)]
            gate: Mutex::new(None),
            #[cfg(test)]
            written: Mutex::new(Vec::new()),
        })
    }

    /// Establish the restored baseline without migrating/replacing it on launch.
    pub(super) fn initialize(&self, rows: Vec<StoredDraft>) {
        self.state.lock().unwrap().latest = Arc::new(rows);
    }

    pub(super) fn revision(&self) -> u64 {
        self.state.lock().unwrap().revision
    }

    pub(super) fn submit(self: &Arc<Self>, rows: Vec<StoredDraft>) -> u64 {
        let mut state = self.state.lock().unwrap();
        if *state.latest != rows {
            state.revision += 1;
            state.latest = Arc::new(rows);
        }
        self.start(&mut state);
        state.revision
    }

    // Called with the mailbox locked: no racing submit/flush can start a second
    // writer. The job owns the Arc until drained, even if the UI is destroyed.
    fn start(self: &Arc<Self>, state: &mut State) {
        if state.running || state.persisted == state.revision {
            return;
        }
        state.running = true;
        let writer = self.clone();
        self.executor
            .spawn(async move { writer.drain().await })
            .detach();
    }

    async fn drain(&self) {
        loop {
            let (revision, rows) = {
                let state = self.state.lock().unwrap();
                (state.revision, state.latest.clone())
            };
            #[cfg(test)]
            {
                let gate = self.gate.lock().unwrap().take();
                if let Some(gate) = gate {
                    gate.await.unwrap();
                }
            }
            let result = local_state::encode(rows.as_ref())
                .and_then(|bytes| local_state::atomic_replace(&self.path, &bytes));
            let mut state = self.state.lock().unwrap();
            match result {
                Ok(()) => {
                    state.persisted = revision;
                    #[cfg(test)]
                    self.written.lock().unwrap().push(revision);
                }
                Err(error) => {
                    eprintln!("Could not save chat drafts: {error}");
                    // Retain latest dirty snapshot. No automatic retry spin:
                    // another durable mutation or explicit flush retries it.
                    state.running = false;
                    for (_, waiter) in state.waiters.drain(..) {
                        let _ = waiter.send(Err(()));
                    }
                    return;
                }
            }
            let persisted = state.persisted;
            let mut pending = Vec::new();
            for (target, waiter) in state.waiters.drain(..) {
                if persisted >= target {
                    let _ = waiter.send(Ok(persisted));
                } else if !waiter.is_canceled() {
                    pending.push((target, waiter));
                }
            }
            state.waiters = pending;
            if state.persisted == state.revision {
                state.running = false;
                return;
            }
        }
    }

    /// Success acknowledges at least target, not merely a completed job.
    /// Cancellation drops only this acknowledgment, never the owned writer.
    pub(super) async fn flush(self: &Arc<Self>, target: u64) -> Result<u64, ()> {
        let receive = {
            let mut state = self.state.lock().unwrap();
            if target > state.revision {
                return Err(());
            }
            if state.persisted >= target {
                return Ok(state.persisted);
            }
            let (send, receive) = oneshot::channel();
            state.waiters.retain(|(_, waiter)| !waiter.is_canceled());
            state.waiters.push((target, send));
            self.start(&mut state);
            receive
        };
        receive.await.map_err(|_| ())?
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use futures::{FutureExt, pin_mut, poll};
    use gpui::TestAppContext;
    use std::sync::atomic::{AtomicU64, Ordering};

    static ID: AtomicU64 = AtomicU64::new(0);
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "spi059-{}-{}",
                std::process::id(),
                ID.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn writer(&self, cx: &TestAppContext) -> Arc<DraftWriter> {
            DraftWriter::new(self.0.join("drafts.json"), cx.background_executor.clone())
        }
        fn read(&self) -> Vec<StoredDraft> {
            local_state::load_drafts(&self.0.join("drafts.json")).unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn row(owner: &str, message: &str) -> StoredDraft {
        StoredDraft {
            project: format!("/disposable/{owner}"),
            message: message.into(),
            title: None,
            cwd: None,
            order: None,
        }
    }
    pub(in crate::app) fn gate(writer: &DraftWriter) -> oneshot::Sender<()> {
        let (send, receive) = oneshot::channel();
        *writer.gate.lock().unwrap() = Some(receive);
        send
    }

    #[gpui::test]
    async fn burst_coalesces_before_encoding_and_duplicate_concurrent_flushes_do_not_rewrite(
        cx: &mut TestAppContext,
    ) {
        let f = Fixture::new();
        let writer = f.writer(cx);
        let mut target = 0;
        for n in 0..1000 {
            target = writer.submit(vec![row("a", &n.to_string()), row("b", "independent 漢🙂")]);
        }
        let (first, second) = futures::join!(writer.flush(target), writer.flush(target));
        assert_eq!(first, Ok(target));
        assert_eq!(second, Ok(target));
        assert_eq!(
            f.read(),
            vec![row("a", "999"), row("b", "independent 漢🙂")]
        );
        assert_eq!(*writer.written.lock().unwrap(), vec![target]);
        assert_eq!(writer.submit(f.read()), target);
        assert_eq!(writer.flush(target).await, Ok(target));
        assert_eq!(*writer.written.lock().unwrap(), vec![target]);
        assert_eq!(writer.flush(target + 1).await, Err(()));
    }

    #[gpui::test]
    async fn delayed_completion_cannot_acknowledge_newer_delete_or_resurrect_it(
        cx: &mut TestAppContext,
    ) {
        let f = Fixture::new();
        let writer = f.writer(cx);
        let first_gate = gate(&writer);
        let first = writer.submit(vec![row("delete", "recoverable"), row("other", "old")]);
        cx.run_until_parked(); // first snapshot captured, actual atomic write held
        let second_gate = gate(&writer);
        let deletion = writer.submit(vec![row("other", "old")]);
        let latest = writer.submit(vec![row("other", "latest edit")]);
        let delete_flush = writer.flush(deletion);
        let quit_flush = writer.flush(latest);
        pin_mut!(delete_flush, quit_flush);
        assert!(poll!(delete_flush.as_mut()).is_pending());
        assert!(poll!(quit_flush.as_mut()).is_pending());
        first_gate.send(()).unwrap();
        cx.run_until_parked(); // old revision saved; latest snapshot now held
        assert_eq!(writer.flush(first).await, Ok(first));
        assert!(poll!(delete_flush.as_mut()).is_pending());
        assert!(poll!(quit_flush.as_mut()).is_pending());
        assert_eq!(
            f.read(),
            vec![row("delete", "recoverable"), row("other", "old")]
        );
        second_gate.send(()).unwrap();
        assert_eq!(delete_flush.await, Ok(latest));
        assert_eq!(quit_flush.await, Ok(latest));
        assert_eq!(f.read(), vec![row("other", "latest edit")]);
        assert_eq!(*writer.written.lock().unwrap(), vec![first, latest]);
    }

    #[gpui::test]
    async fn failures_propagate_without_acknowledgment_and_retry_keeps_latest_snapshot(
        cx: &mut TestAppContext,
    ) {
        let f = Fixture::new();
        let writer = f.writer(cx);
        std::fs::create_dir(f.0.join("drafts.json")).unwrap(); // rename must fail
        let release = gate(&writer);
        let original = writer.submit(vec![row("a", "old capture")]);
        cx.run_until_parked();
        let target = writer.submit(vec![row("a", "keep me"), row("b", "newer edit")]);
        let old_flush = writer.flush(original);
        let new_flush = writer.flush(target);
        pin_mut!(old_flush, new_flush);
        assert!(poll!(old_flush.as_mut()).is_pending());
        assert!(poll!(new_flush.as_mut()).is_pending());
        release.send(()).unwrap();
        let (first, second) = futures::join!(old_flush, new_flush);
        assert_eq!((first, second), (Err(()), Err(())));
        assert_eq!(writer.state.lock().unwrap().persisted, 0);
        assert!(writer.written.lock().unwrap().is_empty());
        std::fs::remove_dir(f.0.join("drafts.json")).unwrap();
        assert_eq!(writer.flush(target).await, Ok(target));
        assert_eq!(f.read(), vec![row("a", "keep me"), row("b", "newer edit")]);
        assert_eq!(*writer.written.lock().unwrap(), vec![target]);
    }

    #[gpui::test]
    async fn canceled_flush_does_not_cancel_owned_save_and_final_flush_waits(
        cx: &mut TestAppContext,
    ) {
        let f = Fixture::new();
        let writer = f.writer(cx);
        let release = gate(&writer);
        let target = writer.submit(vec![row("a", "last edit before close")]);
        cx.run_until_parked();
        assert!(writer.flush(target).now_or_never().is_none()); // caller canceled
        let quitting_writer = writer.clone();
        drop(writer); // window/ordinary owner gone; worker still owns its state
        release.send(()).unwrap();
        assert_eq!(quitting_writer.flush(target).await, Ok(target));
        assert_eq!(f.read(), vec![row("a", "last edit before close")]);
    }
}
