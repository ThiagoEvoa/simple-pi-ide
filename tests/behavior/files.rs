//! files capability scenarios — SPI-063 module split of tests/behavior.rs.
//!
//! Test names keep their pre-split names; the module path is added
//! by the entry point's `mod` declaration.

use crate::shared::click_sidebar_item;
use crate::shared::dirty_git_fixture;
use crate::shared::effective_path;
use crate::shared::fixture_git;
use crate::shared::install_inspecting_pi;
use crate::shared::install_spi031_history;
use crate::shared::isolated_pi_environment;
use crate::shared::open_readiness_composer;
use crate::shared::open_session_chooser;
use crate::shared::read_a11y_texts;
use crate::shared::settle_for_a11y;
use crate::shared::spi030_click;
use crate::support::DisposableFixture;
use gpui::{TestAppContext, VisualTestContext};

// SPI-035: production Send, transcript links, and file-pane controls. Only Pi
// is scripted; filesystem permissions and disposable files are real.
#[gpui::test]
async fn spi035_explicit_paths_open_read_only_and_report_disappeared_or_unreadable_files(
    cx: &mut TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt;
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    install_inspecting_pi(
        &fixture,
        "print('Open (relative.txt and gone.txt), and `private.txt`')",
    );
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(1100.)));
    settle_for_a11y(cx, &mut vctx);
    let cwd = effective_path(cx, &window);
    let external = fixture.root().join("outside file.txt");
    for (path, content) in [
        (
            cwd.join("relative.txt"),
            "SPI035 isolated content\nsecond line",
        ),
        (external.clone(), "SPI035 outside content"),
        (cwd.join("gone.txt"), "disappearing content"),
        (cwd.join("private.txt"), "private content"),
        (
            fixture.project_dir().join("relative.txt"),
            "WRONG parent content",
        ),
    ] {
        std::fs::write(path, content).unwrap();
    }
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input(&format!(
        "Open `{}`; ignore `not-here.txt` and https://example.invalid/file.txt",
        external.display()
    ));
    spi030_click(cx, &mut vctx, "send-message");
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "Open file: relative.txt"),
        "missing relative file link: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == "Open file: gone.txt"),
        "missing second parenthetical file link: {texts:?}"
    );
    assert!(!texts.iter().any(|t| t == "Open file: not-here.txt"));
    assert!(
        !texts
            .iter()
            .any(|t| t == "Open file: https://example.invalid/file.txt")
    );
    // External assertions use labeled UI controls, not private file helpers.
    let click_link = |label: &str, cx: &mut TestAppContext, vctx: &mut VisualTestContext| {
        let selector = format!("file-link-{label}");
        let bounds = vctx
            .debug_bounds(Box::leak(selector.into_boxed_str()))
            .unwrap();
        vctx.simulate_click(bounds.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, vctx);
    };
    click_link("relative.txt", cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "1 + SPI035 isolated content"),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|t| t == &format!("Resolved path: {}", cwd.join("relative.txt").display()))
    );
    assert!(texts.iter().any(|t| t == "Read-only file pane"));
    assert!(texts.iter().any(|t| t == "New file (not in HEAD)"));
    assert!(texts.iter().any(|t| t == "2 + second line ⟪no newline⟫"));
    vctx.simulate_input("MUST NOT EDIT");
    settle_for_a11y(cx, &mut vctx);
    assert_eq!(
        std::fs::read_to_string(cwd.join("relative.txt")).unwrap(),
        "SPI035 isolated content\nsecond line"
    );
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("MUST NOT EDIT"))
    );
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Read-only file pane")
    );
    click_link(external.to_str().unwrap(), cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "SPI035 outside content"),
        "{texts:?}"
    );
    assert!(texts.iter().any(|t| t
        == &format!(
            "Resolved path: {}",
            external.canonicalize().unwrap().display()
        )));
    spi030_click(cx, &mut vctx, "close-file-pane");
    click_link("gone.txt", cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| t == "1 + disappearing content ⟪no newline⟫")
    );
    assert!(
        texts
            .iter()
            .any(|t| t == &format!("Resolved path: {}", cwd.join("gone.txt").display()))
    );
    spi030_click(cx, &mut vctx, "close-file-pane");
    std::fs::remove_file(cwd.join("gone.txt")).unwrap();
    std::fs::set_permissions(
        cwd.join("private.txt"),
        std::fs::Permissions::from_mode(0o000),
    )
    .unwrap();
    for (path, error) in [
        ("gone.txt", "no longer exists"),
        ("private.txt", "Permission denied"),
    ] {
        click_link(path, cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        assert!(texts.iter().any(|t| t.contains(error)), "{path}: {texts:?}");
        assert!(
            !texts
                .iter()
                .any(|t| t == "SPI035 outside content" || t == "1 + private content ⟪no newline⟫")
        );
        spi030_click(cx, &mut vctx, "close-file-pane");
    }
    std::fs::set_permissions(
        cwd.join("private.txt"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    click_link("private.txt", cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "1 + private content ⟪no newline⟫")
    );
    assert_eq!(
        std::fs::read_to_string(&external).unwrap(),
        "SPI035 outside content"
    );
    spi030_click(cx, &mut vctx, "new-chat-project-0");
    let texts = read_a11y_texts(cx, *window);
    assert!(
        !texts
            .iter()
            .any(|t| t == "Read-only file pane" || t == "1 + private content ⟪no newline⟫")
    );
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Other chat independent draft");
    click_sidebar_item(cx, &mut vctx, "unsent-chat-0");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| t == "1 + private content ⟪no newline⟫")
    );
    assert!(!texts.iter().any(|t| t == "Other chat independent draft"));
    spi030_click(cx, &mut vctx, "close-file-pane");
    click_sidebar_item(cx, &mut vctx, "unsent-chat-1");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Other chat independent draft")
    );

    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi035_text_formats_keyboard_and_replaced_or_unsupported_targets(cx: &mut TestAppContext) {
    use std::os::unix::fs::{PermissionsExt, symlink};
    for case in [
        "long",
        "empty",
        "unicode",
        "utf8",
        "binary",
        "oversized",
        "directory",
        "fifo",
        "symlink",
        "broken-symlink",
        "unreadable",
        "prose",
        "markdown",
        "markdown-spaces",
        "parenthetical-prose",
        "parenthetical-quoted",
        "dotless",
        "spaces",
    ] {
        let fixture = DisposableFixture::create();
        let name = match case {
            "dotless" => "LICENSE",
            "spaces" | "markdown-spaces" | "parenthetical-quoted" => "space name.txt",
            _ => "probe.txt",
        };
        let path = fixture.project_dir().join(name);
        let outside = fixture.root().join("outside.txt");
        std::fs::write(&outside, "outside symlink content").unwrap();
        let long = (0..200).fold(String::new(), |mut output, i| {
            use std::fmt::Write as _;
            writeln!(output, "SPI035 scrolling line {i}").expect("writing to a String cannot fail");
            output
        });
        let (bytes, expected): (&[u8], &str) = match case {
            "long" => (long.as_bytes(), "SPI035 scrolling line 199"),
            "empty" => (b"", "(Empty file)"),
            "unicode" => (
                "Hello 🌎 · café\nNext line".as_bytes(),
                "Hello 🌎 · café\nNext line",
            ),
            "utf8" => (&[0xff], "not UTF-8 text"),
            "binary" => (b"a\0b", "binary data"),
            "oversized" => (b"", "4 MiB limit"),
            "directory" | "fifo" => (b"was regular", "not a regular file"),
            "broken-symlink" => (b"", "no longer exists"),
            "symlink" => (b"", "outside symlink content"),
            "unreadable" => (b"restricted", "Permission denied"),
            _ => (b"exact path content", "exact path content"),
        };
        if matches!(case, "symlink" | "broken-symlink") {
            symlink(&outside, &path).unwrap();
        } else {
            std::fs::write(&path, bytes).unwrap();
        }
        if case == "oversized" {
            std::fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .unwrap()
                .set_len(4 * 1024 * 1024 + 1)
                .unwrap();
        }
        if case == "unreadable" {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        let reference = match case {
            "prose" => format!("Don't forget {name}; don't hide it."),
            "markdown" | "markdown-spaces" => format!("See [source]({name})"),
            "parenthetical-prose" => format!("Open (please read {name} before continuing)."),
            "parenthetical-quoted" => format!("Open (please read `{name}` before continuing)."),
            "dotless" => format!("Read {name}."),
            _ => format!("See `{name}`."),
        };
        install_inspecting_pi(&fixture, &format!("print({reference:?})"));
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        vctx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(1100.)));
        settle_for_a11y(cx, &mut vctx);
        spi030_click(cx, &mut vctx, "send-message");
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t == &format!("Open file: {name}")),
            "{case}: file must be linked before replacement"
        );
        match case {
            "directory" => {
                std::fs::remove_file(&path).unwrap();
                std::fs::create_dir(&path).unwrap();
            }
            "fifo" => {
                std::fs::remove_file(&path).unwrap();
                assert!(
                    std::process::Command::new("/usr/bin/mkfifo")
                        .arg(&path)
                        .status()
                        .unwrap()
                        .success()
                );
            }
            "broken-symlink" => {
                std::fs::remove_file(&outside).unwrap();
            }
            _ => (),
        }
        if case == "dotless" {
            let composer = vctx.debug_bounds("chat-composer").unwrap();
            vctx.simulate_click(composer.center(), gpui::Modifiers::none());
            // Thinking, model, then the actual file link.
            vctx.simulate_keystrokes("shift-tab shift-tab shift-tab enter");
            settle_for_a11y(cx, &mut vctx);
        } else {
            let selector = Box::leak(format!("file-link-{name}").into_boxed_str());
            spi030_click(cx, &mut vctx, selector);
        }
        let visible = read_a11y_texts(cx, *window);
        assert!(
            visible.iter().any(|t| t.contains(expected)),
            "{case}: expected {expected}: {visible:?}"
        );
        if case == "long" {
            let initial = vctx.debug_bounds("file-pane-text").unwrap();
            vctx.simulate_keystrokes("end");
            settle_for_a11y(cx, &mut vctx);
            let scrolled = vctx.debug_bounds("file-pane-text").unwrap();
            assert!(
                scrolled.top() < initial.top(),
                "End scrolls real file content: {initial:?} -> {scrolled:?}"
            );
            vctx.simulate_keystrokes("home");
            settle_for_a11y(cx, &mut vctx);
            let restored = vctx.debug_bounds("file-pane-text").unwrap();
            // Keyboard-visible focus adds a one-pixel border to the viewport.
            assert!((restored.top() - initial.top()).abs() <= gpui::px(1.));
        }
        if case == "symlink" {
            assert!(visible.iter().any(|t| t
                == &format!(
                    "Resolved path: {}",
                    outside.canonicalize().unwrap().display()
                )));
        }
        // Every outcome remains dismissible with no mutations to its target.
        spi030_click(cx, &mut vctx, "close-file-pane");
        if case == "unreadable" {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        if !matches!(
            case,
            "directory" | "fifo" | "broken-symlink" | "symlink" | "oversized"
        ) {
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
        }
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
    }
}

