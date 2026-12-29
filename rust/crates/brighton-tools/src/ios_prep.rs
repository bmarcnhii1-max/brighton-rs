//! `BrightonIOSPrep` command line (port of `tools/ios-prep/main.swift`).

use std::path::PathBuf;

use brighton_firmware::ios_preparation;
use brighton_firmware::keys::DeviceKind;

pub const USAGE: &str = "usage: BrightonIOSPrep components ios-tools output cydia-stage [iPod4,1|iPad1,1|iPod3,1]\n";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arguments {
    pub components: PathBuf,
    pub resources: PathBuf,
    pub output: PathBuf,
    pub cydia: PathBuf,
    pub device: DeviceKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    Usage,
    UnknownDevice(String),
}

/// Matches the device identifiers `BrightonDevice.all` holds.
pub fn parse_device(identifier: &str) -> Option<DeviceKind> {
    match identifier {
        "iPod4,1" => Some(DeviceKind::IPodTouch4),
        "iPad1,1" => Some(DeviceKind::IPad1),
        "iPod3,1" => Some(DeviceKind::IPodTouch3),
        _ => None,
    }
}

/// Parses the command arguments without the executable name.
pub fn parse_args(arguments: &[String]) -> Result<Arguments, ParseError> {
    if arguments.len() != 4 && arguments.len() != 5 {
        return Err(ParseError::Usage);
    }
    let identifier = if arguments.len() == 5 {
        arguments[4].as_str()
    } else {
        DeviceKind::IPodTouch4.identifier()
    };
    let device = parse_device(identifier)
        .ok_or_else(|| ParseError::UnknownDevice(identifier.to_owned()))?;
    Ok(Arguments {
        components: PathBuf::from(&arguments[0]),
        resources: PathBuf::from(&arguments[1]),
        output: PathBuf::from(&arguments[2]),
        cydia: PathBuf::from(&arguments[3]),
        device,
    })
}

/// Runs the command and returns the process exit code.
pub fn run(arguments: &[String]) -> u8 {
    let parsed = match parse_args(arguments) {
        Ok(parsed) => parsed,
        Err(ParseError::Usage) => {
            eprint!("{USAGE}");
            return 2;
        }
        Err(ParseError::UnknownDevice(identifier)) => {
            eprintln!("unknown device {identifier}");
            return 2;
        }
    };
    match ios_preparation::prepare(
        &parsed.components,
        &parsed.resources,
        &parsed.output,
        &parsed.cydia,
        None,
        parsed.device,
    ) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("ios preparation failed: {error}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn usage_and_unknown_devices() {
        assert_eq!(parse_args(&args(&[])), Err(ParseError::Usage));
        assert_eq!(
            parse_args(&args(&["components", "resources", "output"])),
            Err(ParseError::Usage)
        );
        assert_eq!(
            parse_args(&args(&["a", "b", "c", "d", "e", "f"])),
            Err(ParseError::Usage)
        );
        assert_eq!(
            parse_args(&args(&["a", "b", "c", "d", "iPod4,2"])),
            Err(ParseError::UnknownDevice("iPod4,2".to_owned()))
        );
        assert_eq!(
            run(&args(&["components", "resources", "output", "cydia", "iPod4,2"])),
            2
        );
    }

    #[test]
    fn default_and_explicit_devices() {
        let default = parse_args(&args(&["components", "resources", "output", "cydia"]))
            .expect("default device");
        assert_eq!(default.device, DeviceKind::IPodTouch4);
        assert_eq!(default.components, PathBuf::from("components"));
        assert_eq!(default.resources, PathBuf::from("resources"));
        assert_eq!(default.output, PathBuf::from("output"));
        assert_eq!(default.cydia, PathBuf::from("cydia"));

        for (identifier, device) in [
            ("iPod4,1", DeviceKind::IPodTouch4),
            ("iPad1,1", DeviceKind::IPad1),
            ("iPod3,1", DeviceKind::IPodTouch3),
        ] {
            let parsed =
                parse_args(&args(&["a", "b", "c", "d", identifier])).expect("known device");
            assert_eq!(parsed.device, device);
            assert_eq!(parsed.device.identifier(), identifier);
        }
    }
}
