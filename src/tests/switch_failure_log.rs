use super::*;
use crate::compositor::hyprland::shells::dms::SHELL as DMS;
use crate::failure_log::Operation;
use crate::session::State;

fn scratch(name: &str) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir()
        .join("rakuos-shell-picker-tests")
        .join("switch-failure-log")
        .join(name);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("home")).unwrap();
    let home = root.join("home");
    (root, home)
}

fn roots_for(home: &Path, backups_root: PathBuf) -> Roots {
    Roots {
        home: home.to_path_buf(),
        backups_root,
        logs_root: home.join(".local/state/rakuos/shell-picker/logs"),
        state_file: home.join(".local/state/rakuos/shell-picker/state.toml"),
    }
}

#[test]
fn a_backup_that_cannot_be_written_leaves_a_failure_log_and_points_to_it() {
    let (root, home) = scratch("backup-fails");
    // A regular file where the backup directory has to go makes the copy
    // impossible, whoever runs the test.
    let blocker = root.join("not-a-directory");
    std::fs::write(&blocker, "x").unwrap();
    let roots = roots_for(&home, blocker.join("backups"));

    let mut steps: Vec<String> = Vec::new();
    let outcome = everything(
        &crate::compositor::HYPRLAND,
        Some("hyprland"),
        &DMS,
        None,
        &roots,
        false,
        &mut |line| steps.push(line.to_string()),
    );

    let Outcome::Failed(line) = outcome else {
        panic!("a backup that cannot be written must fail the switch");
    };
    assert!(line.contains("backup failed"), "{line}");
    assert!(
        line.contains("Details: ~/.local/state/rakuos/shell-picker/logs/dms/"),
        "the message must say where the log is: {line}"
    );

    // The panel's first line is the operation id, and it is the same id that
    // names the operation inside the file.
    let id = steps
        .first()
        .and_then(|s| s.strip_prefix("operation "))
        .unwrap_or_else(|| panic!("first step must be the operation id: {steps:?}"))
        .to_string();

    let dir = roots.logs_root.join("dms");
    let logs: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".log"))
        .collect();
    assert_eq!(logs.len(), 1, "exactly one failure, one log");
    let body = std::fs::read_to_string(logs[0].path()).unwrap();
    assert!(body.contains(&format!("operation : {id}")), "{body}");
    assert!(body.contains("stage=backup"), "{body}");
    assert!(body.contains("backup failed"), "{body}");
    assert!(
        logs[0].path().with_extension("toml").is_file(),
        "the metadata sits next to the log"
    );
}

#[test]
fn a_refusal_is_not_a_failure_and_leaves_no_file() {
    let (root, home) = scratch("refusal");
    let roots = roots_for(&home, root.join("backups"));

    // The running compositor is Hyprland and the tab clicked belongs to the fake
    // one: the guard says no before anything is copied.
    let outcome = everything(
        &crate::compositor::fake::FAKE,
        Some("hyprland"),
        &DMS,
        None,
        &roots,
        false,
        &mut |_| {},
    );

    match outcome {
        Outcome::Failed(line) => assert!(!line.contains("Details:"), "{line}"),
        Outcome::Done(line) => panic!("a cross-compositor switch must be refused: {line}"),
    }
    assert!(
        !roots.logs_root.exists(),
        "a refusal must not create the logs directory"
    );
}

#[test]
fn a_success_writes_no_log_but_is_remembered() {
    let (root, home) = scratch("success");
    let roots = roots_for(&home, root.join("backups"));
    let operation = Operation::begin("hyprland", None, "dms", &home);

    let outcome = conclude(
        &operation,
        Outcome::Done("switched to Dux Shell".into()),
        None,
        &roots,
    );

    assert!(matches!(outcome, Outcome::Done(ref l) if l == "switched to Dux Shell"));
    assert!(!roots.logs_root.exists(), "a success is not written down");

    let state = State::from_path(&roots.state_file).unwrap();
    assert_eq!(state.active.as_deref(), Some("dms"));
    assert_eq!(state.compositor.as_deref(), Some("hyprland"));
}

