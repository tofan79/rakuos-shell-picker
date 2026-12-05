//! The words the picker puts on screen about the state of a shell.
//!
//! Kept out of the widget code so they are plain functions of plain values, and
//! can be tested without a display.

use std::path::Path;

use crate::session::Failure;
use crate::shell::Shell;

/// The line under a shell's name on its card.
///
/// One answer, in order of what the user most needs to know. A shell that is
/// running is running, whatever else happened to it. A shell whose last switch
/// failed says so before it says whether it is installed, because a failed
/// install leaves it "not installed" and that is the less useful half of the
/// story. Clicking still works in every case but `running`: a failed shell is
/// exactly the one the user may want to try again.
pub fn card_label(running: bool, installed: bool, failed: bool) -> &'static str {
    if running {
        "running"
    } else if failed {
        "failed"
    } else if installed {
        "switch"
    } else {
        "not installed"
    }
}

/// The tooltip on a card whose last switch failed.
pub fn failure_tooltip(shell_name: &str, failure: &Failure, home: &Path) -> String {
    let mut text = format!(
        "Last switch to {shell_name} failed at stage \"{}\".",
        failure.stage
    );
    if let Some(log) = &failure.log {
        text.push_str(&format!(
            "\nDetails: {}",
            crate::failure_log::display_path(log, home)
        ));
    }
    text
}

/// The line above the grid: which shell is in use.
///
/// What is running is the truth, so it comes first. The recorded state adds what
/// the process list cannot say, the shell before this one, and it only does so
/// when it agrees with what is running: a state file that names a different
/// shell means something outside the picker changed it, and "previous" would be
/// a guess. With nothing running, the recorded shell is shown as the last one
/// used, which is how the picker still answers after a logout.
///
/// `None` means there is nothing worth saying and the line is hidden.
pub fn active_line(
    running: Option<&Shell>,
    recorded: Option<&Shell>,
    previous: Option<&Shell>,
) -> Option<String> {
    match (running, recorded) {
        (Some(running), recorded) => {
            let mut line = format!("Active: {}", running.display_name);
            let agrees = recorded.is_some_and(|r| r.id == running.id);
            if let Some(previous) = previous.filter(|p| agrees && p.id != running.id) {
                line.push_str(&format!("  ·  previous: {}", previous.display_name));
            }
            Some(line)
        }
        (None, Some(recorded)) => Some(format!(
            "Last used: {} (not running)",
            recorded.display_name
        )),
        (None, None) => None,
    }
}

#[cfg(test)]
#[path = "../tests/ui_status.rs"]
mod tests;
