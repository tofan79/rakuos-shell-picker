//! Working out what the switch will write, and building it in a staging directory.
//!
//! Steps 1 and 2 of the order in the parent module: where each path comes from
//! (the live config, a backup, or the shell's skel) and a counted copy of the
//! replacement, built beside the destination so the swap can be a rename.

use super::*;

/// One path that will exist under `$HOME` after the switch.
#[derive(Debug)]
pub(super) struct Entry {
    /// Path relative to `$HOME`, e.g. `.config/hypr`.
    pub(super) rel: String,
    pub(super) src: PathBuf,
    pub(super) origin: Origin,
}

/// Work out where each path comes from.
///
/// The rule is "the backup kept for this shell, skel as the fallback", and it is
/// right for a shell's own configuration for two reasons at once: if this machine
/// has run DMS before, that backup holds how the user had it arranged — and it
/// holds *DMS's* era of the shared files too, which is what makes it safe to
/// restore `gtk.css` from it. The newest backup overall would be the one taken
/// when the shell currently in charge left, and its `gtk.css` still imports the
/// stylesheet of a shell that is not running any more.
///
/// Hence `backups_for` rather than a search for any backup holding the path: the
/// directory name says which shell was in charge, and only that shell's era of a
/// file belongs on the way back to it. A shell that has never been on this
/// machine has no backup of its own, and then the skel is the answer — a fresh
/// install on defaults, not a file borrowed from somebody else's era.
///
/// It is the wrong rule for the compositor's configuration, and applying it there
/// would quietly undo the switch. `~/.config/hypr` is in every backup, because
/// every switch saves it — so even a backup of the right shell holds a config
/// from whenever it was taken, while that file is where the shell is started
/// from. It has to come from the target's own skel.
pub(super) fn plan(
    target: &Shell,
    compositor: &dyn Compositor,
    backups_root: &Path,
    skel: &Path,
    progress: &mut dyn FnMut(&str),
) -> Result<Vec<Entry>, String> {
    let mut entries = Vec::new();
    let own = backups_for(backups_root, compositor.id(), target.id);

    if let Some(rel) = target.config_dir {
        pull_into(
            &mut entries,
            rel,
            &own,
            skel,
            false,
            &format!("{} will start on its own defaults", target.display_name),
            progress,
        );
    }

    // State is the same question as configuration, and it has to be asked the
    // same way: a switch that removes the outgoing shell's state directory on
    // its way out can only do that because the backup is about to be the way
    // back. Without this the state would be saved and never read — which is
    // exactly what happened while nothing deleted it, since the files simply
    // stayed on disk.
    if let Some(rel) = target.state_dir {
        pull_into(
            &mut entries,
            rel,
            &own,
            skel,
            true,
            &format!("{} starts with no state carried over", target.display_name),
            progress,
        );
    }

    // What the companions left behind when this shell was last in charge. No
    // skel carries it — nothing installs a calendar database — so the backup is
    // the only source there is, and "the skel does not have it" is the ordinary
    // answer on a machine that has never run this shell. Said out loud, because
    // a missing calendar is not something the user should have to discover.
    for rel in target.companion_paths {
        pull_into(
            &mut entries,
            rel,
            &own,
            skel,
            true,
            &format!("{} starts without it", target.display_name),
            progress,
        );
    }

    // The rest of what the skel carries: themes, runtime state, and the launcher
    // entries. A path listed here may be a single file, which is what lets one
    // shell replace the other's `.desktop` without either of them owning the
    // directory it lives in.
    //
    // The backup of this shell still wins over the skel, and that is now the
    // point rather than an accident: these are the files two shells share and
    // both install, so the backup of the right shell is the only copy that
    // matches the shell coming back. A backup that does not hold one — the path
    // was added later, or the directory was empty that day — falls through to the
    // skel, which is what "skel as the fallback" means.
    for rel in target.skel_extra_paths {
        pull_into(
            &mut entries,
            rel,
            &own,
            skel,
            true,
            "nothing to install, and the switch goes on",
            progress,
        );
    }

    // Paths a switch writes that nothing else would have backed up. Usually the
    // same launcher entry as above, which the dedup above already took care of;
    // listed separately because "being installed" and "needing to be kept" are
    // not the same question.
    for rel in target.backup_extra_paths {
        pull_into(
            &mut entries,
            rel,
            &own,
            skel,
            true,
            "nothing to install, and the switch goes on",
            progress,
        );
    }

    let comp_rel = compositor.config_dir().trim_start_matches("./").to_string();
    let comp_src = skel.join(&comp_rel);
    if !comp_src.is_dir() {
        // Fatal, and deliberately so. This file is what starts the shell. If it
        // is missing then "switched" would mean nothing happened, the old config
        // would still launch the old shell, and the logout would land the user
        // right back where they started with a success message on screen.
        return Err(format!(
            "the skel has no {comp_rel} to install, so there is nothing to switch to; \
             refusing to leave your current configuration in place and call it a switch"
        ));
    }
    progress(&format!("{comp_rel} comes from the skel, not a backup"));
    entries.push(Entry {
        rel: comp_rel,
        src: comp_src,
        origin: Origin::Skel,
    });

    Ok(entries)
}

