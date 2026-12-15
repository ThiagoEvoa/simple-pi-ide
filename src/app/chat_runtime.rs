//! SPI-053: Private chat-runtime module for per-chat operation ownership.
//!
//! This module introduces a compact state-machine seam that owns the Pi
//! connection lifecycle for migrated operations (copy, statistics, rename and
//! tree listing/navigation). Acquisition and busy-marking are atomic;
//! completion tokens identify the owning chat and generation (not whichever
//! chat is currently selected), and stale/duplicate tokens are rejected.
//!
//! Design comparison: small state-machine module vs. dedicated command-loop actor
//!
//! A dedicated command-loop actor would provide a separate task/message queue
//! for each chat, with asynchronous message passing between the UI thread and
//! background work. This would offer stronger isolation and enable parallel
//! operation processing, but introduces:
//! - Additional complexity in message serialization and task lifecycle
//! - Potential for message ordering issues and race conditions
//! - Larger memory footprint per chat
//! - More intricate error handling and recovery paths
//!
//! The minimal state-machine module is sufficient here because:
//! 1. Operations are mutually exclusive per chat (no parallel operations needed)
//! 2. The UI thread already coordinates all state transitions
//! 3. Background work is bounded and predictable (copy/statistics RPCs)
//! 4. The existing GPUI spawn/update pattern provides clean settlement callbacks
//! 5. No message ordering or distributed state concerns exist
//!
//! The state-machine approach preserves the current architecture while adding
//! the ownership/exclusivity guarantees required by the architecture review.
//! It avoids speculative trait hierarchies and keeps the runtime private to
//! the app module.

use crate::pi::PiSession;

/// The kind of operation that owns the chat runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OperationKind {
    Copy,
    Statistics,
    Rename,
    TreeListing,
    TreeNavigation,
}

impl OperationKind {
    /// Compatibility label retained by the UI for quit/recovery notices.
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Statistics => "statistics",
            Self::Rename => "rename",
            Self::TreeListing => "tree listing",
            Self::TreeNavigation => "tree navigation",
        }
    }
}

/// Stable token identifying a specific operation instance.
///
/// The token identifies the owning chat and generation, not whichever chat
/// is currently selected. This ensures that settlement callbacks apply to
/// the correct chat even if navigation has occurred.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct OperationToken {
    /// The chat ID that owns this operation.
    pub(super) chat_id: u64,
    /// Monotonically increasing generation counter.
    pub(super) generation: u64,
    /// Typed operation identity, retained and checked by the runtime.
    pub(super) kind: OperationKind,
}

/// The state of the chat runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RuntimeState {
    /// No operation is active; the connection is available.
    Idle,
    /// An operation is active; the connection is owned by the runtime.
    Busy,
    /// The connection has been closed (e.g., after a failed copy).
    Closed,
}

/// The chat runtime state machine.
///
/// This module owns the connection take/return lifecycle for migrated
/// operations. It ensures that:
/// - Connection acquisition and busy-marking are atomic
/// - Completion tokens identify the owning chat and generation
/// - Stale/duplicate tokens are rejected
/// - The same operation never has two competing authoritative flags
pub(super) struct ChatRuntime {
    /// Current state of the runtime.
    state: RuntimeState,
    /// The current operation token, if any.
    current_token: Option<OperationToken>,
    /// Monotonically increasing generation counter.
    generation: u64,
}

impl ChatRuntime {
    /// Create a new idle runtime.
    pub(super) fn new() -> Self {
        Self {
            state: RuntimeState::Idle,
            current_token: None,
            generation: 0,
        }
    }

    /// Acquire the slot before marking busy. An unavailable connection leaves
    /// both the slot and runtime unchanged, so a no-session action cannot wedge
    /// the chat. The returned connection is exclusively leased to this token.
    pub(super) fn begin(
        &mut self,
        slot: &mut Option<PiSession>,
        chat_id: u64,
        kind: OperationKind,
    ) -> Option<(OperationToken, PiSession)> {
        if self.state != RuntimeState::Idle {
            return None;
        }
        let session = slot.take()?;
        self.generation += 1;
        let token = OperationToken {
            chat_id,
            generation: self.generation,
            kind,
        };
        self.state = RuntimeState::Busy;
        self.current_token = Some(token);
        Some((token, session))
    }

