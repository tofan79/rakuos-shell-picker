//! Step 5 and its undo: moving the old paths aside, moving the new ones in, and
//! putting everything back if a later step fails.
//!
//! Nothing here deletes. A path that was in the way is renamed aside, and the
//! list of those renames (`Aside`) is what `restore` and `discard_asides` read.

use super::*;

/// A path that was renamed aside, so a rollback knows where to find it.
#[derive(Debug)]
pub(super) struct Aside {
    /// Where it used to live, relative to `$HOME`.
    pub(super) rel: String,
    /// Where the previous version was moved to, absolute.
    ///
    /// `None` means there was no previous version: the path did not exist before
    /// the switch. Rolling that back is not a rename, it is a removal, and getting
    /// it wrong leaves the new shell's configuration sitting on disk after a
    /// rollback that claimed to have undone it.
    pub(super) kept: Option<PathBuf>,
}

/// Move the staged paths into place, renaming whatever was there aside.
///
/// Both halves are renames within one filesystem, so neither can be interrupted
/// halfway. If the second one fails the first is undone before returning, which
/// is why the error carries the asides it managed to create.
pub(super) fn swap(
    entries: &[Entry],
    staging: &Path,
    home: &Path,
    target_id: &str,
    stamp: &str,
    progress: &mut dyn FnMut(&str),
) -> Result<Vec<Aside>, (String, Vec<Aside>)> {
    let mut asides = Vec::new();

    for entry in entries {
        let from = staging.join(&entry.rel);
        let to = home.join(&entry.rel);
        let parent = match to.parent() {
            Some(p) => p,
            None => return Err((format!("{} has no parent directory", to.display()), asides)),
        };
        if let Err(e) = std::fs::create_dir_all(parent) {
            return Err((format!("cannot create {}: {e}", parent.display()), asides));
        }

        let kept = if to.exists() {
            let kept = parent.join(format!(
                ".{}.pre-{target_id}-{stamp}",
                entry.rel.rsplit('/').next().unwrap_or(&entry.rel)
            ));
            if let Err(e) = std::fs::rename(&to, &kept) {
                return Err((format!("cannot move your {} aside: {e}", entry.rel), asides));
            }
            Some(kept)
        } else {
            None
        };

        // Recorded before the second rename, so a failure there is undone by the
        // same restore path as everything else rather than by a special case.
        let aside = Aside {
            rel: entry.rel.clone(),
            kept: kept.clone(),
        };

        if let Err(e) = std::fs::rename(&from, &to) {
            asides.push(aside);
            return Err((format!("cannot put {} in place: {e}", entry.rel), asides));
        }

        match &kept {
            Some(k) => progress(&format!(
                "{} replaced from the {}; the old one is at {}",
                entry.rel,
                entry.origin.label(),
                k.display()
            )),
            None => progress(&format!(
                "{} created from the {} (there was no previous one)",
                entry.rel,
                entry.origin.label()
            )),
        }
        asides.push(aside);
    }

    Ok(asides)
}

/// Put the renamed-aside paths back.
pub(super) fn restore(asides: &[Aside], home: &Path) -> bool {
    let mut ok = true;
    for aside in asides {
        let to = home.join(&aside.rel);
        match &aside.kept {
            Some(kept) => {
                if to.exists() {
                    let _ = std::fs::remove_dir_all(&to);
                }
                match std::fs::rename(kept, &to) {
                    Ok(()) => crate::logging::info(&format!("restored {}", aside.rel)),
                    Err(e) => {
                        crate::logging::error(&format!("cannot restore {}: {e}", aside.rel));
                        ok = false;
                    }
                }
            }
            None => {
                // Nothing was here before, so the switch put it here. Leaving it
                // behind means the old shell comes back reading a configuration
                // that was written for the new one.
                if to.exists() {
                    match std::fs::remove_dir_all(&to) {
                        Ok(()) => crate::logging::info(&format!("removed {}", aside.rel)),
                        Err(e) => {
                            crate::logging::error(&format!(
                                "cannot remove the {} this switch created: {e}",
                                aside.rel
                            ));
                            ok = false;
                        }
                    }
                }
            }
        }
    }
    ok
}

