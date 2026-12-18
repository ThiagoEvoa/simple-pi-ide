//! `chat_send` capability scenarios — SPI-063 module split of tests/behavior.rs.
//!
//! Test names keep their pre-split names; the module path is added
//! by the entry point's `mod` declaration.

use crate::shared::assert_composer_text_and_caret;
use crate::shared::click_send_and_assert;
use crate::shared::click_sidebar_item;
use crate::shared::dirty_git_fixture;
use crate::shared::effective_path;
use crate::shared::fixture_git;
use crate::shared::install_chat_pi;
use crate::shared::install_inspecting_pi;
use crate::shared::isolated_pi_environment;
use crate::shared::open_readiness_composer;
use crate::shared::read_a11y_texts;
use crate::shared::settle_for_a11y;
use crate::support::DisposableFixture;
use gpui::{TestAppContext, VisualTestContext};
use simple_pi_ide::app;
use simple_pi_ide::pi as app_pi;

#[gpui::test]
async fn spi015_send_runs_in_selected_shared_folder_and_renders_ordered_turns(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    assert!(fixture.is_isolated_from_personal_state());
    assert!(!fixture.project_dir().join(".git").exists());
    install_chat_pi(&fixture, "success");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let visible = read_a11y_texts(cx, *window);
    let cwd = fixture.project_dir().canonicalize().unwrap();
    let answer = format!(
        "Turn 1: Keep this retry draft | disposable SPI-008 fixture; safe to delete | cwd={}",
        cwd.display()
    );
    assert!(
        visible.iter().any(|text| text == &answer),
        "assistant response missing: {visible:?}"
    );
    assert!(
        visible
            .iter()
            .any(|text| text == "Shared · isolation unavailable"),
        "shared state: {visible:?}"
    );
    assert!(
        visible
            .iter()
            .any(|text| text == &format!("Effective working path: {}", cwd.display()))
    );
    let user = visible
        .iter()
        .position(|text| text == "Keep this retry draft")
        .unwrap();
    let assistant = visible.iter().position(|text| text == &answer).unwrap();
    let settled = visible
        .iter()
        .position(|text| text == "Settled reply")
        .unwrap();
    assert!(
        user < assistant && assistant < settled,
        "transcript order: {visible:?}"
    );
    assert!(!visible.iter().any(|text| text == "DO NOT DUPLICATE"));
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Second prompt");
    settle_for_a11y(cx, &mut vctx);
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let visible = read_a11y_texts(cx, *window);
    assert!(
        visible
            .iter()
            .any(|text| text.starts_with("Turn 2: Second prompt |")),
        "same Pi conversation: {visible:?}"
    );
    // A retained child must not continue in an old inode after the chosen
    // path is replaced, even though the path still exists and Send is enabled.
    std::fs::rename(fixture.project_dir(), fixture.root().join("moved-original")).unwrap();
    std::fs::create_dir(fixture.project_dir()).unwrap();
    std::fs::write(
        fixture.project_dir().join("MARKER.txt"),
        "replacement folder",
    )
    .unwrap();
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Do not send into stale cwd");
    settle_for_a11y(cx, &mut vctx);
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let visible = read_a11y_texts(cx, *window);
    assert!(
        visible
            .iter()
            .any(|text| text.starts_with("The working folder moved or changed.")),
        "cwd identity: {visible:?}"
    );
    assert!(
        !visible.iter().any(|text| text.starts_with("Turn 3:")),
        "must not run in moved or replacement folder"
    );
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Do not send into stale cwd", 26);
    assert!(!fixture.root().join("pi-agent/sessions").exists());
}