// SPI-035 extraction must not depend on surrounding text syntax. Drive both
// sent text and assistant text through production Send/render/open controls.
#[gpui::test]
async fn spi035_explicit_links_survive_all_text_contexts(cx: &mut TestAppContext) {
    let contexts = [
        ("prose", "Please open a.txt and b.txt."),
        ("parenthetical", "Open (please read a.txt and b.txt first)."),
        ("fenced", "Open these:\n```text\na.txt\nb.txt\n```"),
        ("fenced-unclosed", "Open these:\n```text\na.txt\nb.txt"),
        ("fenced-tilde", "~~~text\na.txt\nb.txt\n~~~"),
        ("list", "- a.txt\n* b.txt"),
        ("ordered-list", "1. a.txt\n2. b.txt"),
        ("inline-code", "Read `a.txt` and ``b.txt``."),
        ("quotes", "Read \"a.txt\" and 'b.txt'."),
        ("quoted-prose", "Read \"please open a.txt and b.txt\"."),
        ("quoted-multiline", "\"Read\na.txt\nb.txt\""),
        ("angle-prose", "<please open a.txt and b.txt>"),
        ("markdown", "[first](a.txt) and [second](b.txt)"),
        ("markdown-prose", "[files](please open a.txt and b.txt)"),
        ("adjacent", "a.txt,b.txt"),
        ("mixed", "Files (a.txt):\n- `b.txt`\n```text\na.txt\n```"),
        ("spaced-inline", "Read `space name.txt` and b.txt."),
        ("spaced-quotes", "Read \"space name.txt\" and b.txt."),
        ("spaced-single-quotes", "Read 'space name.txt' and b.txt."),
        ("spaced-markdown", "[source](space name.txt) and b.txt."),
        (
            "spaced-markdown-angle",
            "[source](<space name.txt>) and b.txt.",
        ),
        ("spaced-fenced", "```text\n`space name.txt`\nb.txt\n```"),
        ("spaced-parenthetical", "(read `space name.txt` and b.txt)"),
        ("literal-punctuation", "Read `trailing.txt.` and b.txt."),
        ("emphasis", "Read **a.txt** and _b.txt_."),
        ("blockquote", "> a.txt\n> b.txt"),
        ("checklist", "- [ ] a.txt\n- [x] b.txt"),
        (
            "spaced-emphasis",
            "Read **`space name.txt`** and **b.txt**.",
        ),
        ("nested-markdown", "[source](probe(1).txt) and b.txt."),
    ];
    for (context, reference) in contexts {
        for sent in [false, true] {
            let fixture = DisposableFixture::create();
            for name in [
                "a.txt",
                "b.txt",
                "space name.txt",
                "space",
                "name.txt",
                "trailing.txt.",
                "probe(1).txt",
            ] {
                std::fs::write(
                    fixture.project_dir().join(name),
                    format!("Contents of {name}"),
                )
                .unwrap();
            }
            let response = if sent {
                "No paths in this answer."
            } else {
                reference
            };
            install_inspecting_pi(&fixture, &format!("print({response:?})"));
            let launch =
                isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
            let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
            vctx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(1100.)));
            settle_for_a11y(cx, &mut vctx);
            if sent {
                let composer = vctx.debug_bounds("chat-composer").unwrap();
                vctx.simulate_click(composer.center(), gpui::Modifiers::none());
                vctx.simulate_keystrokes("cmd-a");
                vctx.simulate_input(reference);
            }
            spi030_click(cx, &mut vctx, "send-message");
            let texts = read_a11y_texts(cx, *window);
            let first = if context.starts_with("spaced-") {
                "space name.txt"
            } else if context == "literal-punctuation" {
                "trailing.txt."
            } else if context == "nested-markdown" {
                "probe(1).txt"
            } else {
                "a.txt"
            };
            for name in [first, "b.txt"] {
                assert!(
                    texts.iter().any(|t| t == &format!("Open file: {name}")),
                    "{context} sent={sent}: missing {name}: {texts:?}"
                );
                let selector = Box::leak(format!("file-link-{name}").into_boxed_str());
                spi030_click(cx, &mut vctx, selector);
                let opened = read_a11y_texts(cx, *window);
                assert!(
                    opened.iter().any(|t| t == &format!("Contents of {name}")),
                    "{context} sent={sent}: {opened:?}"
                );
                assert!(
                    opened.iter().any(|t| t
                        == &format!(
                            "Resolved path: {}",
                            fixture
                                .project_dir()
                                .join(name)
                                .canonicalize()
                                .unwrap()
                                .display()
                        )),
                    "{context} sent={sent}: {opened:?}"
                );
                spi030_click(cx, &mut vctx, "close-file-pane");
            }
            assert!(
                !texts
                    .iter()
                    .any(|t| t == "Open file: space" || t == "Open file: name.txt"),
                "{context}: quoted filename must not link fragments: {texts:?}"
            );
            window.update(cx, |_, w, _| w.remove_window()).unwrap();
            cx.run_until_parked();
        }
    }
}