/// Throw away the rollback copies a finished switch renamed aside.
///
/// They exist for exactly one thing: the rollback that a failed `start` or
/// `verify` would have triggered. Both have succeeded by the time this runs, so
/// no path in the code can read them again — undoing the switch later reads the
/// backup instead. Leaving them on disk costs a file per path per switch, and
/// because most of them live inside a directory that is itself backed up, each
/// generation was being copied into the next backup too.
///
/// "The backup already holds this" is checked, never assumed: the aside is only
/// dropped when **some** backup contains that exact path with the same number of
/// files and the same number of bytes, and which backup that is does not matter —
/// the question is whether the bytes are safe somewhere, not where. Checking only
/// the newest one was the bug this replaced: after a switch the newest directory
/// belongs to the shell just left, and an aside taken from the shell before it
/// matched an older one instead, so six verified copies were left on disk as
/// `.pre-*` clutter that nothing would ever read again.
///
/// An aside no backup holds is kept, because after the swap it may be the only
/// copy left of what was there. [`crate::switch::backup_sources_for`] makes that
/// the rare case rather than the rule — the target's own config and state are
/// copied with the outgoing shell's, so an aside taken from the shell being
/// switched *to* is reproduced too — but a backup that could not be re-taken
/// leaves an outgoing shell's last write unheld, and that copy is then kept.
///
/// Returns how many were removed and how many were kept.
pub(super) fn discard_asides(asides: &[Aside], backups_root: &Path) -> (usize, usize) {
    let mut dropped = 0;
    let mut held = 0;
    for aside in asides {
        let Some(from) = &aside.kept else {
            continue;
        };
        if !from.exists() {
            continue;
        }

        let identical = backups_holding(backups_root, &aside.rel)
            .iter()
            .any(|root| measure(from) == measure(&root.join("home").join(&aside.rel)));
        if !identical {
            crate::logging::info(&format!(
                "kept {}, which no backup reproduces byte for byte",
                from.display()
            ));
            held += 1;
            continue;
        }

        let removed = if from.is_dir() && !from.is_symlink() {
            std::fs::remove_dir_all(from)
        } else {
            std::fs::remove_file(from)
        };
        match removed {
            Ok(()) => dropped += 1,
            Err(err) => {
                crate::logging::error(&format!(
                    "cannot remove {} after a successful switch: {err}",
                    from.display()
                ));
                held += 1;
            }
        }
    }
    (dropped, held)
}

/// Take the backup again, now that the outgoing shell has stopped.
///
/// The copy is written before anything is installed, which is the order that
/// makes the install reversible. It also means the shell being left was alive
/// while it was taken, and it goes on running through the whole install: Noctalia
/// wrote two clipboard entries and a notification history between its backup and
/// its stop, and [`clean`] then found a backup that no longer described the file
/// on disk and quite correctly kept the file rather than delete a version it had
/// no copy of. The machine was left with a state directory the switch had just
/// said it removed.
///
/// Stopping the shell closes that window. Nothing can write to its own state
/// after it exits, so taking the same sources into the same directory once more
/// records the last thing it wrote, and the byte-for-byte test [`clean`] runs
/// then passes for the right reason: the backup describes the file because the
/// file cannot have changed since.
///
/// A failure here is reported rather than fatal. The copy taken before the
/// install is still on disk and still verified, and every path whose live copy
/// has moved on is kept by `clean` — the behaviour before this ran, with none of
/// the worse cases.
pub(super) fn refresh_backup(
    outgoing: &'static Shell,
    target: &'static Shell,
    home: &Path,
    backups_root: &Path,
    backup_root: &Path,
    compositor: &dyn Compositor,
    progress: &mut dyn FnMut(&str),
) {
    let Some(name) = backup_root.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    let sources = crate::switch::backup_sources_for(home, compositor, Some(outgoing), target);
    match crate::backup::Backup::create(backups_root, name, &sources, home) {
        Ok(fresh) => {
            let line = format!(
                "took the backup again now that {} has stopped: {} files, holding what it last wrote",
                outgoing.display_name,
                fresh.file_count(),
            );
            progress(&line);
        }
        Err(err) => {
            let line = format!(
                "could not take the backup again after {} stopped, keeping the one taken before: {err:#}",
                outgoing.display_name,
            );
            progress(&line);
        }
    }
}
