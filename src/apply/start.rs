//! Step 6: starting the new shell, by systemd unit or by launching its binary,
//! and making sure a polkit agent exists before a privileged stage needs one.

use super::*;

/// Start one systemd user unit, treating a refusal as this switch's failure.
///
/// Shared by the three starts [`start`] performs — the shell's own unit, the
/// companions it needs, and the daemons that autostart with it — so a refusal
/// reads the same wherever it comes from and there is one place to fix if the
/// wording or the error type changes.
pub(super) fn start_systemd_unit(
    name: &str,
    progress: &mut dyn FnMut(&str),
) -> Result<(), (&'static str, String)> {
    let out = run("systemctl", &["--user", "start", name])
        .map_err(|e| ("start", format!("cannot run systemctl: {e}")))?;
    if !out.status.success() {
        return Err((
            "start",
            format!(
                "{name} refused to start: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        ));
    }
    progress(&format!("{name} started"));
    Ok(())
}

/// Start a shell the way it says it starts.
pub(super) fn start(
    shell: &Shell,
    home: &Path,
    progress: &mut dyn FnMut(&str),
) -> Result<(), (&'static str, String)> {
    // Companions first, in the order the shell declares them. A shell's own unit
    // does not depend on them, so systemd starts it either way and the result is
    // a running shell quietly missing part of its interface.
    for unit in shell.companion_systemd_user_units {
        let name = format!("{unit}.service");
        progress(&format!(
            "starting {name}, which {} needs",
            shell.display_name
        ));
        start_systemd_unit(&name, progress)?;
    }

    // Which branch to take comes from `mechanism`, not from the presence of a unit
    // name. They agree today, and a_mechanism_agrees_with_its_unit_name keeps
    // them honest, but the enum is the one that also knows about the compositor
    // launchers — where there is no unit because the compositor's own config is
    // what runs the shell. Reading the unit instead would make those shells look
    // like direct processes, which is the same answer for the wrong reason.
    if shell.mechanism.uses_systemd_unit() {
        let unit = shell.systemd_user_unit.ok_or_else(|| {
            (
                "start",
                format!("{} claims a systemd unit but names none", shell.id),
            )
        })?;

        // The daemons that autostart with the shell come up before it, enabled
        // like the shell itself: the mirror of the stop+disable+mask `stop_unit`
        // leaves behind, so switching back to DMS is leaving it run backwards.
        // On the image that globally enables these units it is a mask being
        // undone; anywhere else this enable is the only thing that will start
        // them at the next login.
        for companion in shell.autostart_systemd_user_units {
            unmask_and_enable(companion, progress);
            let name = format!("{companion}.service");
            progress(&format!(
                "starting {name}, which {} needs",
                shell.display_name
            ));
            start_systemd_unit(&name, progress)?;
        }

        // The same move for the shell's own unit, after its companions: the
        // enable verb for a unit that carries its own `[Install]`, and a wants
        // link for one that does not — see
        // [`Port::systemd_user_unit_wanted_by`], whose own shell states which of
        // the two applies. `stop_unit` takes the mirror of whichever branch runs
        // here.
        match shell.systemd_user_unit_wanted_by {
            Some(target) => enable_via_wants(home, target, unit, progress),
            None => unmask_and_enable(unit, progress),
        }
        let name = format!("{unit}.service");
        progress(&format!("starting {name}"));
        start_systemd_unit(&name, progress)?;
        return Ok(());
    }

    // Niri waits for a `spawn-at-startup` command to return before it continues,
    // so a shell started that way has to detach or the session stalls behind it.
    // Hyprland's `exec_on` does not wait, and leaving the flag off there keeps the
    // process a child this program can account for.
    let mut argv: Vec<&str> = shell.start_argv.to_vec();
    if shell.mechanism.needs_detached_start() {
        argv.push("--daemon");
    }

    progress(&format!(
        "starting {} ({})",
        shell.display_name,
        argv.join(" ")
    ));
    Command::new(argv[0])
        .args(&argv[1..])
        .spawn()
        .map_err(|e| ("start", format!("cannot run {}: {e}", argv.join(" "))))?;
    Ok(())
}

/// Start the incoming shell's polkit agent, if it needs one and none is running.
///
/// A shell whose config runs an external agent gets it for free on a normal
/// login, but a live switch reloads the config instead of starting a session and
/// `exec-once` does not run again — so by the time the privileged uninstall
/// stage asks for a password, nobody is there to answer it. Starting the agent
/// named by the shell here closes that gap. A shell that answers polkit from its
/// own process names none and is left alone; one whose agent is already up (a
/// switch between two shells that share it) is left alone too.
pub(super) fn ensure_polkit_agent(shell: &Shell, progress: &mut dyn FnMut(&str)) {
    let Some((program, args)) = shell.polkit_agent.split_first() else {
        return;
    };
    let name = std::path::Path::new(program)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(program);
    if !pids_of(name, &[]).is_empty() {
        return;
    }
    progress(&format!(
        "starting {} to answer the password prompt",
        shell.polkit_agent.join(" ")
    ));
    match Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(_) => {}
        Err(error) => progress(&format!(
            "could not start {}: {error}",
            shell.polkit_agent.join(" ")
        )),
    }
}