// SPI-036: production Send -> validated tool lifecycle -> existing file pane.
// This controlled RPC boundary is not a claim about actual Pi execution.
#[gpui::test]
async fn spi036_successful_reported_paths_open_live_contents_in_their_chat(
    cx: &mut TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt;
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("pi"), include_str!("../support/spi036_rpc.py")).unwrap();
    std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let launch = isolated_pi_environment(&fixture, bin.into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(1400.)));
    settle_for_a11y(cx, &mut vctx);
    let cwd = effective_path(cx, &window);
    for name in [
        "edited.txt",
        "failed.txt",
        "read.txt",
        "custom.txt",
        "prose.txt",
        "incomplete.txt",
    ] {
        std::fs::write(cwd.join(name), "before").unwrap();
    }
    std::fs::write(
        fixture.project_dir().join("edited.txt"),
        "WRONG parent content",
    )
    .unwrap();
    spi030_click(cx, &mut vctx, "send-message");
    let texts = read_a11y_texts(cx, *window);
    assert_eq!(
        texts
            .iter()
            .filter(|t| t.starts_with("Open file:"))
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        4,
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|t| t == "Open file: removed-before-render.txt")
    );
    let external = fixture.root().join("outside file.txt");
    for name in [
        "created [one].txt",
        "edited.txt",
        external.to_str().unwrap(),
    ] {
        assert!(
            texts.iter().any(|t| t == &format!("Open file: {name}")),
            "missing confirmed tool file link {name}: {texts:?}"
        );
    }
    for name in [
        "failed.txt",
        "read.txt",
        "custom.txt",
        "prose.txt",
        "incomplete.txt",
    ] {
        assert!(
            !texts.iter().any(|t| t == &format!("Open file: {name}")),
            "{texts:?}"
        );
    }
    // Live reads on activation, not tool arguments/results cached as contents.
    std::fs::write(cwd.join("created [one].txt"), "SPI036 live created update").unwrap();
    for (name, path, expected) in [
        (
            "created [one].txt",
            cwd.join("created [one].txt"),
            "SPI036 live created update",
        ),
        ("edited.txt", cwd.join("edited.txt"), "SPI036 edited after"),
        (
            external.to_str().unwrap(),
            external.clone(),
            "SPI036 absolute",
        ),
    ] {
        let selector = Box::leak(format!("file-link-{name}").into_boxed_str());
        // Scroll the production transcript to keep a link inside its viewport.
        let transcript = vctx.debug_bounds("chat-transcript").unwrap();
        let target = vctx.debug_bounds(selector).unwrap();
        vctx.simulate_event(gpui::ScrollEvent {
            position: transcript.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(
                gpui::px(0.),
                transcript.center().y - target.center().y,
            )),
            modifiers: gpui::Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        settle_for_a11y(cx, &mut vctx);
        spi030_click(cx, &mut vctx, selector);
        let opened = read_a11y_texts(cx, *window);
        assert_eq!(
            opened
                .iter()
                .filter(|t| *t == "Read-only file pane")
                .count(),
            1,
            "{opened:?}"
        );
        let visible = if path.starts_with(&cwd) {
            assert!(
                opened.iter().any(|t| t == "New file (not in HEAD)"),
                "{opened:?}"
            );
            format!("1 + {expected} ⟪no newline⟫")
        } else {
            expected.to_owned()
        };
        assert!(opened.iter().any(|t| t == &visible), "{opened:?}");
        assert!(opened.iter().any(|t| t == &format!("Resolved path: {}", path.canonicalize().unwrap().display())), "{opened:?}");
        assert!(!opened.iter().any(|t| t == "WRONG parent content"));
        spi030_click(cx, &mut vctx, "close-file-pane");
    }
    spi030_click(cx, &mut vctx, "file-link-removed-before-render.txt");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("no longer exists"))
    );
    spi030_click(cx, &mut vctx, "close-file-pane");
    std::fs::remove_file(cwd.join("created [one].txt")).unwrap();
    spi030_click(cx, &mut vctx, "file-link-created [one].txt");
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.contains("no longer exists"))
    );
    spi030_click(cx, &mut vctx, "new-chat-project-0");
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t.starts_with("Open file:") || t == "Read-only file pane")
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi036_saved_successful_tool_targets_use_current_files_and_keyboard_links(
    cx: &mut TestAppContext,
) {
    // Saved reports use the same production link/open action as live reports.
    // Node path.resolve is lexical, unlike filesystem canonicalize through `..`.
    for case in [
        "plain",
        "symlink-parent",
        "missing-parent",
        "absolute-parent",
        "root-and-dots",
    ] {
        let fixture = DisposableFixture::create();
        let file = fixture.project_dir().join("saved file.txt");
        let candidate = match case {
            "plain" => "saved file.txt".to_owned(),
            "symlink-parent" => "link/../saved file.txt".to_owned(),
            "missing-parent" => "missing/../saved file.txt".to_owned(),
            "absolute-parent" => {
                format!("{}/link/../saved file.txt", fixture.project_dir().display())
            }
            "root-and-dots" => format!(
                "/../../{}/missing/.././saved file.txt//",
                fixture.project_dir().strip_prefix("/").unwrap().display()
            ),
            _ => unreachable!(),
        };
        let outside = fixture.root().join("outside");
        std::fs::create_dir_all(outside.join("deep")).unwrap();
        std::fs::write(
            outside.join("saved file.txt"),
            "WRONG symlink-parent contents",
        )
        .unwrap();
        std::os::unix::fs::symlink(outside.join("deep"), fixture.project_dir().join("link"))
            .unwrap();
        assert!(!fixture.project_dir().join("missing").exists());
        let history = install_spi031_history(&fixture);
        let mut entries: Vec<serde_json::Value> = std::fs::read_to_string(&history)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        for entry in &mut entries {
            if entry["message"]["role"] == "assistant" {
                for block in entry["message"]["content"].as_array_mut().unwrap() {
                    if block["type"] == "toolCall" {
                        block["name"] = "edit".into();
                        block["arguments"] = serde_json::json!({"path":candidate, "edits":[{"oldText":"old", "newText":"new"}]});
                    }
                }
            }
            if entry["message"]["role"] == "toolResult" {
                entry["message"]["toolName"] = "edit".into();
                // Deliberately no path in output; exact target comes from the
                // correlated tool execution, not a result-text guess.
                entry["message"]["content"] =
                    serde_json::json!([{"type":"text", "text":"Completed edit"}]);
            }
        }
        std::fs::write(&history, crate::shared::fixture_jsonl(&entries)).unwrap();
        let original = std::fs::read(&history).unwrap();
        std::fs::write(&file, "SPI036 live saved-file contents").unwrap();
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        vctx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(1100.)));
        open_session_chooser(cx, &mut vctx);
        spi030_click(cx, &mut vctx, "open-resume-0");
        spi030_click(cx, &mut vctx, "confirm-resume");
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts
                .iter()
                .any(|t| t == &format!("Open file: {candidate}")),
            "{texts:?}"
        );
        let selector = Box::leak(format!("file-link-{candidate}").into_boxed_str());
        spi030_click(cx, &mut vctx, selector);
        let opened = read_a11y_texts(cx, *window);
        assert!(
            opened
                .iter()
                .any(|t| t == "SPI036 live saved-file contents"),
            "case {case}: {opened:?}"
        );
        let resolved = format!("Resolved path: {}", file.canonicalize().unwrap().display());
        assert!(
            opened.iter().any(|t| t == &resolved),
            "case {case}: {opened:?}"
        );
        assert_eq!(
            std::fs::read_to_string(outside.join("saved file.txt")).unwrap(),
            "WRONG symlink-parent contents"
        );
        spi030_click(cx, &mut vctx, "close-file-pane");
        // Mouse focus stays on Close's prior position; focus the preceding tool
        // toggle then use the production Tab/Enter path into its adjacent link.
        spi030_click(cx, &mut vctx, "tool-toggle-2");
        vctx.simulate_keystrokes("tab enter");
        settle_for_a11y(cx, &mut vctx);
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t == "SPI036 live saved-file contents"),
            "case {case}: {:?}",
            read_a11y_texts(cx, *window)
        );
        assert_eq!(std::fs::read(&history).unwrap(), original);
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
    }
}

