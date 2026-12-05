use super::*;
use crate::compositor::hyprland::shells::{dms::SHELL as DMS, noctalia::SHELL as NOCTALIA};
use std::path::PathBuf;

fn failure(stage: &str, log: Option<&str>) -> Failure {
    Failure {
        shell: "dms".into(),
        stage: stage.into(),
        log: log.map(PathBuf::from),
        at: "2026-12-05T10:00:00Z".into(),
    }
}

#[test]
fn a_running_shell_is_running_whatever_else_is_true() {
    assert_eq!(card_label(true, true, false), "running");
    assert_eq!(card_label(true, true, true), "running");
    assert_eq!(card_label(true, false, true), "running");
}

#[test]
fn a_failed_shell_says_failed_before_it_says_whether_it_is_installed() {
    assert_eq!(card_label(false, true, true), "failed");
    // A failed install leaves the shell not installed; "failed" is the useful word.
    assert_eq!(card_label(false, false, true), "failed");
}

#[test]
fn the_three_ordinary_states_keep_their_words() {
    assert_eq!(card_label(false, true, false), "switch");
    assert_eq!(card_label(false, false, false), "not installed");
}

#[test]
fn the_tooltip_names_the_stage_and_points_to_the_log() {
    let home = Path::new("/home/tester");
    let tip = failure_tooltip(
        "Dux Shell",
        &failure("start", Some("/home/tester/.local/state/x/dms/1.log")),
        home,
    );
    assert!(tip.contains("Dux Shell"), "{tip}");
    assert!(tip.contains("stage \"start\""), "{tip}");
    assert!(tip.contains("Details: ~/.local/state/x/dms/1.log"), "{tip}");
}

#[test]
fn the_tooltip_without_a_log_does_not_invent_one() {
    let tip = failure_tooltip("DMS", &failure("install", None), Path::new("/home/tester"));
    assert!(tip.contains("stage \"install\""), "{tip}");
    assert!(!tip.contains("Details"), "{tip}");
}

#[test]
fn the_running_shell_is_shown_with_the_one_before_it() {
    let line = active_line(Some(&DMS), Some(&DMS), Some(&NOCTALIA)).unwrap();
    assert_eq!(
        line,
        format!(
            "Active: {}  ·  previous: {}",
            DMS.display_name, NOCTALIA.display_name
        )
    );
}

#[test]
fn a_state_that_disagrees_with_what_is_running_does_not_get_to_name_a_previous() {
    // Something outside the picker switched shells: "previous" would be a guess.
    let line = active_line(Some(&DMS), Some(&NOCTALIA), Some(&NOCTALIA)).unwrap();
    assert_eq!(line, format!("Active: {}", DMS.display_name));
}

#[test]
fn a_running_shell_with_no_recorded_state_is_still_shown() {
    assert_eq!(
        active_line(Some(&NOCTALIA), None, None).unwrap(),
        format!("Active: {}", NOCTALIA.display_name)
    );
}

#[test]
fn with_nothing_running_the_recorded_shell_is_the_last_one_used() {
    assert_eq!(
        active_line(None, Some(&DMS), Some(&NOCTALIA)).unwrap(),
        format!("Last used: {} (not running)", DMS.display_name)
    );
}

#[test]
fn with_nothing_to_say_there_is_no_line() {
    assert_eq!(active_line(None, None, None), None);
}

#[test]
fn a_previous_that_is_the_active_shell_is_not_repeated() {
    let line = active_line(Some(&DMS), Some(&DMS), Some(&DMS)).unwrap();
    assert_eq!(line, format!("Active: {}", DMS.display_name));
}
