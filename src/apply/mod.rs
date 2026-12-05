//! Putting a shell's configuration in place, starting it, and retiring the old one.
//!
//! The order here is the whole point, and every step exists to make the one after
//! it safe:
//!
//! 1. work out where each path comes from, and say so out loud;
//! 2. build the replacement in a staging directory and count it;
//! 3. confirm the backup that makes all of this reversible is still on disk;
//! 4. stop the old shell, and take its backup again now that it can no longer
//!    write to what the first copy recorded;
//! 5. swap, which is a pair of renames inside one filesystem;
//! 6. start the new shell;
//! 7. check it actually came up;
//! 8. only then end the session, so the next login starts from the new config
//!    rather than from a half-applied mix.
//!
//! Nothing is deleted. Whatever was in the way is renamed aside, so the previous
//! state is still on disk after a successful switch and is what a rollback puts
//! back after a failed one.

use crate::compositor::Compositor;
use crate::shell::Shell;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

mod clean;
mod plan;
mod rollback;
mod start;
mod stop;
mod swap;
mod systemd;
mod util;
mod verify;

use self::{
    clean::*, plan::*, rollback::*, start::*, stop::*, swap::*, systemd::*, util::*, verify::*,
};

pub use self::verify::NOTIFICATION_BUS;

/// Where one path's replacement copy comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// Copied out of a backup taken during an earlier switch.
    Backup(PathBuf),
    /// Copied out of the skel shipped in the source tree.
    Skel,
}

impl Origin {
    fn label(&self) -> String {
        match self {
            Origin::Skel => "skel".to_string(),
            Origin::Backup(root) => format!(
                "backup {}",
                root.file_name()
                    .unwrap_or(root.as_os_str())
                    .to_string_lossy()
            ),
        }
    }
}

/// How a switch ended.
#[derive(Debug)]
pub enum Apply {
    /// The new shell came up and the session was ended.
    Switched { logged_out: bool },
    /// A step failed. `rolled_back` says whether the old configuration is back.
    Failed {
        step: &'static str,
        detail: String,
        rolled_back: bool,
    },
}

/// How long the old shell gets to exit on its own before being killed.
const STOP_GRACE: Duration = Duration::from_secs(10);

/// How long the new shell gets to come up before the switch is called a failure.
///
/// dms.service declares TimeoutStartSec=90s, so this is not generous by accident.
const START_GRACE: Duration = Duration::from_secs(90);

/// How long the new shell gets to answer polkit before a privileged stage runs.
///
/// The shell that was running is stopped before this, and the one replacing it
/// registers its authentication agent only after it is up: DMS and end4-pC
/// bring up a PolkitService and Noctalia sets `polkit_agent = true`, both a
/// beat after start. Ask for a password while no agent exists and polkit falls
/// back to pkexec's textual prompt, which needs a controlling terminal — a
/// window does not have one, and the stage comes back as dismissed.
const AGENT_GRACE: Duration = Duration::from_secs(5);

/// How often a wait that can hold for a whole grace period says it is still
/// there.
///
/// These waits sit on `START_GRACE`, and a silent minute and a half reads as a
/// hung switch — it has been closed as one, which leaves the machine halfway
/// through: the old shell gone, and the rollback that never ran never bringing
/// it back. One line every ten seconds costs nothing and says the switch is
/// alive.
const HEARTBEAT: Duration = Duration::from_secs(10);

/// The three roots a switch reads and writes inside.
///
/// They travel together because they have to: staging has to sit on the same
/// filesystem as the destination for the swap to be a rename rather than a copy,
/// and the skel has to be findable relative to wherever the binary was run from.
pub struct Context {
    pub home: PathBuf,
    pub backups_root: PathBuf,
    pub skel: PathBuf,
}

/// Where a shell's skel lives.
///
/// In the source tree it is `src/compositor/<compositor>/shells/<shell>/skel`:
/// the templates sit inside the shell's own folder, so everything about one
/// shell on one compositor is in one place — the `PORT` that says where its
/// files go, and the files themselves. A package installs the same tree under
/// `<prefix>/share/rakuos-shell-picker/<compositor>/shells/<shell>/skel`. The
/// path is derived rather than registered, so a skel cannot end up somewhere
/// other than where the shell's code expects it.
pub fn skel_for(compositor_id: &str, shell_id: &str) -> PathBuf {
    skel_root()
        .join(compositor_id)
        .join("shells")
        .join(shell_id)
        .join("skel")
}