#[gpui::test]
async fn spi036_saved_unverified_results_do_not_confirm_file_changes(cx: &mut TestAppContext) {
    for invalid in ["missing-status", "wrong-tool"] {
        let fixture = DisposableFixture::create();
        let history = install_spi031_history(&fixture);
        let entries: Vec<serde_json::Value> = std::fs::read_to_string(&history)
            .unwrap()
            .lines()
            .map(|line| {
                let mut entry: serde_json::Value = serde_json::from_str(line).unwrap();
                if entry["message"]["role"] == "assistant" {
                    for block in entry["message"]["content"].as_array_mut().unwrap() {
                        if block["type"] == "toolCall" {
                            block["name"] = "write".into();
                        }
                    }
                }
                if entry["message"]["role"] == "toolResult" {
                    entry["message"]["toolName"] = "write".into();
                    if invalid == "missing-status" {
                        entry["message"].as_object_mut().unwrap().remove("isError");
                    } else {
                        entry["message"]["toolName"] = "read".into();
                    }
                }
                entry
            })
            .collect();
        std::fs::write(&history, crate::shared::fixture_jsonl(&entries)).unwrap();
        let original = std::fs::read(&history).unwrap();
        std::fs::write(
            fixture.project_dir().join("marker.txt"),
            "not a confirmed changed file",
        )
        .unwrap();
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        open_session_chooser(cx, &mut vctx);
        spi030_click(cx, &mut vctx, "open-resume-0");
        spi030_click(cx, &mut vctx, "confirm-resume");
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts
                .iter()
                .any(|t| t.contains("Could not open Pi session")),
            "{invalid}: {texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t.starts_with("Open file:")),
            "{invalid}: {texts:?}"
        );
        assert_eq!(std::fs::read(&history).unwrap(), original);
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
    }
}

