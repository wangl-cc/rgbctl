//! One-shot CLI frontend for `rgbctl`.

mod cli;

use std::{error::Error as StdError, process::ExitCode};

use clap::Parser;
use cli::Command;
use rgbctl::{DeviceRegistry, DeviceSelector, RetryDisposition};

const EXIT_TEMPFAIL: u8 = 75;

fn main() -> ExitCode {
    let result = match Command::parse() {
        Command::List { target } => list(target.as_ref()),
        Command::Set(args) | Command::Apply { instance: args } => set(&args.target, &args.mode),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            report_error(&error);
            runtime_exit_code(error.retry_disposition())
        }
    }
}

fn list(target: Option<&DeviceSelector>) -> Result<(), rgbctl::Error> {
    let registry = DeviceRegistry::discover()?;
    let summaries = match target {
        Some(target) => registry.select(target)?,
        None => registry.summaries(),
    };
    if summaries.is_empty() {
        println!("no supported RGB devices found");
    }
    for device in summaries {
        println!(
            "{} [{}]: {} ({}) modes=[{}]",
            device.id,
            device.device_type,
            device.name,
            device.location,
            device.supported_modes.join(", ")
        );
    }
    Ok(())
}

fn set(target: &DeviceSelector, mode: &str) -> Result<(), rgbctl::Error> {
    let mut registry = DeviceRegistry::discover()?;
    let applied = registry.apply(target, mode)?;
    for device in applied {
        println!(
            "set: OK ({}={mode}; {}; {})",
            device.id, device.name, device.location
        );
    }
    Ok(())
}

fn report_error(error: &(dyn StdError + 'static)) {
    eprintln!("error: {error}");
    let mut source = error.source();
    while let Some(cause) = source {
        eprintln!("  caused by: {cause}");
        source = cause.source();
    }
}

fn runtime_exit_code(disposition: RetryDisposition) -> ExitCode {
    match disposition {
        RetryDisposition::AfterDelay => ExitCode::from(EXIT_TEMPFAIL),
        _ => ExitCode::FAILURE,
    }
}

#[cfg(test)]
mod tests {
    use std::process::ExitCode;

    use rgbctl::RetryDisposition;

    use super::runtime_exit_code;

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
}
