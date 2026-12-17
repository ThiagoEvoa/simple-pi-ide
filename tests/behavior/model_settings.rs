//! `model_settings` capability scenarios — SPI-063 module split of tests/behavior.rs.
//!
//! Test names keep their pre-split names; the module path is added
//! by the entry point's `mod` declaration.

use crate::shared::install_spi026_profile;
use crate::shared::install_spi028_boundary;
use crate::shared::isolated_pi_environment;
use crate::shared::open_readiness_composer;
use crate::shared::read_a11y_texts;
use crate::shared::settle_for_a11y;
use crate::shared::spi026_profile;
use crate::support::DisposableFixture;
use gpui::TestAppContext;

#[gpui::test]
async fn spi026_new_chat_inspects_pi_defaults_and_send_shows_actual_revalidated_session(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    install_spi026_profile(&fixture, spi026_profile());
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let initial = read_a11y_texts(cx, *window);
    for expected in [
        "Next prompt model: profile-provider/distinct-default",
        "Next thinking: high",
    ] {
        assert!(initial.iter().any(|t| t == expected), "{initial:?}");
    }
    assert!(!fixture.root().join("inbox.json").exists());
    vctx.simulate_keystrokes("cmd-i");
    settle_for_a11y(cx, &mut vctx);
    let offered = read_a11y_texts(cx, *window);
    for expected in [
        "Available models (Pi)",
        "profile-provider/other-option",
        "profile-provider/distinct-default",
        "Available thinking levels (Pi)",
        "off",
        "high",
    ] {
        assert!(offered.iter().any(|t| t == expected), "{offered:?}");
    }
    assert!(!offered.iter().any(|t| t.contains("Recommended")));
    // Change the external profile, not an IDE picker. Send must report the
    // session it actually starts, rather than keep its earlier preview label.
    let mut profile = spi026_profile();
    profile["state"]["model"]["id"] = serde_json::json!("other-option");
    profile["state"]["thinkingLevel"] = serde_json::json!("off");
    install_spi026_profile(&fixture, profile.clone());
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let after = read_a11y_texts(cx, *window);
    for expected in [
        "Next prompt model: profile-provider/other-option",
        "Next thinking: off",
        "Pi response complete.",
    ] {
        assert!(after.iter().any(|t| t == expected), "{after:?}");
    }
    let inbox: serde_json::Value =
        serde_json::from_slice(&std::fs::read(fixture.root().join("inbox.json")).unwrap()).unwrap();
    assert_eq!(
        inbox,
        serde_json::json!({"message":"Keep this retry draft", "state":profile["state"]})
    );
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi026_missing_model_or_thinking_never_substitutes_or_delivers_the_draft(
    cx: &mut TestAppContext,
) {
    for missing in ["model", "thinking", "malformed"] {
        let fixture = DisposableFixture::create();
        let mut profile = spi026_profile();
        match missing {
            "model" => {
                profile["models"].as_array_mut().unwrap().pop();
            }
            "thinking" => {
                profile["levels"] = serde_json::json!(["off"]);
            }
            _ => {
                profile["broken"] = serde_json::json!(true);
            }
        }
        install_spi026_profile(&fixture, profile);
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let initial = read_a11y_texts(cx, *window);
        let expected = match missing {
            "model" => "Next prompt model unavailable: profile-provider/distinct-default",
            "thinking" => "Next thinking unavailable: high",
            _ => "Pi defaults unavailable",
        };
        assert!(
            initial.iter().any(|t| t.starts_with(expected)),
            "{initial:?}"
        );
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let after = read_a11y_texts(cx, *window);
        assert!(after.iter().any(|t| t.starts_with(expected)), "{after:?}");
        assert!(
            after.iter().any(|t| t == "Keep this retry draft"),
            "{after:?}"
        );
        assert!(
            !after
                .iter()
                .any(|t| t == "Next prompt model: profile-provider/other-option"
                    || t == "Next thinking: off"
                    || t.contains("SPI026-private-diagnostic"))
        );
        assert!(
            !fixture.root().join("inbox.json").exists(),
            "unavailable must not deliver"
        );
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
async fn spi026_choices_are_keyboard_inspectable_without_changing_defaults(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let mut profile = spi026_profile();
    let offered = profile["models"].as_array_mut().unwrap();
    for index in 0..18 {
        offered.push(
            serde_json::json!({"provider":"profile-provider", "id":format!("extra-{index}")}),
        );
    }
    install_spi026_profile(&fixture, profile);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    // Read-only diagnostics remain available without a footer disclosure.
    vctx.simulate_keystrokes("cmd-i");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Pi available choices")
    );
    vctx.simulate_keystrokes("end");
    settle_for_a11y(cx, &mut vctx);
    let viewport = vctx.debug_bounds("pi-choices").unwrap();
    let last = vctx.debug_bounds("pi-choice-23").unwrap();
    assert!(
        viewport.contains(&last.center()),
        "End exposes final offered level: {last:?}, {viewport:?}"
    );
    vctx.simulate_keystrokes("home");
    settle_for_a11y(cx, &mut vctx);
    let first = vctx.debug_bounds("pi-choice-0").unwrap();
    assert!(
        viewport.contains(&first.center()),
        "Home exposes model header"
    );
    for expected in [
        "Next prompt model: profile-provider/distinct-default",
        "Next thinking: high",
        "Keep this retry draft",
    ] {
        assert!(read_a11y_texts(cx, *window).iter().any(|t| t == expected));
    }
    assert!(!fixture.root().join("inbox.json").exists());
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi027_picker_applies_available_model_to_prompt_and_labels_response(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    install_spi027_boundary(&fixture);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let picker = vctx
        .debug_bounds("choose-next-model")
        .expect("composer must offer a model picker");
    vctx.simulate_click(picker.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let option = vctx.debug_bounds("model-option-1").unwrap();
    vctx.simulate_click(option.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Next prompt model: spi027-local/next-model")
    );
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let after = read_a11y_texts(cx, *window);
    assert!(
        !after.iter().any(|text| text.starts_with("Pi · ")),
        "answer headers show only Pi, not model/thinking metadata"
    );
    assert!(after.iter().any(|t| t == "Pi"), "{after:?}");
    let inbox: serde_json::Value = serde_json::from_slice(
        &std::fs::read(fixture.root().join("Keep this retry draft-request.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(inbox["model"], "next-model");
    assert_eq!(inbox["prompt"], "Keep this retry draft");
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

fn install_spi027_boundary(fixture: &DisposableFixture) {
    use std::os::unix::fs::PermissionsExt;
    let bin = fixture.root().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = include_str!("../support/spi027_rpc.py").replace(
        "os.environ['SPI027_CONTROL_DIR']",
        &format!("{:?}", fixture.root().to_str().unwrap()),
    );
    std::fs::write(bin.join("pi"), script).unwrap();
    std::fs::set_permissions(bin.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(fixture.root().join("Keep this retry draft-release"), "").unwrap();
}

#[gpui::test]
async fn spi027_unavailable_or_rejected_next_model_retains_draft_without_delivery(
    cx: &mut TestAppContext,
) {
    for failure in ["remove-model", "reject-model"] {
        let fixture = DisposableFixture::create();
        install_spi027_boundary(&fixture);
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let picker = vctx.debug_bounds("choose-next-model").unwrap();
        vctx.simulate_click(picker.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let option = vctx.debug_bounds("model-option-1").unwrap();
        vctx.simulate_click(option.center(), gpui::Modifiers::none());
        std::fs::write(fixture.root().join(failure), "").unwrap();
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let visible = read_a11y_texts(cx, *window);
        assert!(
            visible.iter().any(|t| t == "Keep this retry draft"),
            "{failure}: {visible:?}"
        );
        assert!(
            visible
                .iter()
                .any(|t| t.contains("Pi has no usable configured provider/model")),
            "{visible:?}"
        );
        assert!(
            !fixture
                .root()
                .join("Keep this retry draft-request.json")
                .exists()
        );
        // Retry the same captured choice after the external cause is fixed.
        std::fs::remove_file(fixture.root().join(failure)).unwrap();
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let inbox: serde_json::Value = serde_json::from_slice(
            &std::fs::read(fixture.root().join("Keep this retry draft-request.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(inbox["model"], "next-model");
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t == "Pi response complete.")
        );
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
async fn spi027_keyboard_browses_long_pi_catalog_and_only_confirm_changes_next_model(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    let mut profile = spi026_profile();
    for index in 0..20 {
        profile["models"].as_array_mut().unwrap().push(
            serde_json::json!({"provider":"profile-provider", "id":format!("extra-{index}")}),
        );
    }
    install_spi026_profile(&fixture, profile);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    vctx.simulate_keystrokes("shift-tab shift-tab space tab end");
    settle_for_a11y(cx, &mut vctx);
    let viewport = vctx.debug_bounds("model-picker").unwrap();
    let last = vctx.debug_bounds("model-option-21").unwrap();
    assert!(
        viewport.contains(&last.center()),
        "last option visible: {last:?}, {viewport:?}"
    );
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Next prompt model: profile-provider/distinct-default")
    );
    vctx.simulate_keystrokes("home");
    settle_for_a11y(cx, &mut vctx);
    assert!(viewport.contains(&vctx.debug_bounds("model-option-0").unwrap().center()));
    vctx.simulate_keystrokes("end enter");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Next prompt model: profile-provider/extra-19")
    );
    assert!(!fixture.root().join("inbox.json").exists());
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Keep this retry draft")
    );
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi027_rejected_model_on_retained_chat_retries_without_losing_conversation(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    install_spi027_boundary(&fixture);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Pi response complete.")
    );
    let picker = vctx.debug_bounds("choose-next-model").unwrap();
    vctx.simulate_click(picker.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let option = vctx.debug_bounds("model-option-1").unwrap();
    vctx.simulate_click(option.center(), gpui::Modifiers::none());
    let composer = vctx.debug_bounds("chat-composer").unwrap();
    vctx.simulate_click(composer.center(), gpui::Modifiers::none());
    vctx.simulate_input("SPI027 retry");
    std::fs::write(fixture.root().join("retry-release"), "").unwrap();
    std::fs::write(fixture.root().join("reject-model"), "").unwrap();
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert!(!fixture.root().join("retry-request.json").exists());
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "SPI027 retry")
    );
    std::fs::remove_file(fixture.root().join("reject-model")).unwrap();
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let inbox: serde_json::Value =
        serde_json::from_slice(&std::fs::read(fixture.root().join("retry-request.json")).unwrap())
            .unwrap();
    assert_eq!(inbox["model"], "next-model");
    assert_eq!(
        inbox["previous"],
        serde_json::json!(["Keep this retry draft"]),
        "retry must retain the conversation"
    );
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi027_failed_selection_keeps_latest_choices_for_explicit_recovery(
    cx: &mut TestAppContext,
) {
    for retained in [false, true] {
        for failure in ["remove-model", "reject-model"] {
            let fixture = DisposableFixture::create();
            install_spi027_boundary(&fixture);
            let launch =
                isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
            let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
            if retained {
                let send = vctx.debug_bounds("send-message").unwrap();
                vctx.simulate_click(send.center(), gpui::Modifiers::none());
                settle_for_a11y(cx, &mut vctx);
                assert!(
                    read_a11y_texts(cx, *window)
                        .iter()
                        .any(|t| t == "Pi response complete.")
                );
                let composer = vctx.debug_bounds("chat-composer").unwrap();
                vctx.simulate_click(composer.center(), gpui::Modifiers::none());
                vctx.simulate_input("SPI027 recovery");
            }
            let picker = vctx.debug_bounds("choose-next-model").unwrap();
            vctx.simulate_click(picker.center(), gpui::Modifiers::none());
            settle_for_a11y(cx, &mut vctx);
            let option = vctx.debug_bounds("model-option-1").unwrap();
            vctx.simulate_click(option.center(), gpui::Modifiers::none());
            std::fs::write(fixture.root().join(failure), "").unwrap();
            let inbox_path = fixture.root().join(if retained {
                "recovery-request.json"
            } else {
                "Keep this retry draft-request.json"
            });
            // Neither the failed Send nor its unchanged retry may substitute original.
            for _ in 0..2 {
                let send = vctx.debug_bounds("send-message").unwrap();
                vctx.simulate_click(send.center(), gpui::Modifiers::none());
                settle_for_a11y(cx, &mut vctx);
                assert!(!inbox_path.exists());
                let visible = read_a11y_texts(cx, *window);
                assert!(
                    visible
                        .iter()
                        .any(|t| t.contains("Pi has no usable configured provider/model")),
                    "{visible:?}"
                );
                assert!(
                    visible
                        .iter()
                        .any(|t| t == "Next prompt model unverified: spi027-local/next-model"),
                    "{visible:?}"
                );
                assert!(visible.iter().any(|t| t
                    == if retained {
                        "SPI027 recovery"
                    } else {
                        "Keep this retry draft"
                    }));
            }
            let picker = vctx.debug_bounds("choose-next-model").unwrap();
            vctx.simulate_click(picker.center(), gpui::Modifiers::none());
            settle_for_a11y(cx, &mut vctx);
            assert!(
                vctx.debug_bounds("model-option-0").is_some(),
                "{failure}, retained={retained}: remaining original must stay selectable"
            );
            assert_eq!(
                vctx.debug_bounds("model-option-1").is_some(),
                failure != "remove-model",
                "picker must use the latest catalog, not its preview"
            );
            let original = vctx.debug_bounds("model-option-0").unwrap();
            vctx.simulate_click(original.center(), gpui::Modifiers::none());
            // Leave the external failure in place; only an explicit user choice recovers.
            std::fs::write(fixture.root().join("recovery-release"), "").unwrap();
            let send = vctx.debug_bounds("send-message").unwrap();
            vctx.simulate_click(send.center(), gpui::Modifiers::none());
            settle_for_a11y(cx, &mut vctx);
            let inbox: serde_json::Value =
                serde_json::from_slice(&std::fs::read(inbox_path).unwrap()).unwrap();
            assert_eq!(inbox["model"], "original");
            assert_eq!(
                inbox["previous"],
                if retained {
                    serde_json::json!(["Keep this retry draft"])
                } else {
                    serde_json::json!([])
                }
            );
            let visible = read_a11y_texts(cx, *window);
            assert!(
                visible.iter().any(|t| t == "Pi response complete."),
                "{visible:?}"
            );
            assert!(
                visible
                    .iter()
                    .any(|t| t == "Next prompt model: spi027-local/original")
            );
            assert!(fixture.root().join(failure).exists());
            window
                .update(cx, |_, window, _| window.remove_window())
                .unwrap();
            cx.run_until_parked();
        }
    }
}

#[gpui::test]
async fn spi028_thinking_picker_delivers_explicit_selection(cx: &mut TestAppContext) {
    let fixture = DisposableFixture::create();
    install_spi028_boundary(&fixture);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let picker = vctx
        .debug_bounds("choose-next-thinking")
        .expect("composer must offer a next-prompt thinking picker");
    vctx.simulate_click(picker.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let high = vctx.debug_bounds("thinking-option-2").unwrap();
    vctx.simulate_click(high.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Next thinking: high")
    );
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let delivered: serde_json::Value = serde_json::from_slice(
        &std::fs::read(fixture.root().join("Keep this retry draft-request.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(delivered["thinking"], "high");
    assert_eq!(delivered["model"], "reasoner");
    assert!(read_a11y_texts(cx, *window).iter().any(|t| t == "Pi"));
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi028_model_specific_choices_keep_incompatible_intent_until_explicit_recovery(
    cx: &mut TestAppContext,
) {
    let fixture = DisposableFixture::create();
    install_spi028_boundary(&fixture);
    let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
    let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
    let picker = vctx.debug_bounds("choose-next-thinking").unwrap();
    vctx.simulate_click(picker.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    vctx.simulate_keystrokes("end");
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Next thinking: off")
    );
    vctx.simulate_keystrokes("enter");
    settle_for_a11y(cx, &mut vctx);
    let keyboard_visible = read_a11y_texts(cx, *window);
    assert!(
        keyboard_visible.iter().any(|t| t == "Next thinking: high"),
        "{keyboard_visible:?}"
    );
    let picker = vctx.debug_bounds("choose-next-model").unwrap();
    vctx.simulate_click(picker.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let plain = vctx.debug_bounds("model-option-1").unwrap();
    vctx.simulate_click(plain.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    assert!(
        read_a11y_texts(cx, *window)
            .iter()
            .any(|t| t == "Next thinking unavailable: high")
    );
    let picker = vctx.debug_bounds("choose-next-thinking").unwrap();
    vctx.simulate_click(picker.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let offered = read_a11y_texts(cx, *window);
    assert!(
        offered
            .iter()
            .any(|t| t == "Use thinking off for next prompt")
    );
    assert!(!offered.iter().any(
        |t| t == "Use thinking high for next prompt" || t == "Use thinking low for next prompt"
    ));
    // Even an explicit Send must reject the retained high intent; Pi's
    // model-switch reset to off is not permission to deliver a substitute.
    for _ in 0..2 {
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        assert!(
            !fixture
                .root()
                .join("Keep this retry draft-request.json")
                .exists()
        );
        let visible = read_a11y_texts(cx, *window);
        assert!(visible.iter().any(|t| t == "Keep this retry draft"));
        assert!(
            visible
                .iter()
                .any(|t| t.starts_with("Pi's selected thinking level is unavailable"))
        );
    }
    // Send is outside the menu, so explicitly reopen before recovering.
    let picker = vctx.debug_bounds("choose-next-thinking").unwrap();
    vctx.simulate_click(picker.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let off = vctx.debug_bounds("thinking-option-0").unwrap();
    vctx.simulate_click(off.center(), gpui::Modifiers::none());
    let send = vctx.debug_bounds("send-message").unwrap();
    vctx.simulate_click(send.center(), gpui::Modifiers::none());
    settle_for_a11y(cx, &mut vctx);
    let delivered: serde_json::Value = serde_json::from_slice(
        &std::fs::read(fixture.root().join("Keep this retry draft-request.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(delivered["model"], "plain");
    assert_eq!(delivered["thinking"], "off");
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
async fn spi028_removed_rejected_or_clamped_thinking_cannot_deliver_a_substitute_or_lose_history(
    cx: &mut TestAppContext,
) {
    for failure in ["remove-high", "reject-thinking", "clamp-thinking"] {
        let fixture = DisposableFixture::create();
        install_spi028_boundary(&fixture);
        let launch = isolated_pi_environment(&fixture, fixture.root().join("bin").into_os_string());
        let (window, mut vctx) = open_readiness_composer(cx, &fixture, launch).await;
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let picker = vctx.debug_bounds("choose-next-thinking").unwrap();
        vctx.simulate_click(picker.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let high = vctx.debug_bounds("thinking-option-2").unwrap();
        vctx.simulate_click(high.center(), gpui::Modifiers::none());
        let composer = vctx.debug_bounds("chat-composer").unwrap();
        vctx.simulate_click(composer.center(), gpui::Modifiers::none());
        vctx.simulate_input("SPI028 retry");
        std::fs::write(fixture.root().join("retry-release"), "").unwrap();
        std::fs::write(fixture.root().join(failure), "").unwrap();
        for _ in 0..2 {
            let send = vctx.debug_bounds("send-message").unwrap();
            vctx.simulate_click(send.center(), gpui::Modifiers::none());
            settle_for_a11y(cx, &mut vctx);
            let visible = read_a11y_texts(cx, *window);
            assert!(
                visible
                    .iter()
                    .any(|t| t.starts_with("Pi's selected thinking level is unavailable")),
                "{failure}: {visible:?}"
            );
            assert!(visible.iter().any(|t| t == "SPI028 retry"));
            assert!(
                visible
                    .iter()
                    .any(|t| t == "Keep this retry draft response from reasoner")
            );
            assert!(
                visible
                    .iter()
                    .any(|t| t == "Next thinking unverified: high")
            );
            assert!(
                !fixture.root().join("retry-request.json").exists(),
                "{failure}: no substitution"
            );
        }
        if failure == "remove-high" {
            // Fresh validation must supersede the now-stale support preview.
            let picker = vctx.debug_bounds("choose-next-thinking").unwrap();
            vctx.simulate_click(picker.center(), gpui::Modifiers::none());
            settle_for_a11y(cx, &mut vctx);
            assert!(
                !read_a11y_texts(cx, *window)
                    .iter()
                    .any(|t| t == "Use thinking high for next prompt")
            );
        }
        std::fs::remove_file(fixture.root().join(failure)).unwrap();
        let send = vctx.debug_bounds("send-message").unwrap();
        vctx.simulate_click(send.center(), gpui::Modifiers::none());
        settle_for_a11y(cx, &mut vctx);
        let delivered: serde_json::Value = serde_json::from_slice(
            &std::fs::read(fixture.root().join("retry-request.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(delivered["thinking"], "high");
        assert_eq!(
            delivered["previous"],
            serde_json::json!(["Keep this retry draft"])
        );
        assert!(
            read_a11y_texts(cx, *window)
                .iter()
                .any(|t| t == "Pi response complete.")
        );
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}