// SPI-037: real Git/index/worktrees, production transcript Open file action;
// only the Pi response is scripted. Assert rendered contents, not diff helpers.
fn spi037_git(path: &std::path::Path, args: &[&str]) -> String {
    let output = std::process::Command::new("/usr/bin/git")
        .arg("-C")
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[gpui::test]
async fn selected_chat_file_diff_keeps_both_sides_visible_and_header_fixed(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    let long_line = format!(
        "{} {}",
        "unbroken_identifier".repeat(30),
        "long_code_identifier ".repeat(30)
    );
    std::fs::write(
        fixture.project_dir().join("selected.txt"),
        format!("{long_line}old\nnext line\n"),
    )
    .unwrap();
    std::fs::write(
        fixture.project_dir().join("other.txt"),
        "unselected baseline\n",
    )
    .unwrap();
    fixture_git(&fixture, &["add", "."]);
    fixture_git(&fixture, &["commit", "-m", "Selected diff fixture"]);
    install_inspecting_pi(&fixture, "print('Open selected.txt and other.txt')");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(1100.)));
    settle_for_a11y(cx, &mut vctx);
    let cwd = effective_path(cx, &window);
    std::fs::write(
        cwd.join("selected.txt"),
        format!("{long_line}new\nnext line\n"),
    )
    .unwrap();
    std::fs::write(cwd.join("other.txt"), "UNSELECTED FILE CHANGE\n").unwrap();
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Show the two files");
    spi030_click(cx, &mut vctx, "send-message");
    assert!(
        vctx.debug_bounds("file-pane-content").is_none(),
        "mentioning a file must not open it"
    );
    spi030_click(cx, &mut vctx, "file-link-selected.txt");
    for width in [1600., 960., 1200., 1920.] {
        vctx.simulate_resize(gpui::size(gpui::px(width), gpui::px(1100.)));
        settle_for_a11y(cx, &mut vctx);
        let chat = vctx.debug_bounds("chat-workspace").unwrap();
        let pane = vctx.debug_bounds("file-pane").unwrap();
        assert!(
            (chat.size.width - pane.size.width).abs() <= gpui::px(1.),
            "chat and diff must split the workspace equally at {width}px: {chat:?}, {pane:?}"
        );
        assert!((chat.right() - pane.left()).abs() <= gpui::px(1.));
        let viewport = vctx.debug_bounds("file-pane-content").unwrap();
        let row = vctx.debug_bounds("working-change-row-0").unwrap();
        let left = vctx.debug_bounds("head-cell-0").unwrap();
        let right = vctx.debug_bounds("disk-cell-0").unwrap();
        assert!(
            (left.size.width - right.size.width).abs() <= gpui::px(2.),
            "revisions must have equal column widths"
        );
        assert_eq!(
            left.top(),
            right.top(),
            "wrapped revisions must start on the same row"
        );
        assert_eq!(
            left.bottom(),
            right.bottom(),
            "wrapped revisions must share row height"
        );
        assert!((left.right() - right.left()).abs() <= gpui::px(1.));
        assert!(
            row.left() >= viewport.left() - gpui::px(1.)
                && row.right() <= viewport.right() + gpui::px(1.),
            "both diff columns must fit inside the viewport at {width}px: {row:?}, {viewport:?}"
        );
    }
    let texts = read_a11y_texts(cx, *window);
    assert!(texts.iter().any(|t| t == &format!("1 + {long_line}new")));
    assert!(!texts.iter().any(|t| t.contains("UNSELECTED FILE CHANGE")));
    let row = vctx
        .debug_bounds("working-change-row-0")
        .expect("first diff row");
    assert!(
        row.size.height > gpui::px(30.),
        "long code must wrap within its half instead of pushing the other side offscreen: {row:?}"
    );
    let header = vctx
        .debug_bounds("file-pane-header")
        .expect("visible selected file header");
    let content = vctx.debug_bounds("file-pane-content").unwrap();
    assert!(header.size.height > gpui::px(0.) && header.bottom() <= content.top());
    assert!(
        header.size.height <= gpui::px(28.),
        "the header should contain just the filename and close icon"
    );
    assert!(
        (content.top() - header.bottom() - gpui::px(8.)).abs() <= gpui::px(1.),
        "diff must start directly below the compact header, without metadata rows"
    );

    let close = vctx.debug_bounds("close-file-pane").unwrap();
    assert!(
        header.contains(&close.center()),
        "close control must be inside the header's top-right corner"
    );
    assert!((header.right() - close.right()).abs() <= gpui::px(1.));
    assert!(
        close.size.width <= gpui::px(32.) && close.size.height <= gpui::px(32.),
        "close control must be an icon-sized button"
    );

    vctx.simulate_keystrokes("right");
    settle_for_a11y(cx, &mut vctx);
    let scrolled = vctx.debug_bounds("working-change-row-0").unwrap();
    assert!(
        (scrolled.origin.x - row.origin.x).abs() <= gpui::px(1.),
        "horizontal input must not push either diff column out of view"
    );
    assert_eq!(
        vctx.debug_bounds("file-pane-header").unwrap(),
        header,
        "the selected file header must stay fixed while scrolling"
    );
    spi030_click(cx, &mut vctx, "file-link-other.txt");
    let texts = read_a11y_texts(cx, *window);
    assert!(texts.iter().any(|t| t == "1 + UNSELECTED FILE CHANGE"));
    assert!(
        !texts.iter().any(|t| t == &format!("1 + {long_line}new")),
        "selecting another file replaces the displayed diff"
    );
    let split_chat = vctx.debug_bounds("chat-workspace").unwrap();
    spi030_click(cx, &mut vctx, "close-file-pane");
    assert!(vctx.debug_bounds("file-pane-content").is_none());
    let full_chat = vctx.debug_bounds("chat-workspace").unwrap();
    assert!(
        (full_chat.size.width - split_chat.size.width * 2.).abs() <= gpui::px(1.),
        "closing the diff must return the full workspace to chat"
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
}

