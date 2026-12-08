//! A plain text that appears after an action, an error or a toast, has no
//! ref and so is not in the interactive delta: the reply names it apart.

mod support;

use support::{Run, TestEnv, ref_of};

fn act(env: &TestEnv, args: &[&str]) -> Run {
    env.cli_env(args, &[("MOBIPILOT_NO_DELTA", "0")])
}

/// The fixture app open on its Login tab, with the session's delta baseline
/// taken by the click that opened it.
fn login() -> TestEnv {
    let env = TestEnv::start("android");
    let listing = env.cli(&["snapshot", "-i"]).ok().stdout;
    let fixture = ref_of(&listing, "launcher-fixture");
    act(&env, &["click", &fixture]).ok();
    env
}

#[test]
fn a_failed_login_names_its_error_and_the_next_click_names_nothing() {
    let env = login();
    let run = act(&env, &["click", "#login-submit"]).ok();
    assert!(
        run.stdout.contains("new text: \"Invalid credentials\""),
        "{}",
        run.stdout
    );
    let again = act(&env, &["click", "#login-submit"]).ok();
    assert!(!again.stdout.contains("new text"), "{}", again.stdout);
}

#[test]
fn typed_text_is_not_new_text() {
    let env = login();
    let run = act(&env, &["fill", "#login-username", "alice"]).ok();
    assert!(!run.stdout.contains("new text"), "{}", run.stdout);
}

#[test]
fn the_json_reply_carries_new_text_under_after() {
    let env = login();
    let reply = act(&env, &["click", "--json", "#login-submit"]).ok().json();
    assert_eq!(
        reply["data"]["after"]["newText"],
        serde_json::json!(["Invalid credentials"]),
        "{reply}"
    );
}

#[test]
fn a_batch_names_what_its_last_step_brought_not_the_screen_it_opened() {
    let env = TestEnv::start("android");
    env.cli(&["snapshot", "-i"]).ok();
    let run = env
        .cli_env(
            &[
                "batch",
                "click #launcher-fixture",
                "fill #login-username alice",
                "fill #login-password wrong",
                "click #login-submit",
            ],
            &[("MOBIPILOT_NO_DELTA", "0")],
        )
        .ok();
    assert_eq!(run.stdout.matches("new text").count(), 1, "{}", run.stdout);
    assert!(
        run.stdout.contains("new text: \"Invalid credentials\"\n"),
        "{}",
        run.stdout
    );
}