#[test]
fn a_failure_log_that_cannot_be_written_does_not_change_the_outcome() {
    let (root, home) = scratch("unwritable");
    let blocker = root.join("file");
    std::fs::write(&blocker, "x").unwrap();
    let mut roots = roots_for(&home, root.join("backups"));
    roots.logs_root = blocker.join("logs");
    let operation = Operation::begin("hyprland", Some("noctalia"), "dms", &home);

    let outcome = conclude(
        &operation,
        Outcome::Failed("start: boom.".into()),
        Some("start"),
        &roots,
    );

    match outcome {
        Outcome::Failed(line) => assert_eq!(line, "start: boom."),
        Outcome::Done(line) => panic!("must stay a failure: {line}"),
    }
    // The failure is still remembered, just without a log to point at.
    let state = State::from_path(&roots.state_file).unwrap();
    let failure = state.failure_of("dms").expect("failure recorded");
    assert_eq!(failure.stage, "start");
    assert_eq!(failure.log, None);
}

#[test]
fn a_failed_stage_is_recorded_under_its_own_name() {
    let (root, home) = scratch("stage-name");
    let roots = roots_for(&home, root.join("backups"));
    let mut operation = Operation::begin("hyprland", Some("noctalia"), "dms", &home);
    operation.note("starting Dux Shell");

    let outcome = conclude(
        &operation,
        Outcome::Failed("start: dms exited. Your previous configuration is back.".into()),
        Some("start"),
        &roots,
    );

    let Outcome::Failed(line) = outcome else {
        panic!("still a failure");
    };
    assert!(
        line.contains("Details: ~/.local/state/rakuos/shell-picker/logs/dms/"),
        "{line}"
    );
    let meta_file = std::fs::read_dir(roots.logs_root.join("dms"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "toml"))
        .expect("metadata written");
    let meta: crate::failure_log::Metadata =
        toml::from_str(&std::fs::read_to_string(meta_file).unwrap()).unwrap();
    assert_eq!(meta.stage, "start");
    assert_eq!(meta.from.as_deref(), Some("noctalia"));
}

#[test]
fn a_failure_is_remembered_with_its_log_and_a_later_success_forgets_it() {
    let (root, home) = scratch("remembered");
    let roots = roots_for(&home, root.join("backups"));

    let first = Operation::begin("hyprland", Some("noctalia"), "dms", &home);
    let Outcome::Failed(_) = conclude(
        &first,
        Outcome::Failed("start: boom.".into()),
        Some("start"),
        &roots,
    ) else {
        panic!("still a failure");
    };
    let state = State::from_path(&roots.state_file).unwrap();
    let failure = state.failure_of("dms").expect("failure recorded");
    assert_eq!(failure.stage, "start");
    let log = failure.log.clone().expect("the log path is recorded");
    assert!(log.is_file(), "the recorded log exists: {}", log.display());
    assert_eq!(
        state.active, None,
        "a failure never changes the active shell"
    );

    let second = Operation::begin("hyprland", Some("noctalia"), "dms", &home);
    conclude(&second, Outcome::Done("ok".into()), None, &roots);
    let state = State::from_path(&roots.state_file).unwrap();
    assert_eq!(state.last_failure, None);
    assert_eq!(state.active.as_deref(), Some("dms"));
}

#[test]
fn a_refusal_leaves_the_state_file_alone() {
    let (root, home) = scratch("refusal-state");
    let roots = roots_for(&home, root.join("backups"));
    let operation = Operation::begin("hyprland", None, "dms", &home);

    conclude(
        &operation,
        Outcome::Failed("refused: nothing to do.".into()),
        None,
        &roots,
    );

    assert!(!roots.state_file.exists(), "a refusal is not an event");
}