/// Real Pi 1.9.0, real built-in filesystem tool, controlled model endpoint.
/// No personal Pi home/auth/settings, inherited keys, or remote provider used.
#[gpui::test]
// SPI-064: probe-dependent actual-Pi check; compiles with the dev-probes
// feature only (default production builds exclude the probe modules).
#[cfg(feature = "dev-probes")]
#[ignore = "requires actual locally installed Pi; isolated loopback provider, no credentials"]
async fn spi015_actual_pi_reads_fixture_only_in_selected_directory(cx: &mut TestAppContext) {
    use std::io::BufRead;
    struct Provider(std::process::Child);
    impl Drop for Provider {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let fixture = DisposableFixture::create();
    assert!(fixture.is_isolated_from_personal_state());
    let unique = fixture.root().file_name().unwrap().to_string_lossy();
    let filename = format!("spi015-selected-only-{unique}.txt");
    let secret_fixture = format!("SPI015-HARMLESS-READ-{unique}");
    std::fs::write(fixture.project_dir().join(&filename), &secret_fixture).unwrap();
    assert!(!std::env::current_dir().unwrap().join(&filename).exists());
    assert!(!fixture.project_dir().join(".git").exists());
    let mut provider = Provider(
        std::process::Command::new("/usr/bin/python3")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/support/spi015_provider.py"
            ))
            .arg(&filename)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let mut port = String::new();
    std::io::BufReader::new(provider.0.stdout.take().unwrap())
        .read_line(&mut port)
        .unwrap();
    let port: u16 = port.trim().parse().unwrap();
    let pi = simple_pi_ide::pi_probe::discover_pi().expect("actual Pi installed on PATH");
    let version = std::process::Command::new(&pi)
        .arg("--version")
        .output()
        .unwrap();
    assert!(version.status.success());
    let actual_bin = fixture.root().join("actual-bin");
    std::fs::create_dir_all(&actual_bin).unwrap();
    std::os::unix::fs::symlink(&pi, actual_bin.join("pi")).unwrap();
    let path = std::env::join_paths([
        actual_bin,
        "/opt/homebrew/bin".into(),
        "/usr/bin".into(),
        "/bin".into(),
    ])
    .unwrap();
    let launch = isolated_pi_environment(&fixture, path);
    std::fs::write(fixture.root().join("pi-agent/settings.json"),
        r#"{"defaultProvider":"spi015-local","defaultModel":"fixture-reader","defaultProjectTrust":"ask"}"#).unwrap();
    std::fs::write(fixture.root().join("pi-agent/auth.json"), "{}").unwrap();
    std::fs::write(fixture.root().join("pi-agent/models.json"), serde_json::json!({"providers":{
        "spi015-local": {"baseUrl":format!("http://127.0.0.1:{port}/v1"),"api":"openai-completions",
        "apiKey":"fixture-not-a-secret","models":[{"id":"fixture-reader","reasoning":false,
        "input":["text"],"contextWindow":32768,"maxTokens":1024,
        "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0}}]}
    }}).to_string()).unwrap();
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_keystrokes("cmd-a backspace");
    let prompt = format!(
        "Read {filename} from the current working folder using the read tool and report its contents. Do not modify files."
    );
    vctx.simulate_input(&prompt);
    settle_for_a11y(cx, &mut vctx);
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let visible = read_a11y_texts(cx, *window);
    let reply = visible
        .iter()
        .find(|text| text.starts_with("Actual Pi read result:") && text.contains(&secret_fixture));
    assert!(
        reply.is_some(),
        "real Pi must return the fixture through its built-in read tool: {visible:?}"
    );
    let cwd = fixture.project_dir().canonicalize().unwrap();
    assert!(
        visible
            .iter()
            .any(|text| text == &format!("Effective working path: {}", cwd.display()))
    );
    assert!(
        visible
            .iter()
            .any(|text| text == "Shared · isolation unavailable")
    );
    assert!(
        visible.iter().position(|text| text == &prompt).unwrap()
            < visible.iter().position(|text| Some(text) == reply).unwrap()
    );
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    assert_eq!(
        std::fs::read_to_string(fixture.project_dir().join(&filename)).unwrap(),
        secret_fixture
    );
    assert!(!fixture.root().join("pi-agent/trust.json").exists());
    assert!(!fixture.root().join("pi-agent/sessions").exists());
    assert_eq!(
        std::fs::read_to_string(fixture.root().join("pi-agent/auth.json")).unwrap(),
        "{}"
    );
    eprintln!(
        "SPI015 actual Pi {} at {}; selected cwd={}; response={}; loopback model endpoint (not a remote model)",
        String::from_utf8_lossy(&version.stdout).trim(),
        pi.display(),
        cwd.display(),
        reply.unwrap()
    );
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi015_rejected_prompt_and_provider_failure_keep_safe_retry_context(
    cx: &mut TestAppContext,
) {
    for (outcome, expected) in [
        ("reject", "Pi did not accept the prompt."),
        ("provider-error", "Pi could not complete the response."),
        ("exit", "Pi stopped or returned an invalid response."),
    ] {
        let fixture = DisposableFixture::create();
        install_chat_pi(&fixture, outcome);
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let visible = read_a11y_texts(cx, *window);
        assert!(
            visible.iter().any(|text| text.starts_with(expected)),
            "safe failure status: {visible:?}"
        );
        assert!(
            !visible
                .iter()
                .any(|text| text.contains("synthetic-secret-SPI015")),
            "raw errors must not be surfaced: {visible:?}"
        );
        assert!(
            visible.iter().any(|text| text == "Keep this retry draft"),
            "prompt must remain inspectable: {visible:?}"
        );
        let expected_draft = if outcome == "reject" {
            "Keep this retry draft"
        } else {
            ""
        };
        assert_composer_text_and_caret(
            cx,
            &mut vctx,
            &window,
            expected_draft,
            expected_draft.len(),
        );
        // Retrying a rejection is permitted without silently consuming it.
        if outcome == "reject" {
            let send = vctx.debug_bounds("send-message").unwrap();
            vctx.simulate_click(send.center(), gpui::Modifiers::none());
            settle_for_a11y(cx, &mut vctx);
            assert_composer_text_and_caret(
                cx,
                &mut vctx,
                &window,
                expected_draft,
                expected_draft.len(),
            );
        }
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
async fn spi015_restored_relative_path_is_unavailable_not_app_cwd(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let state = fixture.root().join("state");
    std::fs::create_dir_all(&state).unwrap();
    // '.' exists, but using it would silently run in the application's cwd.
    std::fs::write(
        state.join("projects.json"),
        r#"[{"path":".","name":"Relative saved project"}]"#,
    )
    .unwrap();
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let task = cx.update(|cx| app::open_main_window_with_pi(&state, launch, cx));
    let window = task.await.unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle_for_a11y(cx, &mut vctx);
    click_sidebar_item(cx, &mut vctx, "project-entry-0");
    settle_for_a11y(cx, &mut vctx);
    let visible = read_a11y_texts(cx, *window);
    assert!(visible.iter().any(|text| text == "Project unavailable"));
    assert!(vctx.debug_bounds("chat-composer").is_none());
    assert!(vctx.debug_bounds("send-message").is_none());
}

// This exact inspection is executed in the subprocess cwd, not in the test or
// model endpoint. A relative write proves which filesystem Pi can change.
const SPI016_INSPECT: &str = include_str!("../support/spi016_inspect.py");

fn install_worktree_pi(fixture: &DisposableFixture) {
    install_inspecting_pi(fixture, SPI016_INSPECT);
}

fn send_worktree_prompt(
    cx: &mut TestAppContext,
    window: &gpui::WindowHandle<app::RootView>,
    vctx: &mut VisualTestContext,
    prompt: &str,
) -> serde_json::Value {
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_keystrokes("cmd-a backspace");
    vctx.simulate_input(prompt);
    settle_for_a11y(cx, vctx);
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, vctx);
    let texts = read_a11y_texts(cx, **window);
    let snapshot = texts
        .iter()
        .rev()
        .find_map(|text| text.trim().strip_prefix("SPI016 snapshot: "))
        .unwrap_or_else(|| panic!("expected observable Pi filesystem reply: {texts:?}"));
    let snapshot: serde_json::Value = serde_json::from_str(snapshot).unwrap();
    assert_composer_text_and_caret(cx, vctx, window, "", 0);
    snapshot
}

async fn worktree_chat_scenario(
    cx: &mut TestAppContext,
    fixture: &DisposableFixture,
    launch: app_pi::PiLaunch,
    head: &str,
) {
    let original = fixture.project_dir().canonicalize().unwrap();
    let original_status = fixture_git(fixture, &["status", "--porcelain", "--ignored"]);
    let original_index = std::fs::read(original.join(".git/index")).unwrap();
    let (window, mut vctx) = open_readiness_composer(cx, fixture, launch).await;
    let a = effective_path(cx, &window);
    assert_ne!(a, original);
    let new_chat = vctx.debug_bounds("new-chat-project-0").unwrap();
    vctx.simulate_click(new_chat.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let b = effective_path(cx, &window);
    assert_ne!(b, a);
    assert_ne!(b, original);
    for path in [&a, &b] {
        assert!(
            path.starts_with(fixture.root().canonicalize().unwrap()),
            "fixture-only worktrees"
        );
        assert_eq!(
            std::fs::read_to_string(path.join("committed.txt")).unwrap(),
            "committed content"
        );
    }
    // Move the original HEAD after chat creation without changing its dirty
    // index/worktree. Later Sends must still use the captured creation commit.
    let new_head = fixture_git(
        fixture,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit-tree",
            &format!("{head}^{{tree}}"),
            "-p",
            head,
            "-m",
            "Later commit",
        ],
    );
    fixture_git(fixture, &["update-ref", "HEAD", &new_head, head]);
    assert_ne!(&new_head, head);
    let first_b = send_worktree_prompt(cx, &window, &mut vctx, "inspect B");
    click_sidebar_item(cx, &mut vctx, "unsent-chat-0");
    assert_eq!(effective_path(cx, &window), a);
    let first_a = send_worktree_prompt(cx, &window, &mut vctx, "inspect A");
    for (snapshot, path) in [(&first_a, &a), (&first_b, &b)] {
        assert_eq!(snapshot["cwd"], path.display().to_string());
        assert_eq!(snapshot["head"], head);
        assert_eq!(snapshot["committed.txt"], "committed content");
        assert_eq!(snapshot["staged-tracked.txt"], "committed staged baseline");
        assert_eq!(snapshot["removed.txt"], "committed removed baseline");
        for name in ["staged-only.txt", "untracked-only.txt", "ignored-only.txt"] {
            assert!(
                snapshot[name].is_null(),
                "dirty-only {name} leaked: {snapshot}"
            );
        }
    }
    let edited = send_worktree_prompt(cx, &window, &mut vctx, "mutate A");
    assert_eq!(edited["committed.txt"], "chat A edit");
    assert_eq!(edited["cwd"], first_a["cwd"]);
    click_sidebar_item(cx, &mut vctx, "unsent-chat-1");
    let unchanged_b = send_worktree_prompt(cx, &window, &mut vctx, "inspect B again");
    assert_eq!(unchanged_b, first_b);
    click_sidebar_item(cx, &mut vctx, "unsent-chat-0");
    let again_a = send_worktree_prompt(cx, &window, &mut vctx, "inspect A again");
    assert_eq!(again_a, edited);
    assert_eq!(
        std::fs::read_to_string(original.join("committed.txt")).unwrap(),
        "UNSTAGED DIRTY"
    );
    assert_eq!(
        fixture_git(fixture, &["status", "--porcelain", "--ignored"]),
        original_status
    );
    assert_eq!(
        std::fs::read(original.join(".git/index")).unwrap(),
        original_index
    );
    // Metadata survives the window; closing/removing project never deletes edits.
    let records: Vec<serde_json::Value> = std::fs::read_dir(fixture.root().join("state/worktrees"))
        .unwrap()
        .map(|entry| {
            serde_json::from_str(
                &std::fs::read_to_string(entry.unwrap().path().join("context.json")).unwrap(),
            )
            .unwrap()
        })
        .collect();
    assert_eq!(records.len(), 2);
    for path in [&a, &b] {
        assert!(records.iter().any(|record| record["effective_path"]
            == path.display().to_string()
            && record["project_path"] == original.display().to_string()
            && record["state"] == "Isolated"
            && record["commit"] == head));
    }
    window
        .update(cx, |root, _, cx| root.remove_project(&original, cx))
        .unwrap();
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(a.join("committed.txt")).unwrap(),
        "chat A edit"
    );
    assert_eq!(
        std::fs::read_to_string(b.join("committed.txt")).unwrap(),
        "committed content"
    );
    eprintln!(
        "SPI016 observable isolation: A={first_a}; B={first_b}; A edited/reused={again_a}; B unchanged={unchanged_b}; original dirty/index preserved; durable records={records:?}"
    );
}

#[gpui::test]
async fn spi016_new_chats_isolate_committed_head_and_reuse_worktrees(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let head = dirty_git_fixture(&fixture);
    install_worktree_pi(&fixture);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    worktree_chat_scenario(cx, &fixture, launch, &head).await;
}

#[gpui::test]
async fn spi016_creation_failure_blocks_send_without_fallback_and_keeps_draft(
    cx: &mut TestAppContext,
) {
    {
        let fixture = DisposableFixture::create();
        dirty_git_fixture(&fixture);
        let state = fixture.root().join("state");
        std::fs::create_dir_all(&state).unwrap();
        // Unborn repos now deliberately use Shared (SPI-018). Unexpected
        // app-state allocation failures must still fail closed.
        std::fs::write(state.join("worktrees"), "blocked allocation").unwrap();
        install_worktree_pi(&fixture);
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        assert!(texts.iter().any(|text| text.starts_with("Could not prepare or save this chat's Git worktree.")), "{texts:?}");
        assert!(
            texts
                .iter()
                .any(|text| text == "Effective working path: Not ready")
        );
        assert!(
            !texts
                .iter()
                .any(|text| text == "Shared · isolation unavailable"
                    || text.starts_with("SPI016 snapshot:"))
        );
        assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this retry draft", 21);
        assert!(vctx.debug_bounds("pi-readiness").is_none());
        assert_eq!(
            std::fs::read_to_string(fixture.project_dir().join("MARKER.txt")).unwrap(),
            "disposable SPI-008 fixture; safe to delete"
        );
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
async fn spi016_linked_worktree_root_is_eligible_and_checkout_hooks_are_not_run(
    cx: &mut TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt;
    let fixture = DisposableFixture::create();
    let head = dirty_git_fixture(&fixture);
    // Hook writes into its checkout; suppressing it keeps newly materialized
    // worktrees strictly at committed content and avoids automatic hook code.
    let hook = fixture.project_dir().join(".git/hooks/post-checkout");
    std::fs::write(&hook, "#!/bin/sh\nprintf unsafe > HOOK_EXECUTED\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let linked = fixture.root().join("linked root with spaces");
    fixture_git(
        &fixture,
        &[
            "-c",
            "core.hooksPath=/dev/null",
            "worktree",
            "add",
            "--detach",
            linked.to_str().unwrap(),
            &head,
        ],
    );
    assert!(linked.join(".git").is_file());
    let state = fixture.root().join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(
        state.join("projects.json"),
        serde_json::json!([{"path":linked, "name":"linked root"}]).to_string(),
    )
    .unwrap();
    let window = cx
        .update(|cx| app::open_main_window_with_state_dir(&state, cx))
        .await
        .unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    settle_for_a11y(cx, &mut vctx);
    click_sidebar_item(cx, &mut vctx, "project-entry-0");
    let new_chat = vctx.debug_bounds("new-chat-project-0").unwrap();
    vctx.simulate_click(new_chat.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let isolated = effective_path(cx, &window);
    assert_ne!(isolated, linked);
    assert_eq!(
        std::fs::read_to_string(isolated.join("committed.txt")).unwrap(),
        "committed content"
    );
    assert!(!isolated.join("HOOK_EXECUTED").exists());
    assert!(!linked.join("HOOK_EXECUTED").exists());
    assert!(!fixture.project_dir().join("HOOK_EXECUTED").exists());
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
// SPI-064: probe-dependent actual-Pi check; compiles with the dev-probes
// feature only (default production builds exclude the probe modules).
#[cfg(feature = "dev-probes")]
#[ignore = "requires actual locally installed Pi; isolated loopback provider, no credentials"]
async fn spi016_actual_pi_reads_and_changes_only_its_chat_worktree(cx: &mut TestAppContext) {
    use std::io::BufRead;
    struct Provider(std::process::Child);
    impl Drop for Provider {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let fixture = DisposableFixture::create();
    let head = dirty_git_fixture(&fixture);
    let mut provider = Provider(
        std::process::Command::new("/usr/bin/python3")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/support/spi016_provider.py"
            ))
            .arg(SPI016_INSPECT)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    let mut port = String::new();
    std::io::BufReader::new(provider.0.stdout.take().unwrap())
        .read_line(&mut port)
        .unwrap();
    let port: u16 = port.trim().parse().unwrap();
    let pi = simple_pi_ide::pi_probe::discover_pi().expect("actual Pi installed on PATH");
    let version = std::process::Command::new(&pi)
        .arg("--version")
        .output()
        .unwrap();
    assert!(version.status.success());
    let bin = fixture.root().join("actual-bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(&pi, bin.join("pi")).unwrap();
    let launch = isolated_pi_environment(
        &fixture,
        std::env::join_paths([
            bin,
            "/opt/homebrew/bin".into(),
            "/usr/bin".into(),
            "/bin".into(),
        ])
        .unwrap(),
    );
    std::fs::write(fixture.root().join("pi-agent/settings.json"), r#"{"defaultProvider":"spi016-local","defaultModel":"fixture-filesystem","defaultProjectTrust":"ask"}"#).unwrap();
    std::fs::write(fixture.root().join("pi-agent/auth.json"), "{}").unwrap();
    std::fs::write(fixture.root().join("pi-agent/models.json"), serde_json::json!({"providers":{
        "spi016-local": {"baseUrl":format!("http://127.0.0.1:{port}/v1"),"api":"openai-completions",
        "apiKey":"fixture-not-a-secret","models":[{"id":"fixture-filesystem","reasoning":false,
        "input":["text"],"contextWindow":32768,"maxTokens":2048,
        "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0}}]}
    }}).to_string()).unwrap();
    worktree_chat_scenario(cx, &fixture, launch, &head).await;
    assert!(!fixture.root().join("pi-agent/trust.json").exists());
    assert!(!fixture.root().join("pi-agent/sessions").exists());
    assert_eq!(
        std::fs::read_to_string(fixture.root().join("pi-agent/auth.json")).unwrap(),
        "{}"
    );
    eprintln!(
        "SPI016 actual Pi {} at {}; real bash tool executed fixture inspection/writes; model provider controlled loopback only; disposable config/no personal credentials",
        String::from_utf8_lossy(&version.stdout).trim(),
        pi.display()
    );
}

#[gpui::test]
async fn spi016_context_metadata_and_edits_survive_relaunch_without_reusing_an_old_chat(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let head = dirty_git_fixture(&fixture);
    let state = fixture.root().join("state");
    let window = cx
        .update(|cx| app::open_main_window_with_state_dir(&state, cx))
        .await
        .unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![fixture.project_dir()]));
    settle_for_a11y(cx, &mut vctx);
    let new_chat = vctx.debug_bounds("new-chat-project-0").unwrap();
    vctx.simulate_click(new_chat.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let old = effective_path(cx, &window);
    std::fs::write(old.join("committed.txt"), "preserve on relaunch").unwrap();
    let record_path = old.parent().unwrap().join("context.json");
    let record = std::fs::read(&record_path).unwrap();
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    let reopened = cx
        .update(|cx| app::open_main_window_with_state_dir(&state, cx))
        .await
        .unwrap();
    let mut vctx = VisualTestContext::from_window(*reopened, cx);
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *reopened);
    assert!(texts.iter().any(|text| text == "No chat selected"));
    assert!(vctx.debug_bounds("chat-composer").is_none());
    click_sidebar_item(cx, &mut vctx, "project-entry-0");
    let new_chat = vctx.debug_bounds("new-chat-project-0").unwrap();
    vctx.simulate_click(new_chat.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let new = effective_path(cx, &reopened);
    assert_ne!(
        old, new,
        "relaunch resets runtime IDs, not the durable namespace"
    );
    assert_eq!(std::fs::read(&record_path).unwrap(), record);
    assert_eq!(
        std::fs::read_to_string(old.join("committed.txt")).unwrap(),
        "preserve on relaunch"
    );
    assert_eq!(
        std::fs::read_to_string(new.join("committed.txt")).unwrap(),
        "committed content"
    );
    let record: serde_json::Value = serde_json::from_slice(&record).unwrap();
    assert_eq!(record["commit"], head);
    reopened
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

// SPI-017: picker/New Chat/Send must map a nested project, not the repo root.
const SPI017_RELATIVE: &str = "packages/selected project";
const SPI017_INSPECT: &str = r"
import json, os, subprocess
from pathlib import Path
print('SPI016 snapshot: ' + json.dumps({
    'cwd': os.getcwd(),
    'head': subprocess.check_output(['/usr/bin/git', 'rev-parse', 'HEAD'], text=True).strip(),
    'chosen.txt': Path('chosen.txt').read_text(),
    'dirty-only': Path('dirty-only.txt').exists()
}, sort_keys=True))
";

fn nested_git_fixture(fixture: &DisposableFixture) -> (std::path::PathBuf, String) {
    fixture_git(fixture, &["init", "-b", "fixture"]);
    fixture_git(fixture, &["config", "user.name", "Disposable SPI017"]);
    fixture_git(
        fixture,
        &["config", "user.email", "fixture@example.invalid"],
    );
    let nested = fixture.project_dir().join(SPI017_RELATIVE);
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("chosen.txt"), "nested committed SPI017 content").unwrap();
    // A wrong cwd cannot accidentally produce the expected relative read.
    std::fs::write(fixture.project_dir().join("chosen.txt"), "WRONG ROOT").unwrap();
    fixture_git(fixture, &["add", "."]);
    fixture_git(
        fixture,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "Nested baseline",
        ],
    );
    let head = fixture_git(fixture, &["rev-parse", "HEAD"]);
    std::fs::write(nested.join("chosen.txt"), "DIRTY SOURCE").unwrap();
    std::fs::write(nested.join("dirty-only.txt"), "SOURCE ONLY").unwrap();
    (nested, head)
}

async fn open_nested_composer(
    cx: &mut TestAppContext,
    fixture: &DisposableFixture,
    project: &std::path::Path,
    launch: app_pi::PiLaunch,
) -> (gpui::WindowHandle<app::RootView>, VisualTestContext) {
    let window = cx
        .update(|cx| app::open_main_window_with_pi(&fixture.root().join("state"), launch, cx))
        .await
        .unwrap();
    let mut vctx = VisualTestContext::from_window(*window, cx);
    window
        .update(cx, |root, _, cx| root.add_project(cx))
        .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![project.to_path_buf()]));
    settle_for_a11y(cx, &mut vctx);
    let new_chat = vctx.debug_bounds("new-chat-project-0").unwrap();
    vctx.simulate_click(new_chat.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Keep this retry draft");
    settle_for_a11y(cx, &mut vctx);
    (window, vctx)
}

async fn nested_chat_scenario(
    cx: &mut TestAppContext,
    fixture: &DisposableFixture,
    project: &std::path::Path,
    head: &str,
    launch: app_pi::PiLaunch,
) {
    let status = fixture_git(fixture, &["status", "--porcelain", "--ignored"]);
    let index = std::fs::read(fixture.project_dir().join(".git/index")).unwrap();
    let (window, mut vctx) = open_nested_composer(cx, fixture, project, launch).await;
    let cwd = effective_path(cx, &window);
    assert!(
        cwd.ends_with(SPI017_RELATIVE),
        "nested effective cwd: {cwd:?}"
    );
    assert!(
        cwd.starts_with(
            fixture
                .root()
                .canonicalize()
                .unwrap()
                .join("state/worktrees")
        )
    );
    assert_ne!(cwd, project.canonicalize().unwrap());
    let snapshot = send_worktree_prompt(
        cx,
        &window,
        &mut vctx,
        "Inspect chosen.txt relative to this project and report cwd",
    );
    assert_eq!(snapshot["cwd"], cwd.display().to_string());
    assert_eq!(snapshot["head"], head);
    assert_eq!(snapshot["chosen.txt"], "nested committed SPI017 content");
    assert_eq!(snapshot["dirty-only"], false);
    // Same chat and later Send must keep the same nested context, including edits.
    std::fs::write(cwd.join("chosen.txt"), "retained nested chat edit").unwrap();
    let second = send_worktree_prompt(
        cx,
        &window,
        &mut vctx,
        "Inspect chosen.txt again relative to this project",
    );
    assert_eq!(second["cwd"], snapshot["cwd"]);
    assert_eq!(second["chosen.txt"], "retained nested chat edit");
    let worktree = cwd.parent().unwrap().parent().unwrap();
    let record: serde_json::Value = serde_json::from_slice(
        &std::fs::read(worktree.parent().unwrap().join("context.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        record["project_path"],
        project.canonicalize().unwrap().display().to_string()
    );
    assert_eq!(record["effective_path"], cwd.display().to_string());
    assert_eq!(record["commit"], head);
    assert_eq!(
        fixture_git(fixture, &["status", "--porcelain", "--ignored"]),
        status
    );
    assert_eq!(
        std::fs::read(fixture.project_dir().join(".git/index")).unwrap(),
        index
    );
    assert_eq!(
        std::fs::read_to_string(project.join("chosen.txt")).unwrap(),
        "DIRTY SOURCE"
    );
    eprintln!(
        "SPI017 nested cwd/relative read: {snapshot}; reused: {second}; durable project association: {record}; source/index unchanged"
    );
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi017_nested_project_reads_committed_relative_file_and_reuses_cwd(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let (nested, head) = nested_git_fixture(&fixture);
    install_inspecting_pi(&fixture, SPI017_INSPECT);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    nested_chat_scenario(cx, &fixture, &nested, &head, launch).await;
}

async fn assert_nested_setup_failure(
    cx: &mut TestAppContext,
    fixture: &DisposableFixture,
    nested: &std::path::Path,
    launch: app_pi::PiLaunch,
) {
    let status = fixture_git(fixture, &["status", "--porcelain", "--ignored"]);
    let index = std::fs::read(fixture.project_dir().join(".git/index")).unwrap();
    let (window, mut vctx) = open_nested_composer(cx, fixture, nested, launch).await;
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|text| text.starts_with("Could not prepare or save this chat's Git worktree.")),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| text == "Effective working path: Not ready")
    );
    assert!(!texts.iter().any(
        |text| text == "Shared · isolation unavailable" || text.starts_with("SPI016 snapshot:")
    ));
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this retry draft", 21);
    assert!(vctx.debug_bounds("pi-readiness").is_none());
    // The executable boundary leaves a durable process-start receipt if run.
    assert!(
        !fixture.root().join("pi-started").exists(),
        "Pi must not launch after setup failure"
    );
    assert_eq!(
        fixture_git(fixture, &["status", "--porcelain", "--ignored"]),
        status
    );
    assert_eq!(
        std::fs::read(fixture.project_dir().join(".git/index")).unwrap(),
        index
    );
    assert_eq!(
        std::fs::read_to_string(nested.join("chosen.txt")).unwrap(),
        "DIRTY SOURCE"
    );
    eprintln!(
        "SPI017 rejected nested setup at {}; draft retained; effective cwd Not ready; no Pi process-start receipt; source/index unchanged",
        nested.display()
    );
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

fn nested_failure_launch(fixture: &DisposableFixture) -> app_pi::PiLaunch {
    use std::os::unix::fs::PermissionsExt;
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("pi"), format!("#!/usr/bin/python3\nfrom pathlib import Path\nPath({:?}).write_text('unexpected Pi process')\n", fixture.root().join("pi-started"))).unwrap();
    std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
    isolated_pi_environment(fixture, bin.into_os_string())
}

#[gpui::test]
async fn spi017_missing_file_or_escaping_symlink_at_commit_blocks_pi_and_retains_draft(
    cx: &mut TestAppContext,
) {
    for variant in ["dirty-only", "file", "symlink", "ancestor-symlink"] {
        let fixture = DisposableFixture::create();
        let (nested, _) = nested_git_fixture(&fixture);
        fixture_git(&fixture, &["rm", "-rf", SPI017_RELATIVE]);
        // git rm preserves the untracked dirty-only file; remove it only in
        // this disposable fixture to construct each committed-path variant.
        std::fs::remove_dir_all(&nested).unwrap();
        let outside = fixture.root().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("chosen.txt"), "OUTSIDE SENTINEL").unwrap();
        match variant {
            "file" => std::fs::write(&nested, "committed file, not folder").unwrap(),
            "symlink" => std::os::unix::fs::symlink(&outside, &nested).unwrap(),
            "ancestor-symlink" => {
                std::fs::remove_dir(nested.parent().unwrap()).unwrap();
                std::os::unix::fs::symlink(&outside, nested.parent().unwrap()).unwrap();
            }
            _ => {}
        }
        fixture_git(&fixture, &["add", "-A"]);
        fixture_git(
            &fixture,
            &[
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                "Nested path absent or unsafe at commit",
            ],
        );
        match variant {
            "file" | "symlink" => std::fs::remove_file(&nested).unwrap(),
            "ancestor-symlink" => std::fs::remove_file(nested.parent().unwrap()).unwrap(),
            _ => {}
        }
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("chosen.txt"), "DIRTY SOURCE").unwrap();
        assert_nested_setup_failure(cx, &fixture, &nested, nested_failure_launch(&fixture)).await;
        assert_eq!(
            std::fs::read_to_string(outside.join("chosen.txt")).unwrap(),
            "OUTSIDE SENTINEL"
        );
        eprintln!("SPI017 setup rejection variant: {variant}");
    }
}

#[gpui::test]
// SPI-064: probe-dependent actual-Pi check; compiles with the dev-probes
// feature only (default production builds exclude the probe modules).
#[cfg(feature = "dev-probes")]
#[ignore = "requires actual locally installed Pi; isolated loopback provider, no credentials"]
async fn spi017_actual_pi_uses_nested_cwd_and_dirty_only_folder_never_launches(
    cx: &mut TestAppContext,
) {
    use std::io::BufRead;
    use std::os::unix::fs::PermissionsExt;
    struct Provider(std::process::Child);
    impl Drop for Provider {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let fixture = DisposableFixture::create();
    let (nested, head) = nested_git_fixture(&fixture);
    let mut provider = Provider(
        std::process::Command::new("/usr/bin/python3")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/support/spi016_provider.py"
            ))
            .arg(SPI017_INSPECT)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    let mut port = String::new();
    std::io::BufReader::new(provider.0.stdout.take().unwrap())
        .read_line(&mut port)
        .unwrap();
    let port: u16 = port.trim().parse().unwrap();
    let pi = simple_pi_ide::pi_probe::discover_pi().expect("actual Pi installed on PATH");
    let version = std::process::Command::new(&pi)
        .arg("--version")
        .output()
        .unwrap();
    assert!(version.status.success());
    let bin = fixture.root().join("actual-bin");
    std::fs::create_dir_all(&bin).unwrap();
    // Launch audit only: exec the actual Pi with unchanged argv/environment.
    // The receipt proves both the positive process cwd and no negative launch.
    let receipt = fixture.root().join("pi-started");
    std::fs::write(
        bin.join("pi"),
        format!(
            r"#!/usr/bin/python3
import json, os, sys
from pathlib import Path
Path({receipt:?}).write_text(json.dumps({{'cwd': os.getcwd(), 'pid': os.getpid()}}))
os.execv({pi:?}, [{pi:?}] + sys.argv[1:])
"
        ),
    )
    .unwrap();
    std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let launch = isolated_pi_environment(
        &fixture,
        std::env::join_paths([
            bin,
            "/opt/homebrew/bin".into(),
            "/usr/bin".into(),
            "/bin".into(),
        ])
        .unwrap(),
    );
    std::fs::write(fixture.root().join("pi-agent/settings.json"), r#"{"defaultProvider":"spi016-local","defaultModel":"fixture-filesystem","defaultProjectTrust":"ask"}"#).unwrap();
    std::fs::write(fixture.root().join("pi-agent/auth.json"), "{}").unwrap();
    std::fs::write(fixture.root().join("pi-agent/models.json"), serde_json::json!({"providers":{
        "spi016-local": {"baseUrl":format!("http://127.0.0.1:{port}/v1"),"api":"openai-completions",
        "apiKey":"fixture-not-a-secret","models":[{"id":"fixture-filesystem","reasoning":false,
        "input":["text"],"contextWindow":32768,"maxTokens":2048,
        "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0}}]}
    }}).to_string()).unwrap();
    nested_chat_scenario(cx, &fixture, &nested, &head, launch.clone()).await;
    let started: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&receipt).unwrap()).unwrap();
    assert!(std::path::Path::new(started["cwd"].as_str().unwrap()).ends_with(SPI017_RELATIVE));
    let pid = started["pid"].as_i64().unwrap() as libc::pid_t;
    // Only query this fixture-owned PID; do not touch unrelated user processes.
    assert_eq!(
        unsafe { libc::kill(pid, 0) },
        -1,
        "closed window must reap actual Pi"
    );
    std::fs::remove_file(&receipt).unwrap();
    let dirty_only = fixture
        .project_dir()
        .join("dirty source only/nested project");
    std::fs::create_dir_all(&dirty_only).unwrap();
    std::fs::write(dirty_only.join("chosen.txt"), "DIRTY SOURCE").unwrap();
    assert_nested_setup_failure(cx, &fixture, &dirty_only, launch).await;
    assert!(!fixture.root().join("pi-agent/trust.json").exists());
    assert!(!fixture.root().join("pi-agent/sessions").exists());
    assert_eq!(
        std::fs::read_to_string(fixture.root().join("pi-agent/auth.json")).unwrap(),
        "{}"
    );
    eprintln!(
        "SPI017 actual Pi {} at {}; real bash tool inspected chosen.txt relative to nested cwd; launch receipt={started}; dirty-only project rejected with no Pi launch; disposable config/no personal credentials; loopback model, not remote authentication/model quality",
        String::from_utf8_lossy(&version.stdout).trim(),
        pi.display()
    );
}

#[gpui::test]
async fn spi017_linked_checkout_nested_project_preserves_context(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    let (_, head) = nested_git_fixture(&fixture);
    let linked = fixture.root().join("linked checkout");
    fixture_git(
        &fixture,
        &[
            "-c",
            "core.hooksPath=/dev/null",
            "worktree",
            "add",
            "--detach",
            linked.to_str().unwrap(),
            &head,
        ],
    );
    let nested = linked.join(SPI017_RELATIVE);
    std::fs::write(nested.join("chosen.txt"), "DIRTY SOURCE").unwrap();
    install_inspecting_pi(&fixture, SPI017_INSPECT);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    nested_chat_scenario(cx, &fixture, &nested, &head, launch).await;
}

#[gpui::test]
async fn spi017_storage_cannot_escape_into_source_repository_outside_selected_subfolder(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let (nested, _) = nested_git_fixture(&fixture);
    let forbidden = fixture.project_dir().join("source sibling storage");
    std::fs::create_dir_all(&forbidden).unwrap();
    let state = fixture.root().join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::os::unix::fs::symlink(&forbidden, state.join("worktrees")).unwrap();
    assert_nested_setup_failure(cx, &fixture, &nested, nested_failure_launch(&fixture)).await;
    assert_eq!(
        std::fs::read_dir(forbidden).unwrap().count(),
        0,
        "no allocation anywhere in source checkout"
    );
}

// SPI-018 exercises production picker/New Chat/composer/Send, never context helpers.
// Only Git is relative; Pi stays in an absolute disposable bin so Send also
// verifies that a different worktree cwd does not break executable discovery.
fn spi018_relative_git_launch(
    fixture: &DisposableFixture,
    project: &std::path::Path,
    relative: &str,
) -> app_pi::PiLaunch {
    let git_dir = project.join(relative);
    std::fs::create_dir_all(&git_dir).unwrap();
    std::os::unix::fs::symlink("/usr/bin/git", git_dir.join("git")).unwrap();
    let path = std::env::join_paths([
        fixture.root().join("bin"),
        std::path::PathBuf::from(relative),
    ])
    .unwrap();
    let launch = isolated_pi_environment(fixture, path);
    std::fs::remove_file(fixture.root().join("bin/git")).unwrap();
    launch
}

async fn spi018_assert_shared_send(
    cx: &mut TestAppContext,
    fixture: &DisposableFixture,
    launch: app_pi::PiLaunch,
    reason: &str,
) {
    let (window, mut vctx) = open_readiness_composer(cx, fixture, launch).await;
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    let cwd = fixture.project_dir().canonicalize().unwrap();
    assert!(
        texts
            .iter()
            .any(|text| text == "Shared · isolation unavailable"),
        "{texts:?}"
    );
    assert!(texts.iter().any(|text| text == reason), "{texts:?}");
    assert!(
        texts
            .iter()
            .any(|text| text == &format!("Effective working path: {}", cwd.display())),
        "{texts:?}"
    );
    assert!(texts.iter().any(|text| text == &format!("Turn 1: Keep this retry draft | disposable SPI-008 fixture; safe to delete | cwd={}", cwd.display())), "{texts:?}");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    assert!(!fixture.root().join("state/worktrees").exists());
    eprintln!(
        "SPI018 Shared Send: {reason}; cwd={}; response confirms selected-folder relative read",
        cwd.display()
    );
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi018_missing_git_plain_folder_and_unborn_send_shared_with_explanation(
    cx: &mut TestAppContext,
) {
    for variant in ["missing-git", "plain", "unborn"] {
        let fixture = DisposableFixture::create();
        assert!(fixture.is_isolated_from_personal_state());
        match variant {
            "missing-git" => {
                dirty_git_fixture(&fixture);
            }
            "unborn" => {
                fixture_git(&fixture, &["init", "-b", "unborn-fixture"]);
            }
            _ => {}
        }
        install_chat_pi(&fixture, "success");
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        // Missing executable only in this window's child environment, never a
        // process-global PATH mutation or a change to the user's Git install.
        if variant == "missing-git" {
            let git = fixture.root().join("bin/git");
            if git.exists() {
                std::fs::remove_file(git).unwrap();
            }
        }
        let reason = match variant {
            "missing-git" => {
                "Git executable not found on PATH. This chat runs directly in the selected folder; Git isolation is unavailable."
            }
            "unborn" => {
                "This Git repository has no first commit. This chat runs directly in the selected folder until a commit is available for isolation."
            }
            _ => {
                "This folder is not in a Git working copy. This chat runs directly in the selected folder."
            }
        };
        spi018_assert_shared_send(cx, &fixture, launch, reason).await;
    }
}

#[gpui::test]
async fn spi018_git_worktree_error_is_visible_blocks_send_and_same_draft_retries(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    install_chat_pi(&fixture, "success");
    // Real Git fails inside `worktree add`, not during app-state allocation.
    let obstruction = fixture.project_dir().join(".git/worktrees");
    std::fs::write(&obstruction, "force real Git worktree creation failure").unwrap();
    let launch =
        spi018_relative_git_launch(&fixture, &fixture.project_dir(), "spi018-relative-git");
    let index = std::fs::read(fixture.project_dir().join(".git/index")).unwrap();
    let status = fixture_git(&fixture, &["status", "--porcelain", "--ignored"]);
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|text| text.starts_with("Could not prepare or save this chat's Git worktree.")),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| text.contains("fatal:") && text.contains("Not a directory")),
        "original Git diagnostic must be visible: {texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| text == "Effective working path: Not ready")
    );
    assert!(texts.iter().any(|text| text == "New chat · not sent"));
    assert!(
        !texts
            .iter()
            .any(|text| text == "Shared · isolation unavailable"
                || text == "You"
                || text.starts_with("Turn 1:"))
    );
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this retry draft", 21);
    assert!(
        !fixture.root().join("pi-started").exists(),
        "blocked Send must not start Pi"
    );
    assert_eq!(
        std::fs::read(fixture.project_dir().join(".git/index")).unwrap(),
        index
    );
    assert_eq!(
        fixture_git(&fixture, &["status", "--porcelain", "--ignored"]),
        status
    );
    std::fs::remove_file(&obstruction).unwrap();
    let retry = vctx
        .debug_bounds("retry-working-context")
        .expect("recover without losing this chat's draft");
    vctx.simulate_click(retry.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let cwd = effective_path(cx, &window);
    assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this retry draft", 21);
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(texts.iter().any(|text| text == &format!("Turn 1: Keep this retry draft | disposable SPI-008 fixture; safe to delete | cwd={}", cwd.display())), "{texts:?}");
    assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
    eprintln!(
        "SPI018 real Git worktree-add failure: original fatal/Not a directory visible; no Pi launch/message/Shared fallback; same draft retried successfully in isolated cwd={}",
        cwd.display()
    );
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi018_broken_git_or_corrupt_head_is_not_an_unborn_shared_repo(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    for variant in [
        "missing-interpreter",
        "relative-missing-interpreter",
        "dangling-git",
        "non-executable",
        "corrupt-head",
        "verbose-worktree-error",
    ] {
        let fixture = DisposableFixture::create();
        dirty_git_fixture(&fixture);
        install_chat_pi(&fixture, "success");
        let (launch, git) = if variant == "relative-missing-interpreter" {
            (
                spi018_relative_git_launch(&fixture, &fixture.project_dir(), "spi018-relative-git"),
                fixture.project_dir().join("spi018-relative-git/git"),
            )
        } else {
            (
                isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string()),
                fixture.root().join("bin/git"),
            )
        };
        let expected = match variant {
            "dangling-git" => {
                std::fs::remove_file(&git).unwrap();
                std::os::unix::fs::symlink(fixture.root().join("absent-git"), &git).unwrap();
                "No such file or directory"
            }
            "missing-interpreter" | "relative-missing-interpreter" | "non-executable" => {
                std::fs::remove_file(&git).unwrap();
                std::fs::write(&git, "#!/missing/spi018/interpreter\n").unwrap();
                std::fs::set_permissions(
                    &git,
                    std::fs::Permissions::from_mode(if variant == "non-executable" {
                        0o644
                    } else {
                        0o755
                    }),
                )
                .unwrap();
                if variant == "non-executable" {
                    "Permission denied"
                } else {
                    "No such file or directory"
                }
            }
            "corrupt-head" => {
                std::fs::write(
                    fixture.project_dir().join(".git/refs/heads/fixture"),
                    "ffffffffffffffffffffffffffffffffffffffff\n",
                )
                .unwrap();
                "Needed a single revision"
            }
            _ => {
                std::fs::remove_file(&git).unwrap();
                // Only substitute Git's executable boundary. All discovery and
                // HEAD reads use real Git; only actual worktree add is rejected.
                std::fs::write(&git, r"#!/usr/bin/python3
import os, sys
if 'worktree' in sys.argv and 'add' in sys.argv:
    sys.stderr.write('fatal: SPI018 controlled worktree creation error\n' + 'bounded diagnostic\n' * 10000)
    sys.exit(73)
os.execv('/usr/bin/git', ['/usr/bin/git'] + sys.argv[1:])
").unwrap();
                std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
                "fatal: SPI018 controlled worktree creation error"
            }
        };
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts.iter().any(|text| text
                .starts_with("Could not prepare or save this chat's Git worktree.")
                && text.contains(expected)),
            "{variant}: {texts:?}"
        );
        assert!(texts.iter().any(|text| text == "New chat · not sent"));
        assert!(
            !texts
                .iter()
                .any(|text| text == "Shared · isolation unavailable" || text == "You")
        );
        assert!(!fixture.root().join("pi-started").exists());
        assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this retry draft", 21);
        let composer = vctx.debug_bounds("chat-composer").unwrap();
        assert!(
            composer.bottom() < gpui::px(640.),
            "diagnostics must not push draft out of window: {composer:?}"
        );
        if variant == "verbose-worktree-error" {
            let diagnostic = texts.iter().find(|text| text.contains(expected)).unwrap();
            assert!(diagnostic.ends_with("[Git output truncated]"));
            assert!(diagnostic.len() < 66000);
        }
        eprintln!(
            "SPI018 unexpected {variant}: original diagnostic {expected:?}; blocked/no Pi launch; draft kept"
        );
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

#[cfg(feature = "dev-probes")]
const SPI018_INSPECT: &str = r"
import json, os
from pathlib import Path
print('SPI016 snapshot: ' + json.dumps({'cwd': os.getcwd(), 'marker': Path('MARKER.txt').read_text()}))
";

#[gpui::test]
// SPI-064: probe-dependent actual-Pi check; compiles with the dev-probes
// feature only (default production builds exclude the probe modules).
#[cfg(feature = "dev-probes")]
#[ignore = "requires actual locally installed Pi; isolated loopback provider, no credentials"]
async fn spi018_actual_pi_shared_cases_and_worktree_failure_never_launches(
    cx: &mut TestAppContext,
) {
    use std::io::BufRead;
    use std::os::unix::fs::PermissionsExt;
    struct Provider(std::process::Child);
    impl Drop for Provider {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut provider = Provider(
        std::process::Command::new("/usr/bin/python3")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/support/spi016_provider.py"
            ))
            .arg(SPI018_INSPECT)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    let mut port = String::new();
    std::io::BufReader::new(provider.0.stdout.take().unwrap())
        .read_line(&mut port)
        .unwrap();
    let port: u16 = port.trim().parse().unwrap();
    let pi = simple_pi_ide::pi_probe::discover_pi().expect("actual Pi installed on PATH");
    let version = std::process::Command::new(&pi)
        .arg("--version")
        .output()
        .unwrap();
    assert!(version.status.success());
    for variant in [
        "missing-git",
        "plain",
        "unborn",
        "relative-git",
        "worktree-failure",
    ] {
        let fixture = DisposableFixture::create();
        assert!(fixture.is_isolated_from_personal_state());
        match variant {
            "missing-git" | "relative-git" | "worktree-failure" => {
                dirty_git_fixture(&fixture);
            }
            "unborn" => {
                fixture_git(&fixture, &["init", "-b", "unborn-fixture"]);
            }
            _ => {}
        }
        let obstruction = fixture.project_dir().join(".git/worktrees");
        if variant == "worktree-failure" {
            std::fs::write(&obstruction, "force real Git failure").unwrap();
        }
        let bin = fixture.root().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        // PATH contains only disposable links to necessary installed tools. In
        // the missing-Git variant there is truly no Git executable on PATH.
        for (name, target) in [
            ("node", "/opt/homebrew/bin/node"),
            ("bash", "/bin/bash"),
            ("sh", "/bin/sh"),
        ] {
            std::os::unix::fs::symlink(target, bin.join(name)).unwrap();
        }
        let receipt = fixture.root().join("pi-started");
        std::fs::write(
            bin.join("pi"),
            format!(
                r"#!/usr/bin/python3
import json, os, sys
from pathlib import Path
Path({receipt:?}).write_text(json.dumps({{'cwd': os.getcwd(), 'pid': os.getpid()}}))
os.execv({pi:?}, [{pi:?}] + sys.argv[1:])
"
            ),
        )
        .unwrap();
        std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let launch = if matches!(variant, "relative-git" | "worktree-failure") {
            spi018_relative_git_launch(&fixture, &fixture.project_dir(), "spi018-relative-git")
        } else {
            isolated_pi_environment(&fixture, bin.clone().into_os_string())
        };
        if variant == "missing-git" {
            std::fs::remove_file(bin.join("git")).unwrap();
        }
        std::fs::write(fixture.root().join("pi-agent/settings.json"), r#"{"defaultProvider":"spi016-local","defaultModel":"fixture-filesystem","defaultProjectTrust":"ask"}"#).unwrap();
        std::fs::write(fixture.root().join("pi-agent/auth.json"), "{}").unwrap();
        std::fs::write(fixture.root().join("pi-agent/models.json"), serde_json::json!({"providers":{
            "spi016-local": {"baseUrl":format!("http://127.0.0.1:{port}/v1"),"api":"openai-completions",
            "apiKey":"fixture-not-a-secret","models":[{"id":"fixture-filesystem","reasoning":false,
            "input":["text"],"contextWindow":32768,"maxTokens":2048,
            "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0}}]}
        }}).to_string()).unwrap();
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let cwd = if variant == "relative-git" {
            let cwd = effective_path(cx, &window);
            assert_ne!(cwd, fixture.project_dir().canonicalize().unwrap());
            assert!(
                cwd.starts_with(
                    fixture
                        .root()
                        .canonicalize()
                        .unwrap()
                        .join("state/worktrees")
                )
            );
            cwd
        } else {
            fixture.project_dir().canonicalize().unwrap()
        };
        if variant == "worktree-failure" {
            let send = vctx.debug_bounds("send-message").unwrap();
            vctx.simulate_click(send.center(), gpui::Modifiers::none());
            settle_for_a11y(cx, &mut vctx);
            let texts = read_a11y_texts(cx, *window);
            assert!(
                texts
                    .iter()
                    .any(|text| text.contains("fatal:") && text.contains("Not a directory")),
                "{texts:?}"
            );
            assert!(texts.iter().any(|text| text == "New chat · not sent"));
            assert!(
                !texts
                    .iter()
                    .any(|text| text == "Shared · isolation unavailable" || text == "You")
            );
            assert!(
                !receipt.exists(),
                "worktree failure must never start actual Pi"
            );
            assert_composer_text_and_caret(cx, &mut vctx, &window, "Keep this retry draft", 21);
            eprintln!(
                "SPI018 actual-Pi launcher worktree failure: original error visible, draft kept, no process-start receipt or sent message"
            );
        } else {
            let texts = read_a11y_texts(cx, *window);
            if variant == "relative-git" {
                assert!(texts.iter().any(|text| text == "Isolated"), "{texts:?}");
                assert!(
                    !texts
                        .iter()
                        .any(|text| text == "Shared · isolation unavailable")
                );
            } else {
                assert!(
                    texts
                        .iter()
                        .any(|text| text == "Shared · isolation unavailable"),
                    "{texts:?}"
                );
                let expected_reason = match variant {
                    "missing-git" => "Git executable not found",
                    "unborn" => "This Git repository has no first commit",
                    _ => "This folder is not in a Git working copy",
                };
                assert!(
                    texts.iter().any(|text| text.starts_with(expected_reason)),
                    "{texts:?}"
                );
                assert!(!fixture.root().join("state/worktrees").exists());
            }
            assert!(
                texts
                    .iter()
                    .any(|text| text == &format!("Effective working path: {}", cwd.display()))
            );
            let snapshot = send_worktree_prompt(
                cx,
                &window,
                &mut vctx,
                "Inspect selected folder relative MARKER.txt and cwd",
            );
            assert_eq!(snapshot["cwd"], cwd.display().to_string());
            assert_eq!(
                snapshot["marker"],
                "disposable SPI-008 fixture; safe to delete"
            );
            eprintln!("SPI018 actual Pi {variant}: {snapshot}");
        }
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        if receipt.exists() {
            let started: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&receipt).unwrap()).unwrap();
            assert_eq!(
                unsafe { libc::kill(started["pid"].as_i64().unwrap() as libc::pid_t, 0) },
                -1,
                "closed fixture window reaps actual Pi"
            );
            assert_eq!(started["cwd"], cwd.display().to_string());
        }
        assert!(!fixture.root().join("pi-agent/trust.json").exists());
        assert!(!fixture.root().join("pi-agent/sessions").exists());
        assert_eq!(
            std::fs::read_to_string(fixture.root().join("pi-agent/auth.json")).unwrap(),
            "{}"
        );
    }
    eprintln!(
        "SPI018 actual Pi {} at {}; real bash tool/loopback model; disposable HOME/PATH/config, no inherited credentials; not remote model/auth quality or native-window/VoiceOver QA",
        String::from_utf8_lossy(&version.stdout).trim(),
        pi.display()
    );
}

#[gpui::test]
async fn spi018_relative_git_path_send_is_isolated_not_silently_shared(cx: &mut TestAppContext) {
    // Exact reviewer reproduction, plus an empty PATH segment (selected cwd).
    for relative in ["spi018-relative-git", ""] {
        let fixture = DisposableFixture::create();
        dirty_git_fixture(&fixture);
        install_chat_pi(&fixture, "success");
        let launch = spi018_relative_git_launch(&fixture, &fixture.project_dir(), relative);
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        assert!(
            fixture.root().join("pi-started").exists(),
            "exercise actual Send"
        );
        assert!(
            texts.iter().any(|text| text.starts_with("Turn 1:")),
            "prompt must reach external Pi fixture: {texts:?}"
        );
        assert!(
            texts.iter().any(|text| text == "Isolated"),
            "available Git must not be mistaken for missing: {texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|text| text == "Shared · isolation unavailable")
        );
        let cwd = effective_path(cx, &window);
        assert_ne!(cwd, fixture.project_dir().canonicalize().unwrap());
        assert!(
            cwd.starts_with(
                fixture
                    .root()
                    .canonicalize()
                    .unwrap()
                    .join("state/worktrees")
            )
        );
        assert!(texts.iter().any(|text| text == &format!("Turn 1: Keep this retry draft | disposable SPI-008 fixture; safe to delete | cwd={}", cwd.display())), "{texts:?}");
        assert_composer_text_and_caret(cx, &mut vctx, &window, "", 0);
        eprintln!(
            "SPI018 relative PATH {relative:?}: Send completed in isolated cwd={}",
            cwd.display()
        );
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
async fn spi018_relative_git_path_survives_nested_project_to_root_cwd_change(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let (nested, head) = nested_git_fixture(&fixture);
    let relative = "spi018-relative-git";
    install_inspecting_pi(&fixture, SPI017_INSPECT);
    let launch = spi018_relative_git_launch(&fixture, &nested, relative);
    nested_chat_scenario(cx, &fixture, &nested, &head, launch).await;
}

#[gpui::test]
async fn spi018_unset_child_path_uses_native_git_lookup_not_shared(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    let home = fixture.root().join("pi-home");
    std::fs::create_dir_all(&home).unwrap();
    // No global env mutation. Native Unix lookup can still find system Git.
    let launch = app_pi::PiLaunch::isolated(vec![("HOME".into(), home.into_os_string())]);
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let texts = read_a11y_texts(cx, *window);
    assert!(texts.iter().any(|text| text == "Isolated"), "{texts:?}");
    assert!(
        !texts
            .iter()
            .any(|text| text == "Shared · isolation unavailable")
    );
    let cwd = effective_path(cx, &window);
    assert_ne!(cwd, fixture.project_dir().canonicalize().unwrap());
    // Pi's existing unset-PATH discovery is separate; don't claim a sent turn.
    click_send_and_assert(cx, &window, &mut vctx, "Pi executable not found.");
    eprintln!(
        "SPI018 unset PATH: native Git isolated cwd={}; Pi discovery separately reports missing Pi with draft retained",
        cwd.display()
    );
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn long_message_bubbles_shrink_and_expand(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_chat_pi(&fixture, "success");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    // Well past the shrink threshold, so the sent bubble grows a toggle.
    let long = "shrink me ".repeat(100);
    vctx.simulate_input(&long);
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let visible = read_a11y_texts(cx, *window);
    assert!(
        visible.iter().any(|text| text == "Show more"),
        "{visible:?}"
    );
    // The long user bubble grows a toggle; the short "Settled reply" never does.
    assert!(
        vctx.debug_bounds("message-expand-0").is_some(),
        "long bubble must grow a toggle"
    );
    assert!(
        vctx.debug_bounds("message-expand-2").is_none(),
        "short bubble must never grow a toggle"
    );
    let collapsed = vctx
        .debug_bounds("transcript-message-0")
        .unwrap()
        .size
        .height;
    let toggle = vctx.debug_bounds("message-expand-0").unwrap();
    vctx.simulate_click(toggle.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let visible = read_a11y_texts(cx, *window);
    assert!(
        visible.iter().any(|text| text == "Show less"),
        "{visible:?}"
    );
    let expanded = vctx
        .debug_bounds("transcript-message-0")
        .unwrap()
        .size
        .height;
    assert!(
        expanded > collapsed,
        "expanded {expanded} must exceed collapsed {collapsed}"
    );
    let toggle = vctx.debug_bounds("message-expand-0").unwrap();
    vctx.simulate_click(toggle.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert_eq!(
        vctx.debug_bounds("transcript-message-0")
            .unwrap()
            .size
            .height,
        collapsed,
        "collapsing again must restore the capped height"
    );
}