    /// Only the owning token may return the connection and release busy state.
    /// A failed operation that reaped its connection settles Closed; a read
    /// error that preserves its connection (statistics) settles Idle. A rejected
    /// return stays with the caller so it can reap the child off the UI thread.
    pub(super) fn settle(
        &mut self,
        slot: &mut Option<PiSession>,
        token: OperationToken,
        session: &mut Option<PiSession>,
    ) -> bool {
        if self.current_token != Some(token) {
            return false;
        }
        self.state = if session.is_some() {
            RuntimeState::Idle
        } else {
            RuntimeState::Closed
        };
        *slot = session.take();
        self.current_token = None;
        true
    }

    /// Get the current state of the runtime.
    #[cfg(test)]
    pub(super) fn state(&self) -> RuntimeState {
        self.state
    }

    /// Get the current operation token, if any.
    #[cfg(test)]
    pub(super) fn current_token(&self) -> Option<OperationToken> {
        self.current_token
    }

    /// The active operation is the authoritative source for busy presentation.
    pub(super) fn operation_kind(&self) -> Option<OperationKind> {
        self.current_token.map(|token| token.kind)
    }

    /// Check if the runtime is busy (an operation is active).
    pub(super) fn is_busy(&self) -> bool {
        self.state == RuntimeState::Busy
    }

