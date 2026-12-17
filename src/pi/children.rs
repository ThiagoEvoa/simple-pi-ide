//! Window-owned child lifecycle. Only the reaper performs OS cleanup.
use super::{
    Arc, AtomicBool, Command, Duration, HashMap, Instant, Mutex, Ordering, Path, PathBuf, PiRun,
    Readiness,
};
use std::process::{Child, ExitStatus};
use std::sync::{Condvar, MutexGuard};

#[derive(Clone, Default)]
pub struct PiChecks(Arc<Shared>);

#[derive(Default)]
struct Shared {
    closed: AtomicBool,
    state: Mutex<CheckState>,
    changed: Condvar,
}

#[derive(Default)]
struct CheckState {
    children: HashMap<u64, Entry>,
    runs: HashMap<u64, Claim>,
    next_id: u64,
    reaper_running: bool,
}

struct Claim {
    cwd: PathBuf,
    released: bool,
}

struct Entry {
    // Registered: Some(child), !cleanup. Queued: Some(child), cleanup.
    // Reaping: None, cleanup; the single reaper owns the handle, not a PID.
    child: Option<Child>,
    cleanup: bool,
    cwd: PathBuf,
    writer: bool,
    completion: Arc<Completion>,
}

#[derive(Default)]
pub(super) struct Completion {
    status: Mutex<Option<ExitStatus>>,
    changed: Condvar,
}

impl Completion {
    pub(super) fn wait(&self) -> ExitStatus {
        let mut status = self.status.lock().unwrap();
        loop {
            if let Some(status) = *status {
                return status;
            }
            status = self.changed.wait(status).unwrap();
        }
    }
}

