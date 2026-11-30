// SPDX-License-Identifier: GPL-2.0-or-later

use std::process::Command;

fn rgbctl(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rgbctl"))
        .args(args)
        .output()
        .expect("rgbctl should run")
}

#[test]
fn help_and_version_exit_successfully_without_hardware_access() {
    for args in [&[][..], &["--help"][..], &["--version"][..]] {
        let output = rgbctl(args);
        assert!(output.status.success(), "arguments: {args:?}");
        assert!(!output.stdout.is_empty(), "arguments: {args:?}");
        assert!(output.stderr.is_empty(), "arguments: {args:?}");
    }
}

#[test]
fn malformed_systemd_instance_exits_two_before_hardware_access() {
    let output = rgbctl(&["apply", "dram+off"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("expected DEVICE:MODE"));
}

#[test]
fn unsupported_device_exits_two_before_hardware_access() {
    let output = rgbctl(&["probe", "gpu"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unsupported device"));
}

#[test]
fn unsupported_mode_exits_two_before_hardware_access() {
    let output = rgbctl(&["set", "dram", "on"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unsupported mode"));
}