    /// Check if the runtime is closed (connection must be reaped).
    #[cfg(test)]
    pub(super) fn is_closed(&self) -> bool {
        self.state == RuntimeState::Closed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pi::{PiChecks, PiLaunch};
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    // Only the external Pi executable is substituted. Runtime tests acquire and
    // return real PiSession values through the same slot API as production.
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            use std::os::unix::fs::PermissionsExt;
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "spi053-runtime-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            let pi = path.join("pi");
            std::fs::write(&pi, include_str!("../../tests/support/spi045_rpc.py")).unwrap();
            std::fs::set_permissions(pi, std::fs::Permissions::from_mode(0o755)).unwrap();
            Self(path.canonicalize().unwrap())
        }
        fn session(&self) -> Option<PiSession> {
            let checks = PiChecks::default();
            let run = checks
                .claim_run(&self.0, false)
                .unwrap_or_else(|_| panic!("claim run"))
                .unwrap();
            let launch = PiLaunch::isolated(vec![
                ("PATH".into(), self.0.as_os_str().to_owned()),
                (
                    "PI_CODING_AGENT_DIR".into(),
                    self.0.join("agent").into_os_string(),
                ),
                ("HOME".into(), self.0.as_os_str().to_owned()),
            ]);
            Some(
                launch
                    .prepare(&run, None, None, None)
                    .unwrap_or_else(|_| panic!("prepare fixture Pi")),
            )
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn test_new_runtime_is_idle() {
        let runtime = ChatRuntime::new();
        assert_eq!(runtime.state(), RuntimeState::Idle);
        assert!(runtime.current_token().is_none());
        assert!(!runtime.is_busy());
        assert!(!runtime.is_closed());
    }

    #[test]
    fn no_connection_leaves_runtime_idle_and_generation_unchanged() {
        let mut runtime = ChatRuntime::new();
        let mut slot = None;
        for kind in [
            OperationKind::Copy,
            OperationKind::Statistics,
            OperationKind::Rename,
            OperationKind::TreeListing,
            OperationKind::TreeNavigation,
        ] {
            assert!(runtime.begin(&mut slot, 1, kind).is_none());
            assert_eq!(runtime.state(), RuntimeState::Idle);
            assert_eq!(runtime.generation, 0);
            assert!(runtime.current_token().is_none());
        }
    }

    #[test]
    fn test_begin_returns_token_when_idle() {
        let fixture = Fixture::new();
        let mut slot = fixture.session();
        let mut runtime = ChatRuntime::new();
        let (token, _session) = runtime.begin(&mut slot, 1, OperationKind::Copy).unwrap();
        assert!(slot.is_none());
        assert_eq!(token.chat_id, 1);
        assert_eq!(token.generation, 1);
        assert_eq!(runtime.state(), RuntimeState::Busy);
        assert!(runtime.is_busy());
    }

    #[test]
    fn test_begin_returns_none_when_busy() {
        let fixture = Fixture::new();
        let mut slot = fixture.session();
        let mut runtime = ChatRuntime::new();
        let (token, _session) = runtime.begin(&mut slot, 1, OperationKind::Copy).unwrap();
        // Even an accidentally populated slot cannot bypass the active lease.
        slot = fixture.session();
        assert!(
            runtime
                .begin(&mut slot, 1, OperationKind::Statistics)
                .is_none()
        );
        assert!(slot.is_some());
        assert_eq!(runtime.current_token(), Some(token));
    }

    #[test]
    fn operation_kind_is_retained_and_checked_during_settlement() {
        let fixture = Fixture::new();
        let mut slot = fixture.session();
        let mut runtime = ChatRuntime::new();
        for (kind, label, other_kind) in [
            (OperationKind::Copy, "copy", OperationKind::Statistics),
            (OperationKind::Statistics, "statistics", OperationKind::Copy),
            (OperationKind::Rename, "rename", OperationKind::Copy),
            (
                OperationKind::TreeListing,
                "tree listing",
                OperationKind::TreeNavigation,
            ),
            (
                OperationKind::TreeNavigation,
                "tree navigation",
                OperationKind::TreeListing,
            ),
        ] {
            let (token, session) = runtime.begin(&mut slot, 1, kind).unwrap();
            assert_eq!(token.kind, kind);
            assert_eq!(runtime.operation_kind(), Some(kind));
            assert_eq!(token.kind.label(), label);
            let mut returned = Some(session);
            let wrong_kind = OperationToken {
                kind: other_kind,
                ..token
            };
            assert!(!runtime.settle(&mut slot, wrong_kind, &mut returned));
            assert!(returned.is_some());
            assert!(slot.is_none());
            assert!(runtime.is_busy());
            assert!(runtime.settle(&mut slot, token, &mut returned));
            assert!(slot.as_mut().unwrap().session_info().is_ok());
        }
    }

    #[test]
    fn test_settle_accepts_matching_token() {
        let fixture = Fixture::new();
        let mut slot = fixture.session();
        let mut runtime = ChatRuntime::new();
        let (token, session) = runtime.begin(&mut slot, 1, OperationKind::Copy).unwrap();
        assert!(runtime.settle(&mut slot, token, &mut Some(session)));
        assert!(slot.is_some());
        assert_eq!(runtime.state(), RuntimeState::Idle);
        assert!(runtime.current_token().is_none());
        // The returned connection remains usable, not just present.
        assert!(slot.as_mut().unwrap().session_info().is_ok());
    }

    #[test]
    fn test_settle_rejects_stale_token() {
        let fixture = Fixture::new();
        let mut slot = fixture.session();
        let mut runtime = ChatRuntime::new();
        let (token1, session) = runtime.begin(&mut slot, 1, OperationKind::Copy).unwrap();
        assert!(runtime.settle(&mut slot, token1, &mut Some(session)));
        let (token2, session) = runtime
            .begin(&mut slot, 1, OperationKind::Statistics)
            .unwrap();
        assert!(!runtime.settle(&mut slot, token1, &mut None));
        assert!(runtime.is_busy());
        assert_eq!(runtime.current_token(), Some(token2));
        assert!(slot.is_none());
        assert!(runtime.settle(&mut slot, token2, &mut Some(session)));
    }

    #[test]
    fn test_settle_rejects_duplicate_token() {
        let fixture = Fixture::new();
        let mut slot = fixture.session();
        let mut runtime = ChatRuntime::new();
        let (token, session) = runtime.begin(&mut slot, 1, OperationKind::Copy).unwrap();
        assert!(runtime.settle(&mut slot, token, &mut Some(session)));
        assert!(!runtime.settle(&mut slot, token, &mut None));
        assert!(slot.as_mut().unwrap().session_info().is_ok());
        assert_eq!(runtime.state(), RuntimeState::Idle);
    }

    #[test]
    fn test_settle_failure_marks_closed() {
        let fixture = Fixture::new();
        let mut slot = fixture.session();
        let mut runtime = ChatRuntime::new();
        let (token, session) = runtime.begin(&mut slot, 1, OperationKind::Copy).unwrap();
        drop(session);
        assert!(runtime.settle(&mut slot, token, &mut None));
        assert!(runtime.is_closed());
        assert!(!runtime.is_busy());
        // Closed is enforced even if someone supplies another connection.
        slot = fixture.session();
        assert!(runtime.begin(&mut slot, 1, OperationKind::Copy).is_none());
        assert!(slot.is_some());
    }

    #[test]
    fn test_generation_increments_monotonically() {
        let fixture = Fixture::new();
        let mut slot = fixture.session();
        let mut runtime = ChatRuntime::new();
        for generation in 1..=3 {
            let (token, session) = runtime.begin(&mut slot, 1, OperationKind::Copy).unwrap();
            assert_eq!(token.generation, generation);
            assert!(runtime.settle(&mut slot, token, &mut Some(session)));
        }
    }

    #[test]
    fn test_delayed_completion_after_chat_switch() {
        let fixture = Fixture::new();
        let (mut slot1, mut slot2) = (fixture.session(), fixture.session());
        let (mut runtime1, mut runtime2) = (ChatRuntime::new(), ChatRuntime::new());
        let (token1, session1) = runtime1.begin(&mut slot1, 1, OperationKind::Copy).unwrap();
        let (token2, session2) = runtime2.begin(&mut slot2, 2, OperationKind::Copy).unwrap();
        assert!(!runtime2.settle(&mut slot2, token1, &mut None));
        assert!(runtime1.settle(&mut slot1, token1, &mut Some(session1)));
        assert!(!runtime1.is_busy());
        assert!(runtime2.is_busy());
        assert!(slot1.is_some());
        assert!(slot2.is_none());
        assert!(runtime2.settle(&mut slot2, token2, &mut Some(session2)));
    }

    #[test]
    fn test_dialog_dismissal_while_pending_does_not_affect_runtime() {
        let fixture = Fixture::new();
        let mut slot = fixture.session();
        let mut runtime = ChatRuntime::new();
        let (token, session) = runtime
            .begin(&mut slot, 1, OperationKind::Statistics)
            .unwrap();
        // Dismissal is UI-only; it cannot return the leased connection.
        assert!(runtime.is_busy());
        assert!(slot.is_none());
        assert!(runtime.settle(&mut slot, token, &mut Some(session)));
        assert!(!runtime.is_busy());
        assert!(slot.is_some());
    }

    #[test]
    fn test_rejected_stale_tokens_do_not_affect_newer_operation() {
        let fixture = Fixture::new();
        let mut slot = fixture.session();
        let mut runtime = ChatRuntime::new();
        let (copy, session) = runtime.begin(&mut slot, 1, OperationKind::Copy).unwrap();
        assert!(runtime.settle(&mut slot, copy, &mut Some(session)));
        let (stats, session) = runtime
            .begin(&mut slot, 1, OperationKind::Statistics)
            .unwrap();
        // An obsolete returned connection must not overwrite the newer lease.
        let mut obsolete_session = fixture.session();
        assert!(!runtime.settle(&mut slot, copy, &mut obsolete_session));
        assert!(obsolete_session.is_some());
        assert!(runtime.is_busy());
        assert!(slot.is_none());
        assert_eq!(runtime.current_token(), Some(stats));
        assert!(runtime.settle(&mut slot, stats, &mut Some(session)));
        assert!(slot.as_mut().unwrap().session_info().is_ok());
    }
}
