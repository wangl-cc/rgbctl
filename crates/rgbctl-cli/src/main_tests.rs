use std::{error::Error as StdError, fmt, io, process::ExitCode, sync::Arc};

use rgbctl::{
    DeviceId, DeviceSummary, DeviceType, RetryDisposition, UnavailableDevice, UnavailableReason,
};

use super::{CommandError, render_list, render_set, render_skipped, runtime_exit_code};
use crate::target::DeviceSelector;

#[derive(Debug)]
struct ProbeError(io::Error);

impl fmt::Display for ProbeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("probe failed")
    }
}

impl StdError for ProbeError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(&self.0)
    }
}

fn dram(suffix: &str) -> DeviceId {
    DeviceId {
        device_type: DeviceType::Dram,
        suffix: suffix.to_owned(),
    }
}

fn summary(suffix: &str) -> DeviceSummary {
    DeviceSummary {
        id: dram(suffix),
        name: "Fake Device".to_owned(),
        location: format!("bus @ {suffix}"),
        supported_modes: &["off", "pulse"],
    }
}

fn unavailable(suffix: &str, reason: UnavailableReason) -> UnavailableDevice {
    UnavailableDevice {
        id: dram(suffix),
        location: format!("bus @ {suffix}"),
        reason,
        source: Arc::new(ProbeError(io::Error::other("injected cause"))),
    }
}

#[test]
fn list_renders_only_devices_matching_the_target() {
    let devices = [summary("1"), summary("3")];
    assert_eq!(
        render_list(&devices, &[], None).unwrap(),
        "dram-1 [dram]: Fake Device (bus @ 1) modes=[off, pulse]\n\
         dram-3 [dram]: Fake Device (bus @ 3) modes=[off, pulse]\n"
    );
    assert_eq!(
        render_list(&devices, &[], Some(&DeviceSelector::Id(dram("3")))).unwrap(),
        "dram-3 [dram]: Fake Device (bus @ 3) modes=[off, pulse]\n"
    );
}

#[test]
fn list_explains_why_matching_devices_are_unavailable() {
    let devices = [summary("1")];
    let unavailable = [
        unavailable("2", UnavailableReason::Incompatible),
        unavailable("3", UnavailableReason::Unverified),
    ];
    let unverified = "dram-3 [dram]: unverified (bus @ 3): probe failed: injected cause\n";
    assert_eq!(
        render_list(&devices, &unavailable, None).unwrap(),
        format!(
            "dram-1 [dram]: Fake Device (bus @ 1) modes=[off, pulse]\n\
             dram-2 [dram]: incompatible (bus @ 2): probe failed: injected cause\n\
             {unverified}"
        )
    );
    assert_eq!(
        render_list(&devices, &unavailable, Some(&DeviceSelector::Id(dram("3")))).unwrap(),
        unverified
    );
}

#[test]
fn list_without_a_target_accepts_an_empty_system() {
    assert_eq!(
        render_list(&[], &[], None).unwrap(),
        "no supported RGB devices found\n"
    );
}

#[test]
fn set_renders_every_changed_device() {
    assert_eq!(
        render_set(&[summary("1"), summary("3")], &DeviceSelector::All, "off").unwrap(),
        "set: OK (dram-1=off; Fake Device; bus @ 1)\n\
         set: OK (dram-3=off; Fake Device; bus @ 3)\n"
    );
}

#[test]
fn set_warns_about_skipped_devices_once_writing_has_started() {
    let unavailable = [
        unavailable("2", UnavailableReason::Incompatible),
        unavailable("4", UnavailableReason::Incompatible),
    ];
    let cause = || Box::new(io::Error::other("injected cause"));
    let skipped = |suffix| {
        format!(
            "warning: skipped dram-{suffix} [dram]: incompatible (bus @ {suffix}): probe failed: injected cause\n"
        )
    };
    let partial_failure = Err(rgbctl::Error::Apply {
        id: dram("3"),
        completed_devices: 1,
        total_devices: 2,
        source: cause(),
    });
    for result in [Ok(vec![summary("1")]), partial_failure] {
        assert_eq!(
            render_skipped(&result, &unavailable, &DeviceSelector::All),
            skipped("2") + &skipped("4")
        );
        assert_eq!(
            render_skipped(&result, &unavailable, &DeviceSelector::Id(dram("4"))),
            skipped("4")
        );
    }

    let rejected = Err(rgbctl::Error::UnsupportedMode {
        id: dram("1"),
        source: cause(),
    });
    assert_eq!(
        render_skipped(&rejected, &unavailable, &DeviceSelector::All),
        ""
    );
}

#[test]
fn explicit_targets_matching_no_device_fail_without_retry() {
    let target = DeviceSelector::Id(dram("2"));
    for error in [
        render_list(
            &[summary("1")],
            &[unavailable("3", UnavailableReason::Unverified)],
            Some(&target),
        )
        .unwrap_err(),
        render_set(&[], &target, "off").unwrap_err(),
    ] {
        assert_eq!(
            error.to_string(),
            "no discovered devices matched target \"dram-2\""
        );
        assert_eq!(error.retry_disposition(), RetryDisposition::Never);
    }
}

#[test]
fn device_errors_name_the_device_and_keep_their_cause() {
    for (error, message) in [
        (
            rgbctl::Error::Unavailable {
                id: dram("3"),
                source: Arc::new(io::Error::other("injected cause")),
            },
            "dram-3: device is unavailable; no lighting was changed",
        ),
        (
            rgbctl::Error::UnsupportedMode {
                id: dram("1"),
                source: Box::new(io::Error::other("injected cause")),
            },
            "dram-1: unsupported lighting mode",
        ),
        (
            rgbctl::Error::Apply {
                id: dram("2"),
                completed_devices: 1,
                total_devices: 3,
                source: Box::new(io::Error::other("injected cause")),
            },
            "dram-2: mode application failed (after 1/3 completed devices)",
        ),
    ] {
        let error = CommandError::from(error);
        assert_eq!(error.to_string(), message);
        assert_eq!(error.source().unwrap().to_string(), "injected cause");
    }
}

#[test]
fn retry_dispositions_map_to_the_process_protocol() {
    assert_eq!(
        runtime_exit_code(RetryDisposition::Never),
        ExitCode::from(1)
    );
    assert_eq!(
        runtime_exit_code(RetryDisposition::AfterDelay),
        ExitCode::from(75)
    );
}