#[gpui::test]
async fn spi037_head_to_disk_net_changes_ignore_index_and_stay_with_each_worktree(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    let relative = "nested/compare.txt";
    std::fs::create_dir(fixture.project_dir().join("nested")).unwrap();
    let baseline = "first HEAD\nretained\nlast HEAD\n";
    std::fs::write(fixture.project_dir().join(relative), baseline).unwrap();
    fixture_git(&fixture, &["add", relative]);
    fixture_git(&fixture, &["commit", "-m", "Disposable SPI037 baseline"]);
    install_inspecting_pi(&fixture, "print('Open nested/compare.txt')");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(1100.)));
    settle_for_a11y(cx, &mut vctx);
    let cwd_a = effective_path(cx, &window);
    let path_a = cwd_a.join(relative);
    std::fs::write(&path_a, "first STAGED\nretained\nlast HEAD\n").unwrap();
    spi037_git(&cwd_a, &["add", relative]);
    std::fs::write(&path_a, "first STAGED\nretained\nlast UNSTAGED\n").unwrap();
    let index = spi037_git(&cwd_a, &["show", ":nested/compare.txt"]);
    let head = spi037_git(&cwd_a, &["rev-parse", "HEAD"]);
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Open nested/compare.txt");
    spi030_click(cx, &mut vctx, "send-message");
    spi030_click(cx, &mut vctx, "file-link-nested/compare.txt");
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "Working tree changes"),
        "{texts:?}"
    );
    for value in [
        "1 − first HEAD",
        "1 + first STAGED",
        "3 − last HEAD",
        "3 + last UNSTAGED",
        "HEAD",
        "On disk",
    ] {
        assert!(
            texts.iter().any(|t| t == value),
            "missing {value}: {texts:?}"
        );
    }
    assert!(
        texts
            .iter()
            .any(|t| t == &format!("Baseline: HEAD {}", head.trim()))
    );
    // Reversing the staged edit on disk yields no net changes (index still dirty).
    spi030_click(cx, &mut vctx, "close-file-pane");
    std::fs::write(&path_a, baseline).unwrap();
    spi030_click(cx, &mut vctx, "file-link-nested/compare.txt");
    let texts = read_a11y_texts(cx, *window);
    assert!(texts.iter().any(|t| t == baseline), "{texts:?}");
    assert!(!texts.iter().any(|t| t.contains("STAGED")));
    assert!(!texts.iter().any(|t| t == "Working tree changes"));
    assert_eq!(spi037_git(&cwd_a, &["show", ":nested/compare.txt"]), index);
    // Open the equivalent relative path through a second chat/worktree.
    std::fs::write(&path_a, "first WORKTREE A\nretained\nlast HEAD\n").unwrap();
    spi030_click(cx, &mut vctx, "file-link-nested/compare.txt");
    spi030_click(cx, &mut vctx, "new-chat-project-0");
    let cwd_b = effective_path(cx, &window);
    assert_ne!(cwd_a, cwd_b);
    std::fs::write(
        cwd_b.join(relative),
        "first WORKTREE B\nretained\nlast HEAD\n",
    )
    .unwrap();
    // B's baseline is different too, not the parent's or A's HEAD.
    spi037_git(&cwd_b, &["add", relative]);
    spi037_git(
        &cwd_b,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "Disposable B baseline",
        ],
    );
    std::fs::write(cwd_b.join(relative), "first B DISK\nretained\nlast HEAD\n").unwrap();
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Open nested/compare.txt");
    spi030_click(cx, &mut vctx, "send-message");
    spi030_click(cx, &mut vctx, "file-link-nested/compare.txt");
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "1 − first WORKTREE B"),
        "{texts:?}"
    );
    assert!(texts.iter().any(|t| t == "1 + first B DISK"), "{texts:?}");
    assert!(!texts.iter().any(|t| t.contains("WORKTREE A")));
    click_sidebar_item(cx, &mut vctx, "unsent-chat-0");
    settle_for_a11y(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "1 + first WORKTREE A"),
        "{texts:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|t| t.contains("WORKTREE B") || t.contains("B DISK"))
    );
    assert_eq!(spi037_git(&cwd_a, &["show", ":nested/compare.txt"]), index);
    assert_eq!(
        std::fs::read_to_string(fixture.project_dir().join(relative)).unwrap(),
        baseline
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi037_literal_paths_newlines_large_baselines_and_unavailable_baselines(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    let large_prefix = (0..6000).fold(String::new(), |mut output, i| {
        use std::fmt::Write as _;
        writeln!(output, "retained line {i}").expect("writing to a String cannot fail");
        output
    });
    let cases: Vec<(&str, Vec<u8>, String, &str, bool)> = vec![
        (
            "newline.txt",
            b"same\n".to_vec(),
            "same".into(),
            "1 + same ⟪no newline⟫",
            true,
        ),
        (
            "crlf.txt",
            b"same\r\n".to_vec(),
            "same\n".into(),
            "1 − same␍",
            true,
        ),
        (
            "odd [*].txt",
            b"literal HEAD\n".to_vec(),
            "literal disk\n".into(),
            "1 − literal HEAD",
            true,
        ),
        (
            "large.txt",
            format!("{large_prefix}large HEAD tail\n").into_bytes(),
            format!("{large_prefix}large disk tail\n"),
            "6001 − large HEAD tail",
            true,
        ),
        (
            "removed-index.txt",
            b"HEAD present\n".to_vec(),
            "index absent\n".into(),
            "1 − HEAD present",
            true,
        ),
        (
            "empty.txt",
            b"delete this\n".to_vec(),
            String::new(),
            "1 − delete this",
            true,
        ),
        (
            "insert.txt",
            Vec::new(),
            "insert this\n".into(),
            "1 + insert this",
            true,
        ),
        (
            "binary.txt",
            b"binary\0HEAD".to_vec(),
            "safe disk text".into(),
            "Working tree changes unavailable: The HEAD baseline contains binary data.",
            false,
        ),
        (
            "oversize.txt",
            vec![b'x'; 4 * 1024 * 1024 + 1],
            "small disk text".into(),
            "Working tree changes unavailable: The HEAD baseline exceeds the read-only pane's 4 MiB limit.",
            false,
        ),
        (
            "invalid.txt",
            vec![0xff],
            "UTF-8 disk text".into(),
            "Working tree changes unavailable:",
            false,
        ),
        (
            "many.txt",
            "old\n".repeat(1100).into_bytes(),
            "new\n".repeat(1100),
            "Diff display limited to 1000 rows and 2000 characters per line.",
            true,
        ),
        (
            "long.txt",
            format!("{}\n", "a".repeat(2100)).into_bytes(),
            format!("{}\n", "b".repeat(2100)),
            "… [line clipped]",
            true,
        ),
    ];
    for (name, baseline, _, _, _) in &cases {
        std::fs::write(fixture.project_dir().join(name), baseline).unwrap();
        fixture_git(&fixture, &["add", "--", name]);
    }
    fixture_git(
        &fixture,
        &["commit", "-m", "Disposable SPI037 edge baselines"],
    );
    install_inspecting_pi(&fixture, "print('Ready')");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(1600.)));
    settle_for_a11y(cx, &mut vctx);
    let cwd = effective_path(cx, &window);
    for (name, _, disk, _, _) in &cases {
        std::fs::write(cwd.join(name), disk).unwrap();
    }
    spi037_git(&cwd, &["rm", "--cached", "--", "removed-index.txt"]);
    let index = spi037_git(&cwd, &["diff", "--cached", "--raw"]);
    // One user text links all targets, including an exact pathspec-like name.
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input(
        &cases
            .iter()
            .map(|(n, ..)| format!("`{n}`"))
            .collect::<Vec<_>>()
            .join(" "),
    );
    spi030_click(cx, &mut vctx, "send-message");
    for (name, _, disk, expected, has_diff) in &cases {
        // Activate the rendered production transcript link.
        let selector: &'static str = Box::leak(format!("file-link-{name}").into_boxed_str());
        spi030_click(cx, &mut vctx, selector);
        let texts = read_a11y_texts(cx, *window);
        assert!(
            texts.iter().any(|t| t.contains(expected)),
            "missing {expected} for {name}"
        );
        assert_eq!(
            texts.iter().any(|t| t == "Working tree changes"),
            *has_diff,
            "{name}"
        );
        assert!(
            !texts.iter().any(|t| t.contains("[Git output truncated]")),
            "{name}"
        );
        if !has_diff {
            assert!(
                texts.iter().any(|t| t == disk),
                "disk fallback missing for {name}"
            );
        }
        assert_eq!(std::fs::read_to_string(cwd.join(name)).unwrap(), *disk);
        spi030_click(cx, &mut vctx, "close-file-pane");
    }
    assert_eq!(spi037_git(&cwd, &["diff", "--cached", "--raw"]), index);
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

