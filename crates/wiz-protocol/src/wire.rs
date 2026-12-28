use std::net::{Ipv4Addr, SocketAddrV4};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::value::RawValue;

use crate::{
    Capabilities, DeviceInfo, Error, KelvinRange, LightMode, LightState, MacAddress, Rgb,
    StateUpdate,
};

pub(crate) const DISCOVER: &str = "registration";
pub(crate) const GET_STATE: &str = "getPilot";
pub(crate) const SET_STATE: &str = "setPilot";
pub(crate) const GET_SYSTEM: &str = "getSystemConfig";
pub(crate) const GET_MODEL: &str = "getModelConfig";

type Result<T> = std::result::Result<T, Error>;

#[derive(Serialize)]
struct Request<P> {
    method: &'static str,
    params: P,
}

#[derive(Serialize)]
pub(crate) struct Empty {}

pub(crate) fn encode(method: &'static str, params: impl Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec(&Request { method, params }).map_err(Error::Encode)
}

#[derive(Deserialize)]
struct Response<'a> {
    method: String,
    #[serde(borrow)]
    result: Option<&'a RawValue>,
    #[serde(borrow)]
    error: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct RemoteError {
    code: i32,
    #[serde(default)]
    message: String,
}

pub(crate) fn decode<T: DeserializeOwned>(
    bytes: &[u8],
    method: &'static str,
    target: SocketAddrV4,
) -> Result<Option<T>> {
    let malformed = |source| Error::Decode {
        method,
        target,
        source,
    };
    let reply: Response<'_> = serde_json::from_slice(bytes).map_err(malformed)?;
    if reply.method != method {
        return Ok(None);
    }
    if let Some(error) = reply.error {
        let RemoteError { code, message } = serde_json::from_str(error.get()).map_err(malformed)?;
        return Err(Error::Remote {
            method,
            target,
            code,
            message,
        });
    }
    let result = reply
        .result
        .ok_or(Error::MissingResult { method, target })?;
    serde_json::from_str(result.get())
        .map(Some)
        .map_err(malformed)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Registration {
    phone_mac: &'static str,
    phone_ip: Ipv4Addr,
    register: bool,
    id: &'static str,
}

pub(crate) fn discovery_request(source: Ipv4Addr) -> Result<Vec<u8>> {
    // A reply goes to the sender. These fields are still required for a probe
    // with register=false, even though no push subscription is requested.
    let phone_ip = if source.is_unspecified() {
        Ipv4Addr::new(192, 0, 2, 1)
    } else {
        source
    };
    encode(
        DISCOVER,
        Registration {
            phone_mac: "020000000001",
            phone_ip,
            register: false,
            id: "1",
        },
    )
}

#[derive(Deserialize)]
pub(crate) struct Identity {
    pub mac: MacAddress,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Pilot {
    mac: Option<MacAddress>,
    state: bool,
    dimming: Option<u8>,
    r: Option<u8>,
    g: Option<u8>,
    b: Option<u8>,
    temp: Option<u16>,
    scene_id: Option<u16>,
}

impl From<Pilot> for LightState {
    fn from(pilot: Pilot) -> Self {
        let rgb = match (pilot.r, pilot.g, pilot.b) {
            (Some(red), Some(green), Some(blue)) => Some(Rgb { red, green, blue }),
            _ => None,
        };
        Self {
            mac: pilot.mac,
            power: pilot.state,
            brightness: pilot.dimming.filter(|value| *value <= 100),
            rgb,
            temperature: pilot.temp.filter(|value| *value != 0),
            scene: pilot.scene_id.filter(|value| *value != 0),
        }
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PilotUpdate {
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dimming: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    r: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    g: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    b: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temp: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scene_id: Option<u16>,
}

impl TryFrom<StateUpdate> for PilotUpdate {
    type Error = Error;

    fn try_from(update: StateUpdate) -> Result<Self> {
        if update == StateUpdate::default() {
            return Err(Error::InvalidInput(
                "a state update needs at least one field",
            ));
        }
        if update
            .brightness
            .is_some_and(|value| !(1..=100).contains(&value))
        {
            return Err(Error::InvalidInput("brightness must be from 1 through 100"));
        }
        let mut pilot = Self {
            state: update.power,
            dimming: update.brightness,
            ..Self::default()
        };
        match update.mode {
            Some(LightMode::Rgb(rgb)) => {
                pilot.r = Some(rgb.red);
                pilot.g = Some(rgb.green);
                pilot.b = Some(rgb.blue);
            }
            Some(LightMode::Temperature(kelvin)) => {
                if !(1000..=12000).contains(&kelvin) {
                    return Err(Error::InvalidInput(
                        "temperature must be from 1000 through 12000 K",
                    ));
                }
                pilot.temp = Some(kelvin);
            }
            Some(LightMode::Scene(0)) => {
                return Err(Error::InvalidInput("scene ID must be positive"));
            }
            Some(LightMode::Scene(id)) => pilot.scene_id = Some(id),
            None => {}
        }
        Ok(pilot)
    }
}

#[derive(Deserialize)]
pub(crate) struct Ack {
    pub success: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SystemConfig {
    mac: MacAddress,
    module_name: Option<String>,
    fw_version: Option<String>,
    drv_conf: Option<Vec<u8>>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ModelConfig {
    min_dim_level: Option<u8>,
    nowc: Option<u8>,
    cct_range: Option<Vec<u16>>,
}

impl SystemConfig {
    pub(crate) fn into_info(self, model: ModelConfig) -> DeviceInfo {
        let hardware = self
            .module_name
            .as_deref()
            .and_then(|module| module.split('_').nth(1))
            .unwrap_or_default();
        let matches = |marker: &str| hardware.contains(marker);
        let rgb = matches("RGB");
        let tunable_white = matches("TW");
        let dimmable_white = matches("DW") || matches("DIM");
        let socket = matches("SOCKET");
        let temperature_range = match model.cct_range.as_deref() {
            Some([_, min, max, _] | [min, max]) if *min > 0 && min < max => Some(KelvinRange {
                min: *min,
                max: *max,
            }),
            _ => None,
        };
        let white_channels = model
            .nowc
            .or_else(|| self.drv_conf.as_ref()?.get(1).copied());
        let min_brightness = model
            .min_dim_level
            .filter(|value| (1..=100).contains(value));
        let capabilities = Capabilities {
            brightness: if socket {
                Some(false)
            } else if rgb || tunable_white || dimmable_white || min_brightness.is_some() {
                Some(true)
            } else {
                None
            },
            rgb: if rgb {
                Some(true)
            } else if socket || dimmable_white || tunable_white {
                Some(false)
            } else {
                None
            },
            tunable_white: if tunable_white
                || temperature_range.is_some()
                || white_channels == Some(2)
            {
                Some(true)
            } else if socket || dimmable_white || white_channels.is_some_and(|count| count < 2) {
                Some(false)
            } else {
                None
            },
            min_brightness,
            temperature_range,
        };
        DeviceInfo {
            mac: self.mac,
            module: self.module_name,
            firmware: self.fw_version,
            capabilities,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn encodes_partial_updates_with_wiz_field_names() {
        let test_cases = [
            (
                StateUpdate {
                    power: Some(false),
                    ..StateUpdate::default()
                },
                json!({"state": false}),
            ),
            (
                StateUpdate {
                    brightness: Some(50),
                    mode: Some(LightMode::Rgb(Rgb {
                        red: 255,
                        green: 0,
                        blue: 16,
                    })),
                    ..StateUpdate::default()
                },
                json!({"dimming": 50, "r": 255, "g": 0, "b": 16}),
            ),
            (
                StateUpdate {
                    mode: Some(LightMode::Temperature(4000)),
                    ..StateUpdate::default()
                },
                json!({"temp": 4000}),
            ),
            (
                StateUpdate {
                    mode: Some(LightMode::Scene(6)),
                    ..StateUpdate::default()
                },
                json!({"sceneId": 6}),
            ),
        ];
        for (update, expected) in test_cases {
            let request = encode(SET_STATE, PilotUpdate::try_from(update).unwrap()).unwrap();
            let request: Value = serde_json::from_slice(&request).unwrap();
            assert_eq!(request, json!({"method": "setPilot", "params": expected}));
        }
    }

    #[test]
    fn rejects_empty_or_out_of_range_updates() {
        for update in [
            StateUpdate::default(),
            StateUpdate {
                brightness: Some(0),
                ..StateUpdate::default()
            },
            StateUpdate {
                brightness: Some(101),
                ..StateUpdate::default()
            },
            StateUpdate {
                mode: Some(LightMode::Temperature(999)),
                ..StateUpdate::default()
            },
            StateUpdate {
                mode: Some(LightMode::Temperature(12001)),
                ..StateUpdate::default()
            },
            StateUpdate {
                mode: Some(LightMode::Scene(0)),
                ..StateUpdate::default()
            },
        ] {
            assert!(matches!(
                PilotUpdate::try_from(update),
                Err(Error::InvalidInput(_))
            ));
        }
    }

    #[test]
    fn reads_state_with_missing_optional_fields_and_ignores_firmware_extensions() {
        let target = SocketAddrV4::new(Ipv4Addr::LOCALHOST, crate::PORT);
        let reply = br#"{"method":"getPilot","env":"pro","result":{"mac":"AB:00:CD:00:EF:12","state":false,"sceneId":0,"temp":2700,"rssi":-42,"extra":{"new":true}}}"#;
        let state: LightState = decode::<Pilot>(reply, GET_STATE, target)
            .unwrap()
            .unwrap()
            .into();
        assert_eq!(state.mac.unwrap().to_string(), "ab00cd00ef12");
        assert!(!state.power);
        assert_eq!(state.brightness, None);
        assert_eq!(state.rgb, None);
        assert_eq!(state.scene, None);
        assert_eq!(state.temperature, Some(2700));
    }

    #[test]
    fn matching_method_without_result_is_invalid() {
        let target = SocketAddrV4::new(Ipv4Addr::LOCALHOST, crate::PORT);
        assert!(matches!(
            decode::<Ack>(br#"{"method":"setPilot","result":null}"#, SET_STATE, target),
            Err(Error::MissingResult { .. })
        ));
    }
}
