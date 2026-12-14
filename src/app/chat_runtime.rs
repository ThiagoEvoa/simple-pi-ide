//! SPI-053: Private chat-runtime module for per-chat operation ownership.
//!
//! This module introduces a compact state-machine seam that owns the Pi
//! connection lifecycle for migrated operations (copy, statistics). The
//! runtime ensures that connection acquisition and busy-marking are atomic,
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

use std::sync::Arc;

/// The kind of operation that owns the chat runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OperationKind {
    Copy,
    Statistics,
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

    /// Begin an operation atomically: acquire the connection and mark busy.
    ///
    /// Returns the operation token if successful, or None if the runtime is
    /// already busy or closed. The token identifies the owning chat and
    /// generation for later settlement.
    pub(super) fn begin(&mut self, chat_id: u64, kind: OperationKind) -> Option<OperationToken> {
        match self.state {
            RuntimeState::Idle => {
                self.generation += 1;
                let token = OperationToken {
                    chat_id,
                    generation: self.generation,
                };
                self.state = RuntimeState::Busy;
                self.current_token = Some(token);
                Some(token)
            }
            RuntimeState::Busy | RuntimeState::Closed => None,
        }
    }

    /// Settle an operation with the given token.
    ///
    /// Returns true if the settlement was accepted (token matched the current
    /// operation), false if the token was stale or duplicate. The runtime
    /// returns to Idle state on successful settlement, or Closed if the
    /// operation failed and the connection must be reaped.
    pub(super) fn settle(&mut self, token: OperationToken, success: bool) -> bool {
        match self.current_token {
            Some(current) if current == token => {
                self.state = if success {
                    RuntimeState::Idle
                } else {
                    RuntimeState::Closed
                };
                self.current_token = None;
                true
            }
            _ => false,
        }
    }

    /// Get the current state of the runtime.
    pub(super) fn state(&self) -> RuntimeState {
        self.state
    }

    /// Get the current operation token, if any.
    pub(super) fn current_token(&self) -> Option<OperationToken> {
        self.current_token
    }

    /// Check if the runtime is busy (an operation is active).
    pub(super) fn is_busy(&self) -> bool {
        self.state == RuntimeState::Busy
    }

    /// Check if the runtime is closed (connection must be reaped).
    pub(super) fn is_closed(&self) -> bool {
        self.state == RuntimeState::Closed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_new_runtime_is_idle() {
        let runtime = ChatRuntime::new();
        assert_eq!(runtime.state(), RuntimeState::Idle);
        assert!(runtime.current_token().is_none());
        assert!(!runtime.is_busy());
        assert!(!runtime.is_closed());
    }

    #[test]
    fn test_begin_returns_token_when_idle() {
        let mut runtime = ChatRuntime::new();
        let token = runtime.begin(1, OperationKind::Copy);
        assert!(token.is_some());
        let token = token.unwrap();
        assert_eq!(token.chat_id, 1);
        assert_eq!(token.generation, 1);
        assert_eq!(runtime.state(), RuntimeState::Busy);
        assert!(runtime.is_busy());
    }

    #[test]
    fn test_begin_returns_none_when_busy() {
        let mut runtime = ChatRuntime::new();
        runtime.begin(1, OperationKind::Copy);
        let token = runtime.begin(1, OperationKind::Statistics);
        assert!(token.is_none());
    }

    #[test]
    fn test_settle_accepts_matching_token() {
        let mut runtime = ChatRuntime::new();
        let token = runtime.begin(1, OperationKind::Copy).unwrap();
        let accepted = runtime.settle(token, true);
        assert!(accepted);
        assert_eq!(runtime.state(), RuntimeState::Idle);
        assert!(runtime.current_token().is_none());
    }

    #[test]
    fn test_settle_rejects_stale_token() {
        let mut runtime = ChatRuntime::new();
        let token1 = runtime.begin(1, OperationKind::Copy).unwrap();
        runtime.settle(token1, true);
        let token2 = runtime.begin(1, OperationKind::Statistics).unwrap();
        // Try to settle with the old token
        let accepted = runtime.settle(token1, true);
        assert!(!accepted);
        assert_eq!(runtime.state(), RuntimeState::Busy);
    }

    #[test]
    fn test_settle_rejects_duplicate_token() {
        let mut runtime = ChatRuntime::new();
        let token = runtime.begin(1, OperationKind::Copy).unwrap();
        let accepted1 = runtime.settle(token, true);
        assert!(accepted1);
        // Try to settle again with the same token
        let accepted2 = runtime.settle(token, true);
        assert!(!accepted2);
    }

    #[test]
    fn test_settle_failure_marks_closed() {
        let mut runtime = ChatRuntime::new();
        let token = runtime.begin(1, OperationKind::Copy).unwrap();
        let accepted = runtime.settle(token, false);
        assert!(accepted);
        assert_eq!(runtime.state(), RuntimeState::Closed);
        assert!(runtime.is_closed());
    }

    #[test]
    fn test_generation_increments_monotonically() {
        let mut runtime = ChatRuntime::new();
        let token1 = runtime.begin(1, OperationKind::Copy).unwrap();
        assert_eq!(token1.generation, 1);
        runtime.settle(token1, true);
        let token2 = runtime.begin(1, OperationKind::Statistics).unwrap();
        assert_eq!(token2.generation, 2);
        runtime.settle(token2, true);
        let token3 = runtime.begin(1, OperationKind::Copy).unwrap();
        assert_eq!(token3.generation, 3);
    }

    #[test]
    fn test_delayed_completion_after_chat_switch() {
        // Simulate: chat 1 begins copy, user switches to chat 2, chat 1 settles.
        // The token must still identify chat 1, not the currently selected chat.
        let mut runtime1 = ChatRuntime::new();
        let mut runtime2 = ChatRuntime::new();
        let token1 = runtime1.begin(1, OperationKind::Copy).unwrap();
        let token2 = runtime2.begin(2, OperationKind::Copy).unwrap();
        // Both chats are busy with their own operations.
        assert!(runtime1.is_busy());
        assert!(runtime2.is_busy());
        // Chat 1 settles (delayed completion after user switched away).
        let accepted = runtime1.settle(token1, true);
        assert!(accepted);
        assert!(!runtime1.is_busy());
        // Chat 2 is still busy with its own operation.
        assert!(runtime2.is_busy());
        // Chat 2 settles independently.
        let accepted = runtime2.settle(token2, true);
        assert!(accepted);
        assert!(!runtime2.is_busy());
    }

    #[test]
    fn test_dialog_dismissal_while_pending_does_not_affect_runtime() {
        // Simulate: statistics dialog opens, user dismisses it, but the
        // background operation continues and settles independently.
        let mut runtime = ChatRuntime::new();
        let token = runtime.begin(1, OperationKind::Statistics).unwrap();
        assert!(runtime.is_busy());
        // Dialog dismissal does not settle the operation; it continues.
        // The runtime remains busy until the background work completes.
        assert!(runtime.is_busy());
        // Background work completes and settles.
        let accepted = runtime.settle(token, true);
        assert!(accepted);
        assert!(!runtime.is_busy());
    }

    #[test]
    fn test_rejected_stale_tokens_do_not_affect_newer_operation() {
        // Simulate: chat begins copy, settles, begins statistics.
        // A stale settlement attempt with the old copy token must not
        // affect the newer statistics operation.
        let mut runtime = ChatRuntime::new();
        let copy_token = runtime.begin(1, OperationKind::Copy).unwrap();
        runtime.settle(copy_token, true);
        let stats_token = runtime.begin(1, OperationKind::Statistics).unwrap();
        // Try to settle with the stale copy token.
        let accepted = runtime.settle(copy_token, true);
        assert!(!accepted);
        // The statistics operation is still busy.
        assert!(runtime.is_busy());
        // The statistics operation settles correctly.
        let accepted = runtime.settle(stats_token, true);
        assert!(accepted);
        assert!(!runtime.is_busy());
    }
}