// SPI-038 drives the production Send / Open file path with actual disposable
// Git repositories. Only the external Pi text response is scripted.
#[gpui::test]
async fn spi038_untracked_is_new_and_inapplicable_diffs_show_current_contents(
    cx: &mut TestAppContext,
) {
    for variant in [
        "untracked",
        "empty-new",
        "unchanged",
        "non-git",
        "no-git",
        "unborn",
        "external-non-git",
        "nested-unborn",
    ] {
        let fixture = DisposableFixture::create();
        let has_head = !matches!(variant, "non-git" | "unborn");
        let disk = if variant == "empty-new" {
            ""
        } else {
            "SPI038 current contents\nsecond line\n"
        };
        if has_head {
            dirty_git_fixture(&fixture);
        } else if variant == "unborn" {
            fixture_git(&fixture, &["init", "-b", "unborn-fixture"]);
        }
        if matches!(variant, "unchanged" | "no-git") {
            std::fs::write(fixture.project_dir().join("visible.txt"), disk).unwrap();
            fixture_git(&fixture, &["add", "visible.txt"]);
            fixture_git(&fixture, &["commit", "-m", "Disposable SPI038 baseline"]);
        }
        install_inspecting_pi(&fixture, "print('Ready')");
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        if variant == "no-git" {
            std::fs::remove_file(fixture.root().join("bin/git")).unwrap();
        }
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        vctx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(1100.)));
        settle_for_a11y(cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        let cwd = std::path::PathBuf::from(
            texts
                .iter()
                .find_map(|t| t.strip_prefix("Effective working path: "))
                .unwrap(),
        );
        let path = match variant {
            "external-non-git" => fixture.root().join("outside.txt"),
            "nested-unborn" => {
                let nested = cwd.join("nested-repository");
                std::fs::create_dir(&nested).unwrap();
                spi037_git(&nested, &["init", "-b", "unborn-fixture"]);
                nested.join("visible.txt")
            }
            // Literal pathspec punctuation and a new subdirectory absent in HEAD.
            "untracked" => {
                std::fs::create_dir(cwd.join("new folder")).unwrap();
                cwd.join("new folder/:(glob)*.txt")
            }
            _ => cwd.join("visible.txt"),
        };
        std::fs::write(&path, disk).unwrap();
        let index = if has_head {
            Some(spi037_git(&cwd, &["diff", "--cached", "--raw"]))
        } else {
            None
        };
        let composer = vctx.debug_bounds("chat-composer").unwrap();
        vctx.simulate_click(composer.center(), gpui::Modifiers::none());
        vctx.simulate_keystrokes("cmd-a");
        vctx.simulate_input(&format!("Open `{}`", path.display()));
        spi030_click(cx, &mut vctx, "send-message");
        let selector: &'static str =
            Box::leak(format!("file-link-{}", path.display()).into_boxed_str());
        spi030_click(cx, &mut vctx, selector);
        let texts = read_a11y_texts(cx, *window);
        let is_new = matches!(variant, "untracked" | "empty-new");
        assert_eq!(
            texts.iter().any(|t| t == "New file (not in HEAD)"),
            is_new,
            "{variant}: {texts:?}"
        );
        assert_eq!(
            texts.iter().any(|t| t == "Working tree changes"),
            is_new,
            "{variant}: {texts:?}"
        );
        if is_new {
            let head = spi037_git(&cwd, &["rev-parse", "HEAD"]);
            assert!(
                texts
                    .iter()
                    .any(|t| t == &format!("Baseline: HEAD {}", head.trim())),
                "{variant}: {texts:?}"
            );
            if !disk.is_empty() {
                assert!(
                    texts.iter().any(|t| t == "1 + SPI038 current contents"),
                    "{variant}: {texts:?}"
                );
            }
            assert!(
                !texts.iter().any(|t| t.contains("− SPI038")),
                "{variant}: {texts:?}"
            );
        } else {
            assert!(texts.iter().any(|t| t == disk), "{variant}: {texts:?}");
            assert!(
                texts.iter().any(|t| t == "Read-only file contents"),
                "{variant}: {texts:?}"
            );
            assert!(
                !texts
                    .iter()
                    .any(|t| t.starts_with("Baseline: HEAD") || t == "On disk"),
                "{variant}: {texts:?}"
            );
        }
        // Typing into the pane cannot edit the file or become a stage action.
        vctx.simulate_input("MUST_NOT_EDIT_SPI038");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), disk);
        if let Some(index) = index {
            assert_eq!(spi037_git(&cwd, &["diff", "--cached", "--raw"]), index);
        }
        eprintln!("SPI038 {variant}: new={is_new}; current contents and index preserved");
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
    }
}

// SPI-039: external filesystem changes, real Git, same production Open file
// action and visible a11y assertions. Pi text is scripted, time is controlled.
fn spi039_tick(cx: &TestAppContext, vctx: &mut VisualTestContext) {
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    settle_for_a11y(cx, vctx);
}