/// Pull one path through [`pull`] and add it, unless the plan already has it.
///
/// Deduplicated by path because the same file is legitimately listed twice — the
/// launcher entry is in `skel_extra_paths` because a switch installs it and in
/// `backup_extra_paths` because nothing else would save it — and the swap would
/// otherwise stage and replace it twice from two sources that may disagree.
pub(super) fn pull_into(
    entries: &mut Vec<Entry>,
    rel: &str,
    own: &[PathBuf],
    skel: &Path,
    allow_file: bool,
    empty: &str,
    progress: &mut dyn FnMut(&str),
) {
    if entries.iter().any(|e| e.rel == rel) {
        return;
    }
    if let Some(entry) = pull(rel, own, skel, allow_file, empty, progress) {
        entries.push(entry);
    }
}

/// Where one of a shell's own paths comes from.
///
/// The backups kept for this shell first, and the skel as the fallback, which is
/// the right answer for anything belonging to a shell rather than to the session:
/// if this machine has run that shell before, its backup holds how the user had
/// it arranged, and that is what should come back. `own` is filtered by
/// [`backups_for`] before it gets here, so a path this shell never had falls
/// through to the skel instead of picking up another shell's version of it — the
/// difference between `@import url("noctalia.css")` and a stylesheet no shell on
/// the machine writes any more. The compositor's configuration is the one
/// exception and is handled by name in [`plan`] instead.
///
/// `allow_file` is for paths whose skel copy may be a single file rather than a
/// directory; a state path is usually a directory and a configuration path
/// always is, so the strict `is_dir` check stands for the latter. `empty` is
/// what to say when neither holds the path — a legitimate outcome, never fatal
/// here, because the fatal case is the compositor's own configuration below.
pub(super) fn pull(
    rel: &str,
    own: &[PathBuf],
    skel: &Path,
    allow_file: bool,
    empty: &str,
    progress: &mut dyn FnMut(&str),
) -> Option<Entry> {
    let rel = rel.trim_start_matches("./").to_string();
    match own.iter().find(|d| d.join("home").join(&rel).exists()) {
        Some(root) => {
            progress(&format!(
                "{rel} comes from {}, the backup kept for this shell",
                root.file_name().unwrap_or_default().to_string_lossy()
            ));
            let src = root.join("home").join(&rel);
            Some(Entry {
                rel,
                src,
                origin: Origin::Backup(root.clone()),
            })
        }
        // A symlink counts even when its target does not exist yet: `copy`
        // puts the link itself in place, and the package it points at comes
        // from the install stages that run before this plan reads the skel —
        // end4-pC's config dir is exactly that link.
        None if skel.join(&rel).is_dir()
            || skel.join(&rel).is_symlink()
            || (allow_file && skel.join(&rel).is_file()) =>
        {
            progress(&format!(
                "{rel} comes from the skel, not a backup; no backup kept for this \
                 shell holds it"
            ));
            let src = skel.join(&rel);
            Some(Entry {
                rel,
                src,
                origin: Origin::Skel,
            })
        }
        None => {
            progress(&format!("no backup or skel holds {rel}; {empty}"));
            None
        }
    }
}

