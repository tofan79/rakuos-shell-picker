//! Bringing the old shell back after a failed switch, and ending the session after
//! a successful one (step 8).

use super::*;

/// Bring the old shell back after a failed switch.
pub(super) fn resume(
    shell: Option<&'static Shell>,
    home: &Path,
    progress: &mut dyn FnMut(&str),
) -> bool {
    let Some(shell) = shell else { return true };
    progress(&format!("starting {} back", shell.display_name));
    match start(shell, home, progress) {
        Ok(()) => true,
        Err((_, detail)) => {
            crate::logging::error(&format!("cannot restart {}: {detail}", shell.id));
            false
        }
    }
}

/// End the session so the next login starts from the new configuration.
///
/// Deliberately last. Everything before this point has been checked, so the only
/// thing logout adds is that the next session begins clean instead of inheriting
/// a compositor that was configured for the other shell.
///
/// Three ways out, tried in order, because the obvious one does not work from
/// where this runs. A desktop app launched as a systemd user service lives in
/// `user@UID.service/app.slice`, not in the graphical session's own scope, so
/// logind treats `terminate-session` on that session as a foreign request and
/// refuses it (needs `org.freedesktop.login1.manage`). So:
///
/// 1. the compositor's own quit, which talks to it over its socket and has no
///    scope question at all;
/// 2. `uwsm stop`, when UWSM owns the session and can stop it cleanly;
/// 3. `loginctl terminate-session`, which is right when this process *is* part
///    of the session (a run from a terminal inside it).
pub(super) fn logout(
    compositor: &'static dyn Compositor,
    progress: &mut dyn FnMut(&str),
) -> Result<(), String> {
    progress("ending the session; log back in to start the new shell");

    match compositor.exit() {
        Ok(()) => {
            progress(&format!("asked {} to quit", compositor.label()));
            return Ok(());
        }
        Err(detail) => progress(&format!("could not quit the compositor: {detail}")),
    }

    // UWSM, when it manages the session, stops it as a unit rather than as a
    // logind session, so it is not subject to the scope rule above. Absent, the
    // call fails with "not found" and the next fallback runs.
    if let Ok(out) = run("uwsm", &["stop"]) {
        if out.status.success() {
            progress("uwsm stopped the session");
            return Ok(());
        }
        progress(&format!(
            "uwsm stop did not work: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }

    let session = std::env::var("XDG_SESSION_ID").ok().or_else(|| {
        run("loginctl", &["show-session", "self", "-p", "Id", "--value"])
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| {
                let id = String::from_utf8_lossy(&o.stdout).trim().to_string();
                (!id.is_empty()).then_some(id)
            })
    });

    let Some(session) = session else {
        return Err(
            "the shell is switched but the session was not ended, and I could not find which \
             session this is. Log out yourself when convenient."
                .to_string(),
        );
    };

    progress(&format!("ending session {session} with loginctl"));
    let out = run("loginctl", &["terminate-session", &session])
        .map_err(|e| format!("cannot run loginctl: {e}"))?;
    if out.status.success() {
        progress("loginctl ended the session");
        Ok(())
    } else {
        Err(format!(
            "the shell is switched but loginctl could not end session \
             {session}; log out yourself when convenient. loginctl said: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}
