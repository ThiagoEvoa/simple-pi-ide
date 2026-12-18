//! One bounded mailbox and one owned drain job. Snapshots are coherent UI
//! captures; encoding and atomic replacement happen only on the background executor.
use crate::local_state::{self, StoredDraft, StoredProject};
use futures::channel::oneshot;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

struct State<T> {
    latest: Arc<Vec<T>>,
    revision: u64,
    persisted: u64,
    running: bool,
    waiters: Vec<(u64, oneshot::Sender<Result<u64, ()>>)>,
}

impl<T> Default for State<T> {
    fn default() -> Self {
        Self {
            latest: Arc::new(Vec::new()),
            revision: 0,
            persisted: 0,
            running: false,
            waiters: Vec::new(),
        }
    }
}

pub(super) type DraftWriter = StateWriter<StoredDraft>;
pub(super) type ProjectWriter = StateWriter<StoredProject>;

pub(super) fn save_drafts(path: &std::path::Path, rows: &[StoredDraft]) -> std::io::Result<()> {
    local_state::encode(rows).and_then(|bytes| local_state::atomic_replace(path, &bytes))
}

pub(super) struct StateWriter<T> {
    path: PathBuf,
    state: Mutex<State<T>>,
    save: fn(&std::path::Path, &[T]) -> std::io::Result<()>,
    executor: gpui::BackgroundExecutor,
    #[cfg(test)]
    gate: Mutex<Option<oneshot::Receiver<()>>>,
    #[cfg(test)]
    written: Mutex<Vec<u64>>,
}

impl<T: PartialEq + Send + Sync + 'static> StateWriter<T> {
    pub(super) fn new(
        path: PathBuf,
        executor: gpui::BackgroundExecutor,
        save: fn(&std::path::Path, &[T]) -> std::io::Result<()>,
    ) -> Arc<Self> {
        Arc::new(Self {
            path,
            save,
            state: Mutex::new(State::default()),
            executor,
            #[cfg(test)]
            gate: Mutex::new(None),
            #[cfg(test)]
            written: Mutex::new(Vec::new()),
        })
    }

    /// Establish the restored baseline without migrating/replacing it on launch.
    pub(super) fn initialize(&self, rows: Vec<T>) {
        self.state.lock().unwrap().latest = Arc::new(rows);
    }

    pub(super) fn revision(&self) -> u64 {
        self.state.lock().unwrap().revision
    }

    pub(super) fn submit(self: &Arc<Self>, rows: Vec<T>) -> u64 {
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
    fn start(self: &Arc<Self>, state: &mut State<T>) {
        if state.running || state.persisted == state.revision {
            return;
        }
        state.running = true;
        let writer = self.clone();
        self.executor
            .spawn(async move { writer.drain().await })
            .detach();
    }

    // The guard protects persisted state, waiter notifications, and the running transition as one transaction.
    #[allow(clippy::significant_drop_tightening)]
    // Preserve quoted and escaped paths in existing write-failure diagnostics.
    #[allow(clippy::unnecessary_debug_formatting)]
    // The future must stay deferred on the background executor; tests also await a gate.
    #[allow(clippy::unused_async, clippy::unused_async_trait_impl)]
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
            let result = (self.save)(&self.path, rows.as_ref());
            let mut state = self.state.lock().unwrap();
            match result {
                Ok(()) => {
                    state.persisted = revision;
                    #[cfg(test)]
                    self.written.lock().unwrap().push(revision);
                }
                Err(error) => {
                    eprintln!("Could not save app state {:?}: {error}", self.path);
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
    // Keep the state lock through waiter registration and writer startup to avoid a lost acknowledgment.
    #[allow(clippy::significant_drop_tightening)]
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
            DraftWriter::new(
                self.0.join("drafts.json"),
                cx.background_executor.clone(),
                save_drafts,
            )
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
    pub(in crate::app) fn gate<T>(writer: &StateWriter<T>) -> oneshot::Sender<()> {
        let (send, receive) = oneshot::channel();
        *writer.gate.lock().unwrap() = Some(receive);
        send
    }

    #[gpui::test]
    async fn burst_coalesces_before_encoding_and_duplicate_concurrent_flushes_do_not_rewrite(
        cx: &TestAppContext,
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
        cx: &TestAppContext,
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
        cx: &TestAppContext,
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
    async fn canceled_flush_does_not_cancel_owned_save_and_final_flush_waits(cx: &TestAppContext) {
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

#[cfg(test)]
mod project_tests {
    use super::*;
    use crate::app::tests::support::DisposableFixture;
    use gpui::TestAppContext;

    // Controlled ENOSPC at the filesystem boundary, without filling a volume
    // or relying on chmod/root behavior. Healthy writes use the real schema,
    // protection check and atomic replacement against disposable disk state.
    fn save_with_disk_full_fixture(
        path: &std::path::Path,
        rows: &[StoredProject],
    ) -> std::io::Result<()> {
        if path.parent().unwrap().join("disk-full").exists() {
            return Err(std::io::Error::from_raw_os_error(libc::ENOSPC));
        }
        local_state::save_projects(path, rows)
    }

    #[gpui::test]
    async fn spi060_failed_project_publish_preserves_acknowledged_baseline_and_retries_latest(
        cx: &TestAppContext,
    ) {
        let fixture = DisposableFixture::create();
        let path = fixture.root().join("projects.json");
        let writer = ProjectWriter::new(
            path.clone(),
            cx.background_executor.clone(),
            save_with_disk_full_fixture,
        );
        let row = |name: &str| StoredProject {
            path: format!("/disposable/{name}"),
            name: name.into(),
        };
        let initial = writer.submit(vec![row("old")]);
        assert_eq!(writer.flush(initial).await, Ok(initial));
        let baseline = std::fs::read(&path).unwrap();
        std::fs::write(fixture.root().join("disk-full"), "").unwrap();
        let release = tests::gate(&writer);
        let failed = writer.submit(vec![]);
        cx.run_until_parked();
        let latest = writer.submit(vec![row("new"), row("order")]);
        let old_flush = writer.flush(failed);
        let latest_flush = writer.flush(latest);
        futures::pin_mut!(old_flush, latest_flush);
        assert!(futures::poll!(old_flush.as_mut()).is_pending());
        assert!(futures::poll!(latest_flush.as_mut()).is_pending());
        release.send(()).unwrap();
        assert_eq!(futures::join!(old_flush, latest_flush), (Err(()), Err(())));
        assert_eq!(std::fs::read(&path).unwrap(), baseline);
        assert_eq!(writer.flush(initial).await, Ok(initial));
        std::fs::remove_file(fixture.root().join("disk-full")).unwrap();
        let (one, two) = futures::join!(writer.flush(latest), writer.flush(latest));
        assert_eq!((one, two), (Ok(latest), Ok(latest)));
        assert_eq!(
            local_state::load_projects(&path).records,
            vec![row("new"), row("order")]
        );
    }
}