/// Every backup that was taken while `shell_id` was the shell on this machine,
/// newest first.
///
/// Backup directories are named `<yyyymmdd>-<compositor>-<shell being left
/// behind>`, and a backup only ever describes the desktop as it was with that
/// shell in charge — a switch saves the shell it is leaving, and the shared paths
/// inside it are that shell's version of them. Filtering by name is therefore how
/// a path belonging to one shell gets the copy of *that* shell rather than the
/// copy of whichever shell happened to leave most recently: the newest backup
/// overall for `gtk.css` after a switch away from DMS is DMS's `@import`, which
/// is the one import Noctalia does not want.
///
/// `compositor` is part of the name for the same reason as `shell_id`: two
/// compositors would each have their own copy of the same shell's desktop.
///
/// The order is by name descending, and the name starts with the day it was
/// taken, so the newest is first. Two backups cannot share a name — a second one
/// replaces the first — so there is nothing else to break the tie.
///
/// A backup taken with nothing running is named `…-<comp>-none` and is excluded
/// by construction: it holds the previous shell's era only by accident, and it
/// has no era of its own to give back.
pub(super) fn backups_for(
    backups_root: &Path,
    compositor_id: &str,
    shell_id: &str,
) -> Vec<PathBuf> {
    let suffix = format!("-{compositor_id}-{shell_id}");
    let mut dirs: Vec<PathBuf> = list_backups(backups_root)
        .into_iter()
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(&suffix))
        })
        .collect();
    dirs.sort();
    dirs.reverse();
    dirs
}

/// Every backup holding `rel`, newest first, whichever shell it belongs to.
///
/// Only [`discard_asides`] uses this: a copy a switch renamed aside has to be
/// reproduced byte for byte before it may be dropped, and *some* backup doing so
/// is the whole test — which backup it is says nothing about the copy, and
/// insisting on the newest one was leaving `.pre-*` files behind on disk that the
/// switch had already verified against an older directory.
pub(super) fn backups_holding(backups_root: &Path, rel: &str) -> Vec<PathBuf> {
    let mut dirs = list_backups(backups_root);
    dirs.sort();
    dirs.reverse();
    dirs.into_iter()
        .filter(|d| d.join("home").join(rel).exists())
        .collect()
}

/// The backup directories under `backups_root`, skipping hidden ones.
///
/// Hidden because a copy still being built, or a previous one left aside by an
/// interrupted replace, is not a backup anything should be sourcing files from.
pub(super) fn list_backups(backups_root: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(backups_root)
        .ok()
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .filter(|p| {
                    !p.file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with('.'))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Copy every entry into a staging directory and count what landed.
///
/// The staging directory is under `$HOME` rather than `/tmp` on purpose: the swap
/// that follows is a rename, and a rename cannot cross a filesystem. A `/tmp`
/// that happens to be tmpfs would quietly turn the atomic step into a copy.
pub(super) fn stage(
    entries: &[Entry],
    home: &Path,
    target_id: &str,
    stamp: &str,
) -> Result<PathBuf, String> {
    let root = home
        .join(".local/share/rakuos-shell-picker")
        .join(format!("staging-{target_id}-{stamp}"));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).map_err(|e| format!("cannot create {}: {e}", root.display()))?;

    for entry in entries {
        let to = root.join(&entry.rel);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        let (src_files, src_bytes) = measure(&entry.src);
        copy(&entry.src, &to).map_err(|e| format!("cannot stage {}: {e}", entry.rel))?;
        let (dst_files, dst_bytes) = measure(&to);
        if (src_files, src_bytes) != (dst_files, dst_bytes) {
            return Err(format!(
                "{} staged short: {dst_files}/{} files, {dst_bytes}/{} bytes",
                entry.rel, src_files, src_bytes
            ));
        }
    }
    Ok(root)
}
