use clap::{Parser, error::ErrorKind};
use rgbctl::{DeviceId, DeviceType};

use super::{Command, TargetMode, parse_instance};
use crate::target::{DeviceSelector, ParseDeviceSelectorError};

fn parse(args: &[&str]) -> Result<Command, clap::Error> {
    Command::try_parse_from(std::iter::once("rgbctl").chain(args.iter().copied()))
}

#[test]
fn lists_all_devices_or_matches_a_target() {
    assert_eq!(parse(&["list"]).unwrap(), Command::List { target: None });
    assert_eq!(parse(&["list", "dram"]).unwrap(), Command::List {
        target: Some(DeviceSelector::Type(DeviceType::Dram)),
    });
    assert_eq!(parse(&["list", "dram-1"]).unwrap(), Command::List {
        target: Some(DeviceSelector::Id(DeviceId {
            device_type: DeviceType::Dram,
            suffix: "1".to_owned(),
        })),
    });
}

#[test]
fn set_and_apply_parse_the_same_target_and_mode() {
    for (target, mode, expected_target) in [
        ("dram", "off", DeviceSelector::Type(DeviceType::Dram)),
        (
            "dram-1",
            "rainbow",
            DeviceSelector::Id(DeviceId {
                device_type: DeviceType::Dram,
                suffix: "1".to_owned(),
            }),
        ),
        (
            "dram-0000:01:00.0",
            "off",
            DeviceSelector::Id(DeviceId {
                device_type: DeviceType::Dram,
                suffix: "0000:01:00.0".to_owned(),
            }),
        ),
    ] {
        let expected = TargetMode {
            target: expected_target,
            mode: mode.to_owned(),
        };
        assert_eq!(
            parse(&["set", target, mode]).unwrap(),
            Command::Set(expected.clone())
        );
        assert_eq!(
            parse(&["apply", &format!("{target}:{mode}")]).unwrap(),
            Command::Apply { instance: expected }
        );
    }
}

#[test]
fn parses_help_and_version() {
    for flag in ["-h", "--help"] {
        assert_eq!(parse(&[flag]).unwrap_err().kind(), ErrorKind::DisplayHelp);
    }
    for flag in ["-V", "--version"] {
        assert_eq!(
            parse(&[flag]).unwrap_err().kind(),
            ErrorKind::DisplayVersion
        );
    }
}

#[test]
fn rejects_unknown_or_malformed_arguments() {
    assert!(parse(&["rainbow"]).is_err());
    assert!(parse(&["list", "unknown"]).is_err());
    assert!(parse(&["list", "dram", "dram-1"]).is_err());
    assert!(parse(&["set", "dram"]).is_err());
    assert!(parse(&["set", "dram", "off", "extra"]).is_err());
    assert!(parse(&["apply", "dram-off"]).is_err());
    assert!(parse(&["apply", "dram:off:extra"]).is_err());

    for value in ["dram", ":off", "dram:"] {
        let error = parse_instance(value).unwrap_err();
        assert!(error.to_string().starts_with("expected TARGET:MODE"));
    }
    let error = parse_instance("dram:off:extra").unwrap_err();
    assert!(error.is::<ParseDeviceSelectorError>());
}
