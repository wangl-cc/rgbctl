use rgbctl::{DeviceId, DeviceType};

use super::{DeviceSelector, ParseDeviceSelectorError, device_name};

fn dram(suffix: &str) -> DeviceId {
    DeviceId {
        device_type: DeviceType::Dram,
        suffix: suffix.to_owned(),
    }
}

#[test]
fn parses_and_formats_targets() {
    for (value, expected) in [
        ("all", DeviceSelector::All),
        ("dram", DeviceSelector::Type(DeviceType::Dram)),
        ("dram-1", DeviceSelector::Id(dram("1"))),
        (
            "dram-0000:01:00.0",
            DeviceSelector::Id(dram("0000:01:00.0")),
        ),
        ("dram-1-4.2", DeviceSelector::Id(dram("1-4.2"))),
    ] {
        let selector = value.parse::<DeviceSelector>().unwrap();
        assert_eq!(selector, expected);
        assert_eq!(selector.to_string(), value);
    }
}

#[test]
fn rejects_invalid_targets() {
    assert_eq!(
        "".parse::<DeviceSelector>(),
        Err(ParseDeviceSelectorError::Empty)
    );
    for value in ["unknown", "dram-", "dram/1", "dram-1/2"] {
        assert_eq!(
            value.parse::<DeviceSelector>(),
            Err(ParseDeviceSelectorError::Invalid(value.to_owned()))
        );
    }
}

#[test]
fn matches_hardware_identities_by_group_or_instance() {
    let devices = [dram("1"), dram("3")];
    for (selector, expected) in [
        ("all", vec!["dram-1", "dram-3"]),
        ("dram", vec!["dram-1", "dram-3"]),
        ("dram-3", vec!["dram-3"]),
        ("dram-2", vec![]),
    ] {
        let selector = selector.parse::<DeviceSelector>().unwrap();
        let selected: Vec<_> = devices
            .iter()
            .filter(|id| selector.matches(id))
            .map(device_name)
            .collect();
        assert_eq!(selected, expected, "{selector}");
    }
}
