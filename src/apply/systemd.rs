//! The systemd user-unit plumbing the stop and start steps share: masking,
//! enabling, the `.wants` links that stand in for `systemctl enable` where the
//! unit has no `[Install]` section, and the daemon reload that makes any of it
//! take effect.

use super::*;

/// Disable and mask a unit the image enables, so a login cannot start it.
///
/// `disable` undoes as much of the enablement as this user may undo — the
/// image's own symlink under `/etc/systemd/user` is root-owned and stays — and
/// `mask`, which shadows the unit per user, is what actually holds it down. Both
/// are reported as lines rather than returned: the shell is stopped by the time
/// this runs, so a failure here is dirt to mention, not a reason to abandon a
/// switch that has otherwise worked.
pub(super) fn disable_and_mask(unit: &str, progress: &mut dyn FnMut(&str)) {
    let name = format!("{unit}.service");
    for (verb, done) in [("disable", "disabled"), ("mask", "masked")] {
        match run("systemctl", &["--user", verb, &name]) {
            Ok(out) if out.status.success() => progress(&format!("{done} {name}")),
            Ok(out) => progress(&format!(
                "cannot {verb} {name}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )),
            Err(err) => progress(&format!("cannot run systemctl to {verb} {name}: {err}")),
        }
    }
}

/// Stop a unit that autostarts with a shell on its way out, then hold it down.
///
/// The shell's own unit is stopped by [`stop_unit`], which confirms the process
/// really went; a daemon the shell declares has no process this program looks
/// for, so it is stopped through systemd and the answer taken at face value.
/// Every step is a line rather than an error, for the reason in [`stop`]: the
/// shell is already down, and stranding the session over a helper that would
/// not stop is worse than saying so.
pub(super) fn stop_and_mask(unit: &str, progress: &mut dyn FnMut(&str)) {
    let name = format!("{unit}.service");
    match run("systemctl", &["--user", "stop", &name]) {
        Ok(out) if out.status.success() => progress(&format!("stopped {name}")),
        Ok(out) => progress(&format!(
            "cannot stop {name}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )),
        Err(err) => progress(&format!("cannot run systemctl to stop {name}: {err}")),
    }
    disable_and_mask(unit, progress);
}

/// Undo [`disable_and_mask`] so a unit the image enables can start again.
///
/// `unmask` has to come first: while a unit is masked, `enable` still records the
/// enablement but a `start` of it would fail. The pair is deliberately the mirror
/// of [`disable_and_mask`], so a switch to the shell is a switch away from it run
/// backwards, with nothing one-way.
pub(super) fn unmask_and_enable(unit: &str, progress: &mut dyn FnMut(&str)) {
    let name = format!("{unit}.service");
    for (verb, done) in [("unmask", "unmasked"), ("enable", "enabled")] {
        match run("systemctl", &["--user", verb, &name]) {
            Ok(out) if out.status.success() => progress(&format!("{done} {name}")),
            Ok(out) => progress(&format!(
                "cannot {verb} {name}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )),
            Err(err) => progress(&format!("cannot run systemctl to {verb} {name}: {err}")),
        }
    }
}

/// Enable a unit that ships no `[Install]` section, by writing the wants link
/// `systemctl --user enable` would have written itself.
///
/// [`Port::systemd_user_unit_wanted_by`] names the unit whose `.wants/`
/// directory is the right one — the compositor's own service — and upstream iNiR
/// does exactly this by hand, which is why its unit carries no `[Install]` to
/// begin with. `enable` refuses such a unit, so the link has to be written here:
/// without it the switch's work is invisible at the next login, and the machine
/// boots with no shell at all.
///
/// Every step is reported as a line rather than returned, the same shape as
/// [`disable_and_mask`]: the shell is started by the caller right after this, and
/// a link that could not be written is worth saying out loud, not worth refusing
/// a switch over.
pub(super) fn enable_via_wants(
    home: &Path,
    target: &str,
    unit: &str,
    progress: &mut dyn FnMut(&str),
) {
    let name = format!("{unit}.service");

    // `unmask` first, for the reason in [`unmask_and_enable`]: a mask shadows
    // everything under it, including a link written a moment later. Nothing here
    // masks this unit, but an older picker did and a user may have done it by
    // hand.
    match run("systemctl", &["--user", "unmask", &name]) {
        Ok(out) if out.status.success() => progress(&format!("unmasked {name}")),
        Ok(out) => progress(&format!(
            "cannot unmask {name}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )),
        Err(err) => progress(&format!("cannot run systemctl to unmask {name}: {err}")),
    }

    let user_dir = systemd_user_dir(home);
    let wants_dir = user_dir.join(format!("{target}.wants"));

    // One enablement at a time. A link under another target would start the unit
    // a second time at login — or under a compositor that is not the one running
    // — and a stale one is what upstream's `cleanup_stale_wants_links` sweeps up.
    drop_wants_links(&user_dir, &name, Some(&format!("{target}.wants")), progress);

    if let Err(err) = std::fs::create_dir_all(&wants_dir) {
        progress(&format!("cannot create {}: {err}", wants_dir.display()));
        return;
    }

    // What the link points at, asked rather than guessed: the unit lives under
    // `/usr/lib/systemd/user` today, and the same command is what upstream's
    // launcher uses for this symlink, so the answer follows the package.
    let link_target = unit_fragment_path(&name).unwrap_or_else(|| user_dir.join(&name));
    let link = wants_dir.join(&name);
    // The link is ours to replace, so it goes before the new one is made rather
    // than through `-f`: `symlink` refuses an existing path, and a stale link to
    // a path that no longer exists is exactly the case this has to survive.
    let _ = std::fs::remove_file(&link);
    match std::os::unix::fs::symlink(&link_target, &link) {
        Ok(()) => progress(&format!(
            "enabled {name} into {target} ({})",
            link_target.display()
        )),
        Err(err) => progress(&format!(
            "cannot link {} to {}: {err}",
            link.display(),
            link_target.display()
        )),
    }

    daemon_reload(progress);
}

/// Undo [`enable_via_wants`] by taking the link away, and nothing else.
///
/// Deliberately not [`disable_and_mask`]. `disable` is the verb that cannot work
/// here — there is no `[Install]` for it to undo, which is the whole reason the
/// link exists — and a mask would hold the unit down after upstream's own
/// `inir service enable` wrote the link back, leaving a shell that never starts
/// and no error to explain it. The link is the entire enablement, so removing
/// every one of them is the entire undo.
pub(super) fn disable_via_wants(home: &Path, unit: &str, progress: &mut dyn FnMut(&str)) {
    let name = format!("{unit}.service");
    // No `keep`: a link under any target is one that would start this unit
    // without the picker having chosen it.
    drop_wants_links(&systemd_user_dir(home), &name, None, progress);
    daemon_reload(progress);
}

/// The `~/.config/systemd/user` directory a wants link belongs in.
pub(super) fn systemd_user_dir(home: &Path) -> PathBuf {
    home.join(".config/systemd/user")
}

/// Remove every `*.wants/<name>` link under `user_dir` except, when one is named,
/// the link under `keep`.
///
/// The `*.wants` directories are created by `enable` and by whoever wrote a link
/// by hand, so they are read rather than listed. A broken link counts: it is a
/// link, and it is what `systemctl` would try to start.
pub(super) fn drop_wants_links(
    user_dir: &Path,
    name: &str,
    keep: Option<&str>,
    progress: &mut dyn FnMut(&str),
) {
    let Ok(entries) = std::fs::read_dir(user_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        let dir_name = entry.file_name();
        let Some(dir_name) = dir_name.to_str() else {
            continue;
        };
        if !dir_name.ends_with(".wants") || Some(dir_name) == keep || !dir.is_dir() {
            continue;
        }
        let link = dir.join(name);
        if std::fs::symlink_metadata(&link).is_err() {
            continue;
        }
        match std::fs::remove_file(&link) {
            Ok(()) => progress(&format!("removed {}", link.display())),
            Err(err) => progress(&format!("cannot remove {}: {err}", link.display())),
        }
    }
}

/// Where systemd would run a user unit from, or `None` when it cannot say.
pub(super) fn unit_fragment_path(name: &str) -> Option<PathBuf> {
    let out = run(
        "systemctl",
        &["--user", "show", "-p", "FragmentPath", "--value", name],
    )
    .ok()?;
    if !out.status.success() {
        return None;
    }
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if path.is_empty() {
        None
    } else {
        Some(PathBuf::from(path))
    }
}

/// Ask systemd to re-read the user unit directory, after a link changed.
///
/// A link written or removed under `~/.config/systemd/user` is invisible until
/// this runs, which is why upstream's launcher does the same after its own
/// symlink. A failure is a line, not an error: it costs the link its effect until
/// the next reload, and the login that follows reloads anyway.
pub(super) fn daemon_reload(progress: &mut dyn FnMut(&str)) {
    match run("systemctl", &["--user", "daemon-reload"]) {
        Ok(out) if out.status.success() => {}
        Ok(out) => progress(&format!(
            "cannot reload systemd: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )),
        Err(err) => progress(&format!("cannot run systemctl to reload: {err}")),
    }
}
