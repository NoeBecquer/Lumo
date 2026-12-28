use std::{fmt, net::SocketAddrV4, str::FromStr};

use serde::{Deserialize, Serialize};

/// Stable device identifier, displayed as twelve lowercase hexadecimal digits.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Deserialize)]
#[serde(try_from = "String")]
pub struct MacAddress([u8; 6]);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("expected a six-octet hexadecimal MAC address")]
pub struct InvalidMac;

impl FromStr for MacAddress {
    type Err = InvalidMac;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if !value.is_ascii() {
            return Err(InvalidMac);
        }
        let stride = match value.as_bytes() {
            [_, _, separator @ (b':' | b'-'), ..]
                if value.len() == 17
                    && value
                        .as_bytes()
                        .iter()
                        .skip(2)
                        .step_by(3)
                        .all(|byte| byte == separator) =>
            {
                3
            }
            bytes if bytes.len() == 12 => 2,
            _ => return Err(InvalidMac),
        };
        let mut octets = [0; 6];
        for (index, octet) in octets.iter_mut().enumerate() {
            let start = index * stride;
            let pair = &value[start..start + 2];
            if !pair.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(InvalidMac);
            }
            *octet = u8::from_str_radix(pair, 16).map_err(|_| InvalidMac)?;
        }
        Ok(Self(octets))
    }
}

impl TryFrom<String> for MacAddress {
    type Error = InvalidMac;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl fmt::Display for MacAddress {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for octet in self.0 {
            write!(formatter, "{octet:02x}")?;
        }
        Ok(())
    }
}

impl Serialize for MacAddress {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct DiscoveredDevice {
    pub mac: MacAddress,
    pub endpoint: SocketAddrV4,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct Rgb {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}

/// A state reported by the bulb. Optional fields are absent on some models or in some modes.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct LightState {
    pub mac: Option<MacAddress>,
    pub power: bool,
    pub brightness: Option<u8>,
    pub rgb: Option<Rgb>,
    pub temperature: Option<u16>,
    pub scene: Option<u16>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LightMode {
    Rgb(Rgb),
    Temperature(u16),
    Scene(u16),
}

/// A partial update. Omitted values are left to the bulb.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StateUpdate {
    pub power: Option<bool>,
    /// Brightness percentage from 1 through 100. Some bulbs have a higher minimum.
    pub brightness: Option<u8>,
    pub mode: Option<LightMode>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct KelvinRange {
    pub min: u16,
    pub max: u16,
}

/// Capabilities inferred from the model name and reported configuration.
/// A missing flag means there was insufficient information.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Capabilities {
    pub brightness: Option<bool>,
    pub rgb: Option<bool>,
    pub tunable_white: Option<bool>,
    pub min_brightness: Option<u8>,
    pub temperature_range: Option<KelvinRange>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct DeviceInfo {
    pub mac: MacAddress,
    pub module: Option<String>,
    pub firmware: Option<String>,
    pub capabilities: Capabilities,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_normalizes_supported_syntax() {
        let compact: MacAddress = "AB00CD00EF12".parse().unwrap();
        for text in ["ab-00-cd-00-ef-12", "AB:00:CD:00:EF:12"] {
            let separated: MacAddress = text.parse().unwrap();
            assert_eq!(compact, separated);
        }
        assert_eq!(compact.to_string(), "ab00cd00ef12");
        assert_eq!(
            serde_json::to_string(&compact).unwrap(),
            r#""ab00cd00ef12""#
        );
    }

    #[test]
    fn mac_rejects_bad_separators_and_non_hex_octets() {
        for text in [
            "",
            "AB:CD-EF:00:11:22",
            "AB000000000Z",
            "+B0000000000",
            "éB0000000000",
        ] {
            assert_eq!(text.parse::<MacAddress>(), Err(InvalidMac));
        }
    }
}
