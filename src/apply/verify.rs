//! Step 7: checking the new shell is really up, not merely launched.
//!
//! A live process and an active unit are both compatible with the old shell
//! still holding the notification bus, so the last check is that the bus now
//! belongs to something else.

use super::*;

/// The bus name the desktop notification service lives on.
///
/// Both Noctalia and DMS claim it, which is the whole reason a switch has to stop
/// the old shell before starting the new one, and the reason it has to be able to
/// prove the name changed hands rather than assume it.
pub const NOTIFICATION_BUS: &str = "org.freedesktop.Notifications";

/// The pid that currently owns [`NOTIFICATION_BUS`], if anyone does.
///
/// `None` covers both "nobody owns it" and "I could not tell", which are treated
/// the same on purpose: a probe that cannot answer must not be read as a pass.
pub(super) fn notification_owner() -> Option<u32> {
    let out = run("busctl", &["--user", "status", NOTIFICATION_BUS]).ok()?;
    if !out.status.success() {
        return None;
    }
    // busctl prints its status report to stdout, as `PID=<n>` on its own line.
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|line| line.strip_prefix("PID="))
        .and_then(|pid| pid.trim().parse().ok())
}

/// The elapsed seconds a wait has been running, once a heartbeat is due;
/// `None` while the wait is still young.
pub(super) fn heartbeat(start: Instant, next: &mut Duration) -> Option<u64> {
    let elapsed = start.elapsed();
    if elapsed < *next {
        return None;
    }
    while *next <= elapsed {
        *next += HEARTBEAT;
    }
    Some(elapsed.as_secs())
}

/// Check the new shell is really up, not merely launched.
pub(super) fn verify(
    shell: &Shell,
    bus_owner_before: Option<u32>,
    progress: &mut dyn FnMut(&str),
) -> Result<(), (&'static str, String)> {
    let start = Instant::now();
    let deadline = start + START_GRACE;

    if shell.mechanism.uses_systemd_unit() {
        // Asking systemd whether the unit is active is a stronger answer than
        // looking for a process: a unit can be active while the shell inside it is
        // still failing to draw, and a process can be alive while the unit that
        // should supervise it is not. See `a_mechanism_agrees_with_its_unit_name`
        // for why the unit name is guaranteed to be there here.
        let unit = shell.systemd_user_unit.ok_or_else(|| {
            (
                "verify",
                format!("{} claims a systemd unit but names none", shell.id),
            )
        })?;
        let name = format!("{unit}.service");
        progress(&format!("waiting for {name} to report active"));
        let mut next_tick = HEARTBEAT;
        loop {
            if let Some(elapsed) = heartbeat(start, &mut next_tick) {
                progress(&format!(
                    "still waiting for {name} to report active ({elapsed}s)"
                ));
            }
            let out = match run("systemctl", &["--user", "is-active", &name]) {
                Ok(o) => o,
                Err(e) => return Err(("verify", format!("cannot query {name}: {e}"))),
            };
            if out.status.success() {
                break;
            }
            if Instant::now() >= deadline {
                let state = String::from_utf8_lossy(&out.stdout).trim().to_string();
                return Err((
                    "verify",
                    format!(
                        "{name} did not become active in {}s (last said {state:?})",
                        START_GRACE.as_secs()
                    ),
                ));
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        progress(&format!("{name} is active"));
    }

    let mut next_tick = HEARTBEAT;
    loop {
        if let Some(elapsed) = heartbeat(start, &mut next_tick) {
            progress(&format!(
                "still waiting for {} to appear ({elapsed}s)",
                shell.binary
            ));
        }
        if !pids_of(shell.binary, shell.process_match).is_empty() {
            progress(&format!("{} is running", shell.binary));
            break;
        }
        if Instant::now() >= deadline {
            return Err((
                "verify",
                format!("{} never appeared as a process", shell.binary),
            ));
        }

        std::thread::sleep(Duration::from_millis(500));
    }

    // The last check, and the one that actually says the switch worked: the
    // notification bus has to belong to the new shell. A live process and an active
    // unit are both compatible with the old shell still holding the bus, which is
    // the failure that would otherwise only surface as a desktop with no
    // notifications after the logout.
    //
    // Directly spawned shells (like noctalia) take a moment to claim the bus, so
    // "nobody owns it yet" is treated as transient while we are still inside the
    // grace period, rather than an immediate failure.
    let mut next_tick = HEARTBEAT;
    loop {
        if let Some(elapsed) = heartbeat(start, &mut next_tick) {
            progress(&format!(
                "still waiting for {NOTIFICATION_BUS} ({elapsed}s)"
            ));
        }
        match (bus_owner_before, notification_owner()) {
            (_, None) => {
                if Instant::now() >= deadline {
                    return Err((
                        "verify",
                        format!(
                            "nobody owns {NOTIFICATION_BUS} by the end of the grace period; the new shell never claimed the notification bus"
                        ),
                    ));
                }
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
            (Some(before), Some(after)) if before == after => {
                if Instant::now() >= deadline {
                    return Err((
                        "verify",
                        format!(
                            "{NOTIFICATION_BUS} is still owned by pid {after}, the process that owned it before, so the old shell never released the notification bus"
                        ),
                    ));
                }
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
            (_, Some(after)) => {
                progress(&format!(
                    "{NOTIFICATION_BUS} now belongs to pid {after}, not to the one it had before"
                ));
                break;
            }
        }
    }
    Ok(())
}
