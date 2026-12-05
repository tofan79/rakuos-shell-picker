//! Stopping the old shell: the unit, its companions, and, failing that, the process.
//!
//! Step 4. A unit is asked to stop before a process is signalled, and a process
//! gets a grace period before it is killed.

use super::*;

/// How [`stop`] takes a shell down.
///
/// The split mirrors [`StartMechanism`](crate::shell::StartMechanism), because
/// a shell is stopped the same way it was started. The two `start` branches
/// exist for a reason — a shell systemd supervises is not a bare process — and
/// that reason does not stop applying once the shell is on its way out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StopPlan {
    /// The shell runs under a systemd user unit, named as in
    /// [`Shell::systemd_user_unit`](crate::shell::Shell::systemd_user_unit).
    Unit(&'static str),
    /// The shell is a plain process and is taken down through its pids.
    Signals,
}

/// Which instruction [`stop`] sends, decided from the registry alone.
///
/// Pure and separate so the answer can be asserted without a shell to stop:
/// signalling a running desktop from a test is not something the suite can do,
/// and the cost of getting this wrong is a shell that comes back.
pub(super) fn stop_plan(shell: &Shell) -> Result<StopPlan, String> {
    if shell.mechanism.uses_systemd_unit() {
        let unit = shell
            .systemd_user_unit
            .ok_or_else(|| format!("{} claims a systemd unit but names none", shell.id))?;
        Ok(StopPlan::Unit(unit))
    } else {
        Ok(StopPlan::Signals)
    }
}

/// Stop a shell, politely and then not.
///
/// The branch comes from [`stop_plan`]. A shell systemd owns is stopped through
/// its unit, for the mirror of the reason [`start`] talks to systemd: signalling
/// the process alone leaves the unit itself untouched and outside anything this
/// program can see, so what reports "stopped" and what the session believes
/// would be two different questions. A shell that is a plain process is signalled
/// instead — SIGTERM first because a shell that exits cleanly gets to write its
/// state, with the kill as a fallback rather than the plan, and a loop that waits
/// to see whether the first signal was enough rather than assuming either way.
///
/// The shell's companion units come down after it rather than before. They exist
/// for the shell's benefit, so they are of no use once it is gone, and taking
/// them first would visibly break the widgets they supply while the shell that
/// draws them was still running. They are reported rather than fatal: the shell
/// itself is down by then, and failing a switch over a helper that would not
/// stop would leave the session with no shell at all — the one outcome worse
/// than a helper still sitting there.
pub(super) fn stop(
    shell: &Shell,
    home: &Path,
    progress: &mut dyn FnMut(&str),
) -> Result<(), String> {
    match stop_plan(shell)? {
        StopPlan::Unit(unit) => stop_unit(shell, home, unit, progress)?,
        StopPlan::Signals => stop_signals(shell, progress)?,
    }
    stop_companions(shell, progress);
    Ok(())
}

/// Stop the shell by asking systemd, then confirm the process really went.
///
/// `systemctl stop` is synchronous and waits for the unit's cgroup to empty, so
/// the pid check after it is not paranoia but the answer to the question this
/// branch exists for: the unit saying it stopped and the shell being gone are
/// the same claim, and only one of them is observed rather than reported.
pub(super) fn stop_unit(
    shell: &Shell,
    home: &Path,
    unit: &'static str,
    progress: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let name = format!("{unit}.service");
    let before = pids_of(shell.binary, shell.process_match);
    if before.is_empty() {
        progress(&format!("{} is not running", shell.display_name));
    } else {
        progress(&format!(
            "stopping {} ({name}, pid {})",
            shell.display_name,
            before
                .iter()
                .map(|p| p.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    let out = run("systemctl", &["--user", "stop", &name])
        .map_err(|e| format!("cannot run systemctl: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "{name} refused to stop: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }

    let left = pids_of(shell.binary, shell.process_match);
    if !left.is_empty() {
        return Err(format!(
            "{} is still running (pid {}) after {name} reported stopped",
            shell.display_name,
            left.iter()
                .map(|p| p.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !before.is_empty() {
        progress(&format!("{} stopped", shell.display_name));
    }

    // Stopping is not the whole job. `systemctl stop` ends the unit for this
    // session but leaves behind whatever enablement would start it again at the
    // next login: the image's own global enable on Niri, and on Hyprland the
    // enable a switch wrote when DMS came in. Disabling and masking closes both
    // doors, and the daemons that autostart with the shell — `dsearch` for DMS,
    // see [`Shell::autostart_systemd_user_units`] — are stopped and held down
    // the same way. `unmask_and_enable` in [`start`] is the exact undo.
    //
    // A unit that was enabled by a wants link instead — see
    // [`Port::systemd_user_unit_wanted_by`] — has no `[Install]` for `disable`
    // to undo, and takes the link away instead. Each branch is the exact mirror
    // of the one `start` takes for the same shell.
    match shell.systemd_user_unit_wanted_by {
        Some(_) => disable_via_wants(home, unit, progress),
        None => disable_and_mask(unit, progress),
    }
    for companion in shell.autostart_systemd_user_units {
        stop_and_mask(companion, progress);
    }
    Ok(())
}

/// Take the helpers the shell declared down with it.
///
/// Every failure is a line rather than an error, for the reason in [`stop`]: by
/// the time this runs the shell is already gone, so the switch cannot retreat
/// to a working session by refusing here. What it can do is say so, because a
/// helper left running after its shell has been uninstalled is dirt the user
/// should be told about rather than discover later.
pub(super) fn stop_companions(shell: &Shell, progress: &mut dyn FnMut(&str)) {
    for unit in shell.companion_systemd_user_units {
        let name = format!("{unit}.service");
        let line = match run("systemctl", &["--user", "stop", &name]) {
            Ok(out) if out.status.success() => {
                progress(&format!("stopped {name}"));
                continue;
            }
            Ok(out) => format!(
                "cannot stop {name}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
            Err(err) => format!("cannot run systemctl to stop {name}: {err}"),
        };
        progress(&line);
    }
}

/// Stop a shell that systemd does not supervise, politely and then not.
///
/// SIGTERM first because a shell that exits cleanly gets to write its state. The
/// kill is a fallback, not the plan, and the loop waits to see whether the first
/// signal was enough rather than assuming either way.
pub(super) fn stop_signals(shell: &Shell, progress: &mut dyn FnMut(&str)) -> Result<(), String> {
    let pids = pids_of(shell.binary, shell.process_match);
    if pids.is_empty() {
        progress(&format!("{} is not running", shell.display_name));
        return Ok(());
    }
    progress(&format!(
        "stopping {} (pid {})",
        shell.display_name,
        pids.iter()
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    ));

    signal(&pids, "-TERM").map_err(|e| format!("cannot signal {}: {e}", shell.binary))?;

    let deadline = Instant::now() + STOP_GRACE;
    loop {
        let left = pids_of(shell.binary, shell.process_match);
        if left.is_empty() {
            progress(&format!("{} stopped", shell.display_name));
            return Ok(());
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }

    progress(&format!(
        "{} did not exit in {}s, killing it",
        shell.display_name,
        STOP_GRACE.as_secs()
    ));
    let left = pids_of(shell.binary, shell.process_match);
    signal(&left, "-KILL").map_err(|e| format!("cannot kill {}: {e}", shell.binary))?;

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if pids_of(shell.binary, shell.process_match).is_empty() {
            progress(&format!("{} killed", shell.display_name));
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(format!(
        "{} is still running (pid {}) and could not be stopped",
        shell.display_name,
        pids_of(shell.binary, shell.process_match)
            .iter()
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    ))
}