/// The directory that holds `<compositor>/shells/<shell>/skel`, resolved.
///
/// `env!("CARGO_MANIFEST_DIR")` is a build-time constant: it points at the tree
/// the binary was compiled in, which does not exist on the machine the package
/// was installed on. So the installed location — derived from the running
/// binary's own path, `<prefix>/share/rakuos-shell-picker` — is tried first, and
/// the build tree is only the fallback for dev and for tests. An explicit
/// override wins over both.
fn skel_root() -> PathBuf {
    if let Some(dir) = std::env::var_os("RAKUOS_SHELL_PICKER_SKEL_DIR") {
        return PathBuf::from(dir);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(candidate) = exe
            .parent()
            .map(|bin| bin.join("..").join("share").join("rakuos-shell-picker"))
        {
            // Installed from a package: /usr/bin/rakuos-shell-picker resolves
            // to /usr/share/rakuos-shell-picker. Plain `cargo run` lands in
            // target/debug, where the sibling does not exist, so it falls
            // through to the source tree.
            if candidate.is_dir() {
                return candidate;
            }
        }
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/compositor")
}

/// Work out what a switch would do, and say it, without doing any of it.
///
/// A switch replaces whole directories and ends the session, so being able to see
/// the plan first is worth the twenty lines. Every path it would touch, where that
/// path comes from, how much of it there is, and whether anything is already there
/// to roll back to.
pub fn dry_run(
    target: &'static Shell,
    compositor: &'static dyn Compositor,
    ctx: &Context,
    progress: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let Context {
        home,
        backups_root,
        skel,
    } = ctx;
    let (home, backups_root, skel) = (home.as_path(), backups_root.as_path(), skel.as_path());

    progress(&format!(
        "would switch {} to {}",
        compositor.label(),
        target.display_name
    ));
    progress(&format!("  skel: {}", skel.display()));
    progress(&format!("  backups: {}", backups_root.display()));

    let entries = plan(target, compositor, backups_root, skel, progress)?;
    if entries.is_empty() {
        return Err("nothing to install at all".to_string());
    }

    let stamp = crate::clock::stamp();
    let staging = stage(&entries, home, target.id, &stamp)?;

    progress("would install:");
    for entry in &entries {
        let (files, bytes) = measure(&staging.join(&entry.rel));
        let live = home.join(&entry.rel);
        let current = if live.exists() {
            let (f, b) = measure(&live);
            format!("yours now: {f} files, {b} bytes (kept aside, not deleted)")
        } else {
            "yours now: absent (removed again on rollback)".to_string()
        };
        progress(&format!(
            "  {} — {} from {}, {files} files, {bytes} bytes",
            entry.rel,
            if entry.origin == Origin::Skel {
                "skel"
            } else {
                "backup"
            },
            entry.origin.label(),
        ));
        progress(&format!("      {current}"));
    }
    progress(&format!(
        "staged everything to {} to check it arrived whole; removing it now",
        staging.display()
    ));
    let _ = std::fs::remove_dir_all(&staging);
    progress("nothing was stopped, replaced, started or logged out");
    Ok(())
}

/// Put `target` in place, start it, and end the session.
///
/// `backup_root` is the backup that was just taken and verified. It is checked
/// again here rather than trusted, because the steps after it are the ones that
/// can be undone only by that directory still being there.
pub fn apply(
    target: &'static Shell,
    current: Option<&'static Shell>,
    compositor: &'static dyn Compositor,
    backup_root: &Path,
    ctx: &Context,
    progress: &mut dyn FnMut(&str),
) -> Apply {
    apply_with(
        target,
        current,
        compositor,
        backup_root,
        ctx,
        true,
        progress,
    )
}

/// [`apply`], with the last step left to the caller.
///
/// Ending the session is separated out because it is the one step that cannot be
/// undone from inside the process: once the session is gone, so is the panel that
/// would have reported the result. A caller that wants to check the new shell
/// first — a test, or a command-line run someone is watching — asks for it not to
/// log out, and says so rather than quietly leaving the session alone.
pub fn apply_with(
    target: &'static Shell,
    current: Option<&'static Shell>,
    compositor: &'static dyn Compositor,
    backup_root: &Path,
    ctx: &Context,
    log_out: bool,
    progress: &mut dyn FnMut(&str),
) -> Apply {
    let Context {
        home,
        backups_root,
        skel,
    } = ctx;
    let (home, backups_root, skel) = (home.as_path(), backups_root.as_path(), skel.as_path());
    // Everything the switch writes from here on carries a later mtime than this,
    // and everything the outgoing shell left behind carries an earlier one. The
    // clean step at the end reads that difference; see `clean`.
    let started = std::time::SystemTime::now();
    let entries = match plan(target, compositor, backups_root, skel, progress) {
        Ok(entries) => entries,
        Err(detail) => {
            return Apply::Failed {
                step: "plan",
                detail,
                rolled_back: false,
            }
        }
    };

    let stamp = crate::clock::stamp();
    let staging = match stage(&entries, home, target.id, &stamp) {
        Ok(dir) => dir,
        Err(detail) => {
            let _ = std::fs::remove_dir_all(
                home.join(".local/share/rakuos-shell-picker")
                    .join(format!("staging-{}-{}", target.id, stamp)),
            );
            return Apply::Failed {
                step: "stage",
                detail,
                rolled_back: false,
            };
        }
    };
    progress(&format!(
        "staged {} path(s) in {}",
        entries.len(),
        staging.display()
    ));

    // The whole reason the earlier steps are safe is this directory. Re-check it
    // here so a backup that vanished between being written and being relied on
    // stops the switch instead of quietly removing the way back.
    if !backup_root.join("manifest.toml").is_file() {
        let _ = std::fs::remove_dir_all(&staging);
        return Apply::Failed {
            step: "backup",
            detail: format!(
                "the backup at {} is gone, so there would be no way back. Nothing was changed.",
                backup_root.display()
            ),
            rolled_back: false,
        };
    }
    progress(&format!(
        "backup still in place at {}",
        backup_root.display()
    ));

    // Read before the old shell is stopped. Once it exits the name is unowned, and
    // an unowned name cannot be compared against anything.
    let bus_owner_before = notification_owner();
    progress(&format!(
        "{NOTIFICATION_BUS} is owned by {}",
        bus_owner_before.map_or_else(|| "nobody".to_string(), |p| p.to_string())
    ));

    if let Some(shell) = current {
        if let Err(detail) = stop(shell, home, progress) {
            let _ = std::fs::remove_dir_all(&staging);
            return Apply::Failed {
                step: "stop",
                detail,
                rolled_back: false,
            };
        }
        refresh_backup(
            shell,
            target,
            home,
            backups_root,
            backup_root,
            compositor,
            progress,
        );
    }

    let asides = match swap(&entries, &staging, home, target.id, &stamp, progress) {
        Ok(asides) => asides,
        Err((detail, asides)) => {
            // The old shell was stopped before the swap, so putting the files back
            // is only half of the undo. Leaving the session with no shell at all is
            // worse than the failure that caused it.
            progress("putting the previous configuration back");
            let configs_back = restore(&asides, home);
            let old_up = resume(current, home, progress);
            let _ = std::fs::remove_dir_all(&staging);
            return Apply::Failed {
                step: "swap",
                detail,
                rolled_back: configs_back && old_up,
            };
        }
    };
    let _ = std::fs::remove_dir_all(&staging);

    // DMS 2.x can run user Matugen templates from ~/.config/matugen. A restored
    // DMS settings.json may predate this shell switch and still enable them,
    // which lets the previous shell's templates override DMS's own theme. Keep
    // DMS on its bundled templates whenever it is selected.
    if target.id == "dms" {
        if let Err(detail) = disable_user_matugen_templates(home) {
            progress(&format!("could not select DMS theme templates: {detail}"));
            let configs_back = restore(&asides, home);
            let old_up = resume(current, home, progress);
            return Apply::Failed {
                step: "theme",
                detail,
                rolled_back: configs_back && old_up,
            };
        }
    }

    if let Err((step, detail)) =
        start(target, home, progress).and_then(|()| verify(target, bus_owner_before, progress))
    {
        progress(&format!("{step} did not work: {detail}"));
        // Stop it before touching any files. It may already own the notification
        // bus, and starting the old shell back up alongside it means one of the
        // two fails to own it — so the rollback would produce two half-started
        // shells instead of the one working shell the user had before.
        let stopped = stop(target, home, progress);
        progress("putting the previous configuration back");
        let configs_back = restore(&asides, home);
        let old_up = resume(current, home, progress);
        return Apply::Failed {
            step,
            detail,
            rolled_back: stopped.is_ok() && configs_back && old_up,
        };
    }
    if let Some(shell) = current {
        progress(&format!(
            "{} is up; {} is stopped",
            target.display_name, shell.display_name
        ));
    } else {
        progress(&format!("{} is up", target.display_name));
    }

    // The new shell is up, so nothing can roll back to the copies this switch
    // renamed aside: `restore` only runs from the failure paths above. They are
    // dropped here rather than left behind, which is what a day of switching
    // used to do — one generation per attempt, and then the next backup copied
    // every one of them along with the user's config.
    let (dropped, held) = discard_asides(&asides, backups_root);
    if dropped > 0 {
        progress(&format!(
            "removed {dropped} of the copies this switch set aside; each is still in {}",
            backup_root.display()
        ));
    }
    if held > 0 {
        progress(&format!(
            "kept {held} of the copies set aside, which no backup holds"
        ));
    }

    // The shell just left goes, now that nothing can roll back to it: the new
    // one is up, and the backup written before the switch is the way home. Both
    // steps are reported rather than fatal — a switch that has reached here has
    // succeeded, and a file or a package that would not go away leaves the
    // machine dirtier than asked, not broken.
    if let Some(outgoing) = current {
        let (cleaned, held) = clean(
            outgoing,
            target,
            home,
            backups_root,
            backup_root,
            started,
            progress,
        );
        if cleaned > 0 {
            progress(&format!(
                "cleaned {cleaned} path(s) belonging to {}",
                outgoing.display_name
            ));
        }
        if held > 0 {
            progress(&format!("kept {held} path(s) of {}", outgoing.display_name));
        }

        if let Some(plan) = outgoing.uninstall_plan {
            // Everything that has to happen before a password can be asked for.
            // The compositor is still running the configuration this switch
            // replaced, so it is reloaded first and the new shell's rules are
            // the ones in effect. Then the new shell must have a polkit agent:
            // shells that answer polkit themselves (DMS, Noctalia, end4-pC)
            // register one a beat after start, and the ones that lean on
            // `mate-polkit` (Caelestia, Ambxst) never started it, because a
            // reload does not run their `exec-once` line. So start that agent if
            // the shell names one, then give whatever is up time to register —
            // without an agent, `pkexec` is answered by nobody and falls back to
            // a textual prompt a window cannot show.
            match compositor.reload() {
                Ok(()) => progress(&format!("reloaded {}'s configuration", compositor.label())),
                Err(detail) => progress(&format!(
                    "could not reload {}'s configuration: {detail}",
                    compositor.label()
                )),
            }
            ensure_polkit_agent(target, progress);
            progress(&format!(
                "waiting {} seconds for {} to be ready to answer polkit",
                AGENT_GRACE.as_secs(),
                target.display_name
            ));
            std::thread::sleep(AGENT_GRACE);
            progress(&format!("removing the {} packages", outgoing.display_name));
            // The incoming shell's own packages are kept, not just the ones it
            // says it runs on. The two plans overlap — NAnDoroid installs
            // `easyeffects`, Ambxst removes it — and the install has already run
            // by now, skipping every package that was still present, so a
            // removal that went ahead would take away something the target just
            // decided it wanted. Listing the whole install plan here makes the
            // overlap harmless: nothing is removed only to be installed again on
            // the way back, and no shell has to remember to mirror its tools in
            // two places to survive a switch.
            let mut keep: Vec<&'static str> = target.runtime_packages.to_vec();
            if let Some(install) = target.install_plan {
                for package in install.packages() {
                    if !keep.contains(&package) {
                        keep.push(package);
                    }
                }
            }
            match crate::switch::uninstall(plan, &keep, progress) {
                crate::switch::Removed::Finished { stages, .. } => progress(&format!(
                    "{}'s packages are off the machine ({stages} stage(s))",
                    outgoing.display_name
                )),
                crate::switch::Removed::AlreadyGone { .. } => {
                    progress("its packages were already gone");
                }
                crate::switch::Removed::Kept { .. } => {
                    progress(&format!(
                        "{} has nothing this switch may remove: what it was \
                         installed with is either shared with {} or part of the \
                         base image, so nothing was removed",
                        outgoing.display_name, target.display_name
                    ));
                }
                crate::switch::Removed::Dismissed { stage } => progress(&format!(
                    "stage {stage} was not authorized, so {} stays installed",
                    outgoing.display_name
                )),
                crate::switch::Removed::Failed { stage, status, .. } => {
                    let line = format!(
                        "stage {stage} could not remove {}: {status}",
                        outgoing.display_name
                    );
                    progress(&line);
                }
                crate::switch::Removed::Malformed { package } => {
                    let line = format!(
                        "the removal plan for {package} names no packages, so nothing was removed"
                    );
                    progress(&line);
                }
            }
        }
    }

    if !log_out {
        progress(&format!(
            "leaving the session alone as asked; log out yourself to start {} for real",
            target.display_name
        ));
        return Apply::Switched { logged_out: false };
    }

    match logout(compositor, progress) {
        Ok(()) => Apply::Switched { logged_out: true },
        Err(detail) => {
            // The switch itself worked. Only the clean restart did not, which is
            // not a reason to tear the new configuration back out.
            progress(&format!(
                "{detail} — {} is running now; log out yourself when convenient.",
                target.display_name
            ));
            Apply::Switched { logged_out: false }
        }
    }
}

#[cfg(test)]
#[path = "../tests/apply.rs"]
mod tests;
