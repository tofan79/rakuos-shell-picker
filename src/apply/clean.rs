//! Clearing what the outgoing shell generated, so the incoming one does not
//! inherit it: caches, settings and templates that belong to the shell being left.

use super::*;

/// Take the outgoing shell's own files off the machine.
///
/// Runs only at the tail of a switch: the backup is written, read back and
/// re-checked, and the new shell has already proved itself alive. Nothing here
/// is allowed to delete on trust. A path goes only when the backup taken for
/// this very switch reproduces it byte for byte — the same test
/// [`discard_asides`] applies to the copies it drops, for the same reason: a
/// backup that no longer describes what is on disk is not a way back, it is a
/// reason to leave the file alone.
///
/// The paths are the shell's `config_dir`, its `state_dir`, its
/// `generated_paths` — the themes it renders into shared directories and would
/// render again on its next start — and its `companion_paths`, where the
/// companion programs kept their data while this shell was in charge. See
/// [`crate::shell::Identity::generated_paths`] and
/// [`crate::shell::Identity::companion_paths`].
///
/// Then its `discard_paths`, which are outside that rule on purpose: they are
/// the files and caches the shell wrote that hold no data, so there is nothing
/// for a backup to reproduce and nothing for a check to protect. They are
/// deleted on their own terms, with only the ownership guard left. See
/// [`crate::shell::Identity::discard_paths`].
///
/// A mismatch is now the exception it reads like. [`refresh_backup`] has taken
/// the copy again since the shell stopped, so a file that has moved on since is
/// one the shell somehow wrote after it exited, or a backup that could not be
/// re-taken. The file is then kept and said out loud, which is the honest
/// outcome: cleaner than it was, and not a delete on a backup that has gone
/// stale.
/// Whether `rel` is a generated file both shells render, which the target owns
/// but never wrote during this switch.
///
/// `generated_paths` is the one kind of overlap the registry allows on purpose:
/// two shells rendering `gtk.css` from their own palettes is not a bug. `clean`
/// leaves such a path for the target to write, which is right when it did — but
/// a target whose theme only renders on a wallpaper change can start without
/// touching it at all, and the outgoing shell's sheet would then be the one GTK
/// reads, `@import` and all. The mtime is the only signal available for "the
/// target wrote it": the switch started before any install or start step, so a
/// file older than `started` still holds the outgoing shell's bytes.
pub(super) fn stale_generated(
    rel: &str,
    live: &Path,
    target: &Shell,
    started: std::time::SystemTime,
) -> bool {
    // Filesystems commonly round mtimes to whole seconds. Treat a file written
    // within the same second that the switch started as fresh; otherwise a
    // target's new render can compare just before `started` and be removed.
    let cutoff = started
        .checked_sub(Duration::from_secs(1))
        .unwrap_or(std::time::UNIX_EPOCH);
    target.generated_paths.contains(&rel)
        && !std::fs::metadata(live)
            .and_then(|meta| meta.modified())
            .is_ok_and(|modified| modified >= cutoff)
}