impl PiChecks {
    pub(super) fn same_window(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    fn state(&self) -> MutexGuard<'_, CheckState> {
        self.0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Spawn and registration are one transaction with `begin_shutdown`. Spawn
    /// failure creates no record. Infallible pipe extraction and registration
    /// finish before returning, so later setup failure has an owning guard.
    // Keep spawn and child registration under the same shutdown-admission lock.
    #[allow(clippy::significant_drop_tightening)]
    pub(super) fn spawn(
        &self,
        command: &mut Command,
        cwd: &Path,
        writer: bool,
    ) -> std::io::Result<(
        PiProcess,
        Option<std::process::ChildStdin>,
        Option<std::process::ChildStdout>,
    )> {
        // Writer claims use canonical effective cwd, including resumed aliases.
        let cwd = cwd.canonicalize()?;
        let mut state = self.state();
        if self.is_closed() {
            return Err(std::io::Error::other("Pi window is closing"));
        }
        let mut child = command.spawn()?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let id = state.next_id;
        state.next_id += 1;
        let completion = Arc::new(Completion::default());
        state.children.insert(
            id,
            Entry {
                child: Some(child),
                cleanup: false,
                cwd,
                writer,
                completion: completion.clone(),
            },
        );
        Ok((
            PiProcess {
                checks: self.clone(),
                id,
                completion,
            },
            stdin,
            stdout,
        ))
    }

    // Keep the writer check and claim insertion atomic with shutdown and competing claims.
    #[allow(clippy::significant_drop_tightening)]
    pub(crate) fn claim_run(
        &self,
        cwd: &Path,
        allow_concurrent: bool,
    ) -> Result<Option<PiRun>, Readiness> {
        if !cwd.is_absolute() {
            return Err(Readiness::WorkingFolderUnavailable);
        }
        let cwd = cwd
            .canonicalize()
            .ok()
            .filter(|path| path.is_dir())
            .ok_or(Readiness::WorkingFolderUnavailable)?;
        let mut state = self.state();
        if self.is_closed() {
            return Err(Readiness::CheckFailed);
        }
        // Cleanup is an uncertain writer, even after its run token dropped.
        if !allow_concurrent
            && (state.runs.values().any(|claim| claim.cwd == cwd)
                || state
                    .children
                    .values()
                    .any(|entry| entry.cleanup && entry.writer && entry.cwd == cwd))
        {
            return Ok(None);
        }
        let id = state.next_id;
        state.next_id += 1;
        state.runs.insert(
            id,
            Claim {
                cwd: cwd.clone(),
                released: false,
            },
        );
        Ok(Some(PiRun {
            checks: self.clone(),
            cwd,
            id,
        }))
    }

    // Release the claim and inspect reaped children under one registry lock.
    #[allow(clippy::significant_drop_tightening)]
    pub(super) fn release_run(&self, id: u64) {
        let mut state = self.state();
        if let Some(claim) = state.runs.get_mut(&id) {
            claim.released = true;
        }
        Self::release_reaped_claims(&mut state);
    }

    fn release_reaped_claims(state: &mut CheckState) {
        let CheckState { runs, children, .. } = state;
        runs.retain(|_, claim| {
            !claim.released
                || children
                    .values()
                    .any(|entry| entry.cleanup && entry.writer && entry.cwd == claim.cwd)
        });
    }

    /// Foreground reads never acquire a registry/child lock.
    pub(crate) fn is_closed(&self) -> bool {
        self.0.closed.load(Ordering::Acquire)
    }

    /// Nonblocking fallback and the first phase of asynchronous Quit. Closing
    /// becomes visible while holding the same short lock as spawn/register.
    // Closing admission, marking children, and starting the reaper share one registry transaction.
    #[allow(clippy::significant_drop_tightening)]
    pub(crate) fn begin_shutdown(&self) {
        let mut state = self.state();
        self.0.closed.store(true, Ordering::Release);
        for entry in state.children.values_mut() {
            entry.cleanup = true;
        }
        self.start_reaper(&mut state);
    }

    /// Background-only barrier. Includes children already owned by the reaper.
    /// A failed OS reap retains ownership and keeps this barrier pending.
    pub(crate) fn shutdown(&self) {
        self.begin_shutdown();
        let mut state = self.state();
        while !state.children.is_empty() {
            state = self
                .0
                .changed
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        // No child can write now, including one whose run token still exists.
        state.runs.clear();
    }

    /// Background deletion also covers a previously failed/closed connection
    /// whose session slot is already empty. It does not close unrelated chats.
    // The condition-variable wait must keep its guard across predicate checks and reacquire it on wake.
    #[allow(clippy::significant_drop_tightening)]
    pub(crate) fn wait_for_cleanup(&self) {
        let mut state = self.state();
        while state.children.values().any(|entry| entry.cleanup) {
            state = self
                .0
                .changed
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    // Marking cleanup and starting the reaper must happen under the same registry lock.
    #[allow(clippy::significant_drop_tightening)]
    fn cleanup(&self, id: u64) {
        let mut state = self.state();
        if let Some(entry) = state.children.get_mut(&id) {
            entry.cleanup = true;
        }
        self.start_reaper(&mut state);
    }

    fn start_reaper(&self, state: &mut CheckState) {
        if state.reaper_running || !state.children.values().any(|entry| entry.cleanup) {
            return;
        }
        let checks = self.clone();
        // At most one worker per window, never per token/child. The worker
        // exits when drained; its Arc retains ownership if the UI disappears.
        match std::thread::Builder::new()
            .name("pi-child-reaper".into())
            .spawn(move || checks.reap())
        {
            Ok(_) => state.reaper_running = true,
            Err(_) => {
                // Keep all handles/claims. A subsequent cleanup/shutdown retries
                // worker creation; never report false completion on OS failure.
                eprintln!("Could not start Pi child cleanup worker");
            }
        }
    }

    // Registry updates, child completion, claim release, and notifications must remain synchronized.
    #[allow(clippy::significant_drop_tightening)]
    fn reap(&self) {
        let mut owned: Vec<(u64, Child, Instant)> = Vec::new();
        loop {
            {
                let mut state = self.state();
                for (&id, entry) in &mut state.children {
                    if entry.cleanup
                        && let Some(child) = entry.child.take()
                    {
                        owned.push((id, child, Instant::now() + Duration::from_secs(1)));
                    }
                }
                if owned.is_empty() {
                    state.reaper_running = false;
                    self.0.changed.notify_all();
                    return;
                }
            }
            let mut index = 0;
            while index < owned.len() {
                let (id, child, deadline) = &mut owned[index];
                // try_wait(Some) actually reaps the owned Child. Already-exited
                // children need no signal. Never signal a bare/recycled PID.
                match child.try_wait() {
                    Ok(Some(status)) => {
                        let mut state = self.state();
                        if let Some(entry) = state.children.remove(id) {
                            *entry.completion.status.lock().unwrap() = Some(status);
                            entry.completion.changed.notify_all();
                        }
                        Self::release_reaped_claims(&mut state);
                        self.0.changed.notify_all();
                        owned.swap_remove(index);
                        continue;
                    }
                    Ok(None) => {
                        if self.is_closed() || Instant::now() >= *deadline {
                            // Failed kill/wait remains owned and is retried.
                            // A successful kill is not completion; only a later
                            // successful try_wait publishes FullyReaped.
                            let _ = child.kill();
                        }
                    }
                    Err(_) => {
                        // A wait error is not proof this PID is still ours
                        // (e.g. ECHILD). Retain ownership/claims and retry wait,
                        // but never signal after an uncertain ownership result.
                    }
                }
                index += 1;
            }
            // No registry or completion guard spans OS polling/kill or sleep.
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

pub(super) struct PiProcess {
    pub(super) checks: PiChecks,
    id: u64,
    completion: Arc<Completion>,
}

impl PiProcess {
    pub(super) fn completion_handle(&self) -> Arc<Completion> {
        self.completion.clone()
    }
    pub(super) fn finish(&self) -> ExitStatus {
        self.checks.cleanup(self.id);
        self.completion.wait()
    }
}

impl Drop for PiProcess {
    fn drop(&mut self) {
        self.checks.cleanup(self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;
    use std::sync::atomic::AtomicU64;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "spi057-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path.canonicalize().unwrap())
        }
        fn command(&self, mode: &str) -> Command {
            let mut command = Command::new("/usr/bin/python3");
            command
                .arg(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/support/spi057_child.py"
                ))
                .arg(&self.0)
                .arg(mode)
                .stdin(Stdio::piped());
            command
        }
        fn signal(&self, name: &str) {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !self.0.join(name).exists() {
                assert!(Instant::now() < deadline, "child did not signal {name}");
                std::thread::yield_now();
            }
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn spi057_normal_eof_and_already_exited_children_have_reaped_exit_evidence() {
        for mode in ["normal", "exited"] {
            let fixture = Fixture::new();
            let checks = PiChecks::default();
            let (process, stdin, _) = checks
                .spawn(&mut fixture.command(mode), &fixture.0, true)
                .unwrap();
            fixture.signal("started");
            drop(stdin);
            assert!(process.finish().success());
            // A second cleanup cannot signal/wait a recycled numeric PID.
            assert!(process.finish().success());
            drop(process);
            checks.shutdown();
            checks.shutdown();
            assert!(checks.state().children.is_empty());
        }
    }

    #[test]
    fn spi057_forced_kill_is_not_complete_until_child_is_reaped() {
        let fixture = Fixture::new();
        let checks = PiChecks::default();
        let (process, stdin, _) = checks
            .spawn(&mut fixture.command("forced"), &fixture.0, true)
            .unwrap();
        fixture.signal("started");
        drop(stdin);
        fixture.signal("eof");
        // No release exists. The real EOF grace expires, then the Child is
        // killed and polled to a reaped status (not a process-name lookup).
        let status = process.finish();
        assert!(!status.success());
        assert!(checks.state().children.is_empty());
        checks.shutdown();
    }

    #[test]
    fn spi057_drop_is_nonblocking_and_retains_cwd_until_controlled_exit() {
        let fixture = Fixture::new();
        let other = Fixture::new();
        let checks = PiChecks::default();
        let run = checks.claim_run(&fixture.0, false).ok().unwrap().unwrap();
        let alias = other.0.join("cwd-alias");
        std::os::unix::fs::symlink(&fixture.0, &alias).unwrap();
        let (process, stdin, _) = checks
            .spawn(&mut fixture.command("slow"), &alias, true)
            .unwrap();
        let completion = process.completion_handle();
        fixture.signal("started");
        drop(stdin);
        fixture.signal("eof");
        let start = Instant::now();
        drop(process);
        drop(run);
        assert!(!checks.is_closed());
        assert!(checks.claim_run(&fixture.0, false).ok().unwrap().is_none());
        assert!(checks.claim_run(&other.0, false).ok().unwrap().is_some());
        assert!(completion.status.lock().unwrap().is_none());
        assert!(start.elapsed() < Duration::from_millis(200));
        std::fs::write(fixture.0.join("release"), "").unwrap();
        assert!(completion.wait().success());
        checks.wait_for_cleanup();
        assert!(checks.claim_run(&fixture.0, false).ok().unwrap().is_some());
        checks.shutdown();
    }

    #[test]
    fn spi057_shutdown_includes_already_reaping_children_and_concurrent_callers() {
        let fixture = Fixture::new();
        let checks = PiChecks::default();
        let (process, stdin, _) = checks
            .spawn(&mut fixture.command("forced"), &fixture.0, true)
            .unwrap();
        let completion = process.completion_handle();
        fixture.signal("started");
        drop(stdin);
        fixture.signal("eof");
        drop(process);
        // Synchronize at ownership transfer, not by guessing a sleep duration.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if checks
                .state()
                .children
                .values()
                .any(|entry| entry.child.is_none())
            {
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        std::thread::scope(|scope| {
            let a = scope.spawn(|| checks.shutdown());
            let b = scope.spawn(|| checks.shutdown());
            a.join().unwrap();
            b.join().unwrap();
        });
        assert!(completion.status.lock().unwrap().is_some());
        assert!(checks.state().children.is_empty());
        assert!(checks.is_closed());
    }

    #[test]
    fn spi057_spawn_shutdown_races_have_no_untracked_child_or_false_completion() {
        for _ in 0..24 {
            let fixture = Fixture::new();
            let checks = PiChecks::default();
            let gate = std::sync::Barrier::new(2);
            std::thread::scope(|scope| {
                let shutdown = scope.spawn(|| {
                    gate.wait();
                    checks.shutdown();
                });
                gate.wait();
                if let Ok((process, stdin, _)) =
                    checks.spawn(&mut fixture.command("normal"), &fixture.0, true)
                {
                    drop(stdin);
                    // Whether spawn won or shutdown won, the actual child must
                    // be waited for; shutdown must include this registration.
                    let _ = process.finish();
                }
                shutdown.join().unwrap();
            });
            assert!(checks.state().children.is_empty());
            assert!(
                checks
                    .spawn(&mut fixture.command("normal"), &fixture.0, true)
                    .is_err()
            );
            assert!(checks.claim_run(&fixture.0, true).is_err());
        }
    }

    #[test]
    fn spi057_spawn_failure_leaves_no_child_or_claim() {
        let fixture = Fixture::new();
        let checks = PiChecks::default();
        assert!(
            checks
                .spawn(
                    &mut Command::new(fixture.0.join("missing")),
                    &fixture.0,
                    true
                )
                .is_err()
        );
        assert!(checks.state().children.is_empty());
        assert!(checks.claim_run(&fixture.0, false).ok().unwrap().is_some());
        checks.shutdown();
    }
}