#[gpui::test]
async fn spi039_open_pane_refreshes_disk_head_errors_and_recovers_without_reopening(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    let baseline = "SPI039 HEAD contents\n";
    std::fs::write(fixture.project_dir().join("visible.txt"), baseline).unwrap();
    fixture_git(&fixture, &["add", "visible.txt"]);
    fixture_git(&fixture, &["commit", "-m", "Disposable SPI039 baseline"]);
    install_inspecting_pi(&fixture, "print('Ready')");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(1100.)));
    settle_for_a11y(cx, &mut vctx);
    let cwd = effective_path(cx, &window);
    let path = cwd.join("visible.txt");
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Open visible.txt");
    spi030_click(cx, &mut vctx, "send-message");
    spi030_click(cx, &mut vctx, "file-link-visible.txt");
    assert!(read_a11y_texts(cx, *window).iter().any(|t| t == baseline));

    std::fs::write(&path, "SPI039 external edit\n").unwrap();
    spi039_tick(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "1 + SPI039 external edit"),
        "{texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == "1 − SPI039 HEAD contents"),
        "{texts:?}"
    );

    // Revert disk, while leaving a different staged version in the index.
    spi037_git(&cwd, &["add", "visible.txt"]);
    let index = spi037_git(&cwd, &["show", ":visible.txt"]);
    std::fs::write(&path, baseline).unwrap();
    spi039_tick(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(texts.iter().any(|t| t == baseline), "{texts:?}");
    assert!(
        !texts
            .iter()
            .any(|t| t == "Working tree changes" || t == "On disk")
    );
    assert_eq!(spi037_git(&cwd, &["show", ":visible.txt"]), index);

    std::fs::remove_file(&path).unwrap();
    spi039_tick(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t.contains("no longer exists")),
        "{texts:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|t| t == baseline || t.contains("1 − SPI039"))
    );
    std::fs::write(&path, "SPI039 recovered\n").unwrap();
    spi039_tick(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "1 + SPI039 recovered"),
        "{texts:?}"
    );
    assert!(!texts.iter().any(|t| t.contains("no longer exists")));

    // Updating only HEAD must also clear the diff (disk metadata unchanged).
    spi037_git(&cwd, &["add", "visible.txt"]);
    spi037_git(
        &cwd,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "Recovered baseline",
        ],
    );
    spi039_tick(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(texts.iter().any(|t| t == "SPI039 recovered\n"), "{texts:?}");
    assert!(!texts.iter().any(|t| t == "Working tree changes"));
    for (bytes, error) in [
        (&b"binary\0"[..], "binary data"),
        (&b"\xff"[..], "not UTF-8"),
    ] {
        std::fs::write(&path, bytes).unwrap();
        spi039_tick(cx, &mut vctx);
        let texts = read_a11y_texts(cx, *window);
        assert!(texts.iter().any(|t| t.contains(error)), "{texts:?}");
        assert!(
            !texts
                .iter()
                .any(|t| t == "SPI039 recovered\n" || t == "Working tree changes")
        );
    }
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    spi039_tick(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t.contains("not a regular file")),
        "{texts:?}"
    );
    std::fs::remove_dir(&path).unwrap();
    // Atomic replacement (as used by editors), with same-length content.
    std::fs::write(cwd.join("replacement"), "SPI039 replaced!\n").unwrap();
    std::fs::rename(cwd.join("replacement"), &path).unwrap();
    spi039_tick(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "1 + SPI039 replaced!"),
        "{texts:?}"
    );
    assert!(!texts.iter().any(|t| t.contains("not a regular file")));
    assert_eq!(
        std::fs::read_to_string(fixture.project_dir().join("visible.txt")).unwrap(),
        baseline
    );
    // Refresh never steals or replaces pane focus: Escape still closes it.
    vctx.simulate_keystrokes("escape");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        !read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Read-only file pane")
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi039_refresh_stays_with_chat_worktree_and_original_link_and_stops_on_close(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    dirty_git_fixture(&fixture);
    std::fs::write(
        fixture.project_dir().join("visible.txt"),
        "SPI039 baseline\n",
    )
    .unwrap();
    fixture_git(&fixture, &["add", "visible.txt"]);
    fixture_git(
        &fixture,
        &["commit", "-m", "Disposable SPI039 context baseline"],
    );
    install_inspecting_pi(&fixture, "print('Ready')");
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(1100.)));
    settle_for_a11y(cx, &mut vctx);
    let cwd_a = effective_path(cx, &window);
    let path_a = cwd_a.join("visible.txt");
    // The requested path, not the first canonical target, must be re-read.
    let link = cwd_a.join("linked.txt");
    std::os::unix::fs::symlink(&path_a, &link).unwrap();
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_keystrokes("cmd-a");
    vctx.simulate_input("Open visible.txt linked.txt");
    spi030_click(cx, &mut vctx, "send-message");
    spi030_click(cx, &mut vctx, "file-link-linked.txt");
    std::fs::write(cwd_a.join("alternate.txt"), "SPI039 symlink retarget\n").unwrap();
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(cwd_a.join("alternate.txt"), &link).unwrap();
    spi039_tick(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "1 + SPI039 symlink retarget"),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|t| t == &format!("Resolved path: {}", cwd_a.join("alternate.txt").display()))
    );
    // Switching the file cancels the previous refresh loop.
    spi030_click(cx, &mut vctx, "file-link-visible.txt");
    spi030_click(cx, &mut vctx, "new-chat-project-0");
    let cwd_b = effective_path(cx, &window);
    assert_ne!(cwd_a, cwd_b);
    let path_b = cwd_b.join("visible.txt");
    std::fs::write(&path_b, "SPI039 worktree B\n").unwrap();
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("Open visible.txt");
    spi030_click(cx, &mut vctx, "send-message");
    spi030_click(cx, &mut vctx, "file-link-visible.txt");
    std::fs::write(&path_a, "SPI039 worktree A while hidden\n").unwrap();
    std::fs::write(&path_b, "SPI039 worktree B refreshed\n").unwrap();
    spi039_tick(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts.iter().any(|t| t == "1 + SPI039 worktree B refreshed"),
        "{texts:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|t| t.contains("worktree A") || t.contains("symlink retarget"))
    );
    click_sidebar_item(cx, &mut vctx, "unsent-chat-0");
    spi039_tick(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        texts
            .iter()
            .any(|t| t == "1 + SPI039 worktree A while hidden"),
        "{texts:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|t| t.contains("worktree B") || t.contains("symlink retarget"))
    );
    spi030_click(cx, &mut vctx, "close-file-pane");
    std::fs::remove_file(path_a).unwrap();
    spi039_tick(cx, &mut vctx);
    let texts = read_a11y_texts(cx, *window);
    assert!(
        !texts
            .iter()
            .any(|t| t == "Read-only file pane" || t.contains("no longer exists"))
    );
    window.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}
