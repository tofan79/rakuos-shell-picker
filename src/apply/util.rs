//! Small helpers every step shares: running a command, finding and signalling a
//! process, copying a tree, and measuring one.

use super::*;
use std::os::unix::fs::PermissionsExt;

pub(super) fn run(program: &str, args: &[&str]) -> std::io::Result<std::process::Output> {
    std::process::Command::new(program).args(args).output()
}

/// Every pid that is this shell, read from `/proc`.
///
/// Delegates to [`crate::shell::pids_matching`] so detection, stopping and
/// verification all agree: a shell whose process name differs from its binary —
/// Caelestia on the shared `quickshell` runtime — has to be found by the same
/// rule everywhere, and `Shell::running` uses that same function.
pub(super) fn pids_of(binary: &str, argv_match: &[&str]) -> Vec<u32> {
    crate::shell::pids_matching(binary, argv_match)
}

pub(super) fn signal(pids: &[u32], sig: &str) -> std::io::Result<()> {
    for pid in pids {
        // `/bin/kill` rather than libc: this binary has no unsafe dependency and
        // a missing signal is not worth adding one for.
        //
        // The result is checked. Discarding it here would let a switch report
        // having stopped the old shell while it is in fact still running and
        // still holding the notification bus, and the failure would surface later
        // somewhere much harder to read.
        let out = run("kill", &[sig, &pid.to_string()])?;
        if !out.status.success() {
            return Err(std::io::Error::other(format!(
                "kill {sig} {pid} said: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
    }
    Ok(())
}

/// Copy a file or directory tree.
pub(super) fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(from)?;
    if meta.is_symlink() {
        let target = std::fs::read_link(from)?;
        let _ = std::fs::remove_file(to);
        return std::os::unix::fs::symlink(target, to);
    }
    if meta.is_dir() {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy(&entry.path(), &to.join(entry.file_name()))?;
        }
        // Keep the mode, so an executable script stays executable in the skel.
        let mode = meta.permissions().mode();
        std::fs::set_permissions(to, std::fs::Permissions::from_mode(mode))?;
        return Ok(());
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(from, to)?;
    Ok(())
}

/// Whether the path a registry entry names is there at all — as a file, as a
/// directory, or as a link whose target is already gone.
///
/// `Path::exists()` follows the last of those and reports "not there", which is
/// how a link DMS 2.0 left pointing at a directory a switch had just discarded
/// used to survive every switch away and dangle in the home. Both lists that
/// clean the home mean "the path the registry names", and a link that points at
/// nothing is still that path.
pub(super) fn present(path: &Path) -> bool {
    path.exists() || path.is_symlink()
}

/// How many files and bytes a tree holds, following the same rules as `copy`.
pub(super) fn measure(dir: &Path) -> (usize, u64) {
    let mut files = 0;
    let mut bytes = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&current) else {
            continue;
        };
        if meta.is_symlink() {
            files += 1;
            continue;
        }
        if meta.is_dir() {
            let Ok(entries) = std::fs::read_dir(&current) else {
                continue;
            };
            for entry in entries.flatten() {
                stack.push(entry.path());
            }
        } else {
            files += 1;
            bytes += meta.len();
        }
    }
    (files, bytes)
}
