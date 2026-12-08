use std::process::Command;

fn rgbctl(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rgbctl"))
        .args(args)
        .output()
        .expect("rgbctl should run")
}

#[test]
fn help_and_version_exit_successfully_without_hardware_access() {
    for args in [&["--help"][..], &["--version"][..]] {
        let output = rgbctl(args);
        assert!(output.status.success(), "arguments: {args:?}");
        assert!(!output.stdout.is_empty(), "arguments: {args:?}");
        assert!(output.stderr.is_empty(), "arguments: {args:?}");
    }
}

#[test]
fn missing_command_displays_help_and_exits_two() {
    let output = rgbctl(&[]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Usage: rgbctl <COMMAND>"));
}

#[test]
fn apply_is_hidden_from_top_level_help() {
    let help = rgbctl(&["--help"]);
    assert!(
        !String::from_utf8_lossy(&help.stdout)
            .lines()
            .any(|line| line.split_whitespace().next() == Some("apply"))
    );

    let apply_help = rgbctl(&["apply", "--help"]);
    assert!(apply_help.status.success());
    assert!(String::from_utf8_lossy(&apply_help.stdout).contains("rgbctl apply <TARGET:MODE>"));
}

#[test]
fn malformed_systemd_instance_exits_two_before_hardware_access() {
    let output = rgbctl(&["apply", "dram+off"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("expected TARGET:MODE"));
}

#[test]
fn unsupported_target_exits_two_before_hardware_access() {
    let output = rgbctl(&["list", "unknown"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unsupported device target"));
}