pub(super) fn clean(
    outgoing: &Shell,
    target: &Shell,
    home: &Path,
    backups_root: &Path,
    backup_root: &Path,
    started: std::time::SystemTime,
    progress: &mut dyn FnMut(&str),
) -> (usize, usize) {
    let mut removed = 0;
    let mut kept = 0;

    // The backups are the reason any of this can be undone, which makes them the
    // one thing on disk this function must never remove: neither a path inside
    // them nor a path that contains them. Nothing in the registry is anywhere
    // near `~/.local/share/backups`, but a path declared one directory too high
    // would take the recovery copies away with the config — and the byte-for-byte
    // check below would not stop it, because the backup does contain itself.
    // `no_declared_path_can_reach_the_backups` is the registry-side half of this;
    // this is the half that refuses even so.
    let reaches_backups =
        |live: &Path| live.starts_with(backups_root) || backups_root.starts_with(live);

    // The guard applies to both lists below and is asked for by the same
    // reasoning in both: the swap wrote every path in `target.skel_extra_paths`
    // moments ago, so removing a path the incoming shell owns would take away
    // the shell that is starting. A future registry that gave two shells the
    // same `config_dir` is caught here too — and two shells declaring the same
    // companion data, which would be the same mistake one level out.
    //
    // Asked after the existence check rather than before it, because `kept`
    // counts what was kept: a path nobody has written anything to is not a file
    // the target rescued, and `generated_paths` makes that common — most of the
    // entries a shell declares have never landed on this machine.
    let target_owns = |rel: &str| {
        target.config_dir == Some(rel)
            || target.state_dir == Some(rel)
            || target.skel_extra_paths.contains(&rel)
            || target.generated_paths.contains(&rel)
            || target.companion_paths.contains(&rel)
    };

    for rel in [outgoing.config_dir, outgoing.state_dir]
        .into_iter()
        .flatten()
        .chain(outgoing.generated_paths.iter().copied())
        .chain(outgoing.companion_paths.iter().copied())
    {
        let live = home.join(rel);
        // `present`, not `exists`: DMS 2.0 spells a companion path twice, and the
        // older spelling is a link back to the directory this same loop removes
        // first, so the link points at nothing by the time its turn comes. The
        // link is still the path the registry names. See `present`.
        if !present(&live) {
            continue;
        }

        if reaches_backups(&live) {
            progress(&format!(
                "refusing to remove {rel}; it reaches the backups, which a switch never cleans"
            ));
            kept += 1;
            continue;
        }

        if target_owns(rel) {
            if !stale_generated(rel, &live, target, started) {
                progress(&format!(
                    "not cleaning {rel}: {} owns the same path",
                    target.display_name
                ));
                kept += 1;
                continue;
            }
            progress(&format!(
                "cleaning {rel}: {} owns the same path but has not written it this switch",
                target.display_name
            ));
        }

        let copy = backup_root.join("home").join(rel);
        // `present` here too: the copy of a symlinked companion is a link, and it
        // dangles inside the backup for the same reason it dangles in the home.
        if !present(&copy) || measure(&live) != measure(&copy) {
            let line = format!(
                "kept {rel}: the backup taken for this switch does not hold it byte for byte"
            );
            progress(&line);
            kept += 1;
            continue;
        }

        let result = if live.is_dir() && !live.is_symlink() {
            std::fs::remove_dir_all(&live)
        } else {
            std::fs::remove_file(&live)
        };
        match result {
            Ok(()) => {
                progress(&format!(
                    "removed {rel}; it is still in {}",
                    backup_root.display()
                ));
                removed += 1;
            }
            Err(err) => {
                let line = format!("cannot remove {rel} after a successful switch: {err}");
                progress(&line);
                kept += 1;
            }
        }
    }

    // The list with no data in it. No byte-for-byte comparison, because the
    // check this function is built on exists to stop a delete from losing
    // something a person wrote — and `every_discard_path_is_never_preserved`
    // fails the suite if any of these is reachable from a path a switch backs
    // up. There is nothing here to lose, which is the whole reason the list
    // exists.
    for rel in outgoing.discard_paths {
        let live = home.join(rel);
        // `present`, not `exists`: DMS 2.0 leaves `.cache/DankMaterialShell`
        // pointing at `.cache/dms`, the entry discarded just above it, so by the
        // time the loop reaches the link its target is gone. A link that points at
        // nothing is still the entry this list names, and leaving it behind is
        // exactly what naming it here is meant to prevent. See `present`.
        if !present(&live) {
            continue;
        }

        if reaches_backups(&live) {
            progress(&format!(
                "refusing to discard {rel}; it reaches the backups, which a switch never cleans"
            ));
            kept += 1;
            continue;
        }

        if target_owns(rel) {
            progress(&format!(
                "not discarding {rel}: {} owns the same path",
                target.display_name
            ));
            kept += 1;
            continue;
        }

        let result = if live.is_dir() && !live.is_symlink() {
            std::fs::remove_dir_all(&live)
        } else {
            std::fs::remove_file(&live)
        };
        match result {
            Ok(()) => {
                progress(&format!(
                    "discarded {rel}; it holds no data, so no copy was taken"
                ));
                removed += 1;
            }
            Err(err) => {
                let line = format!("cannot discard {rel} after a successful switch: {err}");
                progress(&line);
                kept += 1;
            }
        }
    }

    (removed, kept)
}

/// Prevent a restored DMS profile from executing the outgoing shell's
/// `~/.config/matugen/config.toml`. DMS carries its own templates; user templates
/// are an opt-in that cannot safely survive a switch from a shell that owned the
/// global Matugen config directory.
pub(super) fn disable_user_matugen_templates(home: &Path) -> Result<(), String> {
    let path = home.join(".config/dms/settings.json");
    let contents = std::fs::read_to_string(&path)
        .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let mut found = 0;
    let mut updated = String::with_capacity(contents.len());
    for line in contents.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if trimmed.starts_with("\"runUserMatugenTemplates\"") {
            found += 1;
            let (prefix, value) = line
                .split_once(':')
                .ok_or_else(|| "invalid runUserMatugenTemplates setting".to_string())?;
            let leading = &value[..value.len() - value.trim_start().len()];
            let value = value.trim_start();
            let token_end = value
                .find(|ch: char| ch == ',' || ch.is_whitespace())
                .unwrap_or(value.len());
            if !matches!(&value[..token_end], "true" | "false") {
                return Err("runUserMatugenTemplates is not a boolean".to_string());
            }
            updated.push_str(prefix);
            updated.push(':');
            updated.push_str(leading);
            updated.push_str("false");
            updated.push_str(&value[token_end..]);
        } else {
            updated.push_str(line);
        }
    }
    if found != 1 {
        return Err(format!(
            "expected one runUserMatugenTemplates setting in {}, found {found}",
            path.display()
        ));
    }
    if updated != contents {
        std::fs::write(&path, updated)
            .map_err(|err| format!("cannot update {}: {err}", path.display()))?;
    }
    Ok(())
}
