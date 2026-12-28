use std::io;

use serde_json::{Value, json};
use tokio::net::UdpSocket;

const SIMULATED_MAC: &str = "02000000ab01";
const SIMULATED_MODULE: &str = "SIMULATED_RGB";

/// Serve a single in-memory bulb on the caller's loopback socket.
pub async fn serve(socket: UdpSocket) -> io::Result<()> {
    let mut buffer = vec![0; 65_507];
    let mut pilot = json!({
        "mac": SIMULATED_MAC,
        "state": false,
        "dimming": 50,
        "sceneId": 0,
        "temp": 3000
    });
    loop {
        let (size, sender) = socket.recv_from(&mut buffer).await?;
        let Ok(request) = serde_json::from_slice::<Value>(&buffer[..size]) else {
            continue;
        };
        let Some(method) = request["method"].as_str() else {
            continue;
        };
        let result = match method {
            "registration" if request["params"]["register"] == false => {
                json!({"mac": SIMULATED_MAC})
            }
            "getPilot" => pilot.clone(),
            "getSystemConfig" => json!({
                "mac": SIMULATED_MAC,
                "moduleName": SIMULATED_MODULE,
                "fwVersion": "simulated"
            }),
            "getModelConfig" => {
                json!({"nowc": 2, "cctRange": [2200, 2700, 6500, 6500], "minDimLevel": 10})
            }
            "setPilot" => json!({"success": apply_update(&mut pilot, &request["params"])}),
            _ => {
                let reply = json!({
                    "method": method,
                    "error": { "code": -32601, "message": "Method not found" }
                });
                socket.send_to(&serde_json::to_vec(&reply)?, sender).await?;
                continue;
            }
        };
        let reply = json!({"method": method, "env": "pro", "result": result});
        socket.send_to(&serde_json::to_vec(&reply)?, sender).await?;
    }
}

fn apply_update(pilot: &mut Value, params: &Value) -> bool {
    let (Some(pilot), Some(params)) = (pilot.as_object_mut(), params.as_object()) else {
        return false;
    };
    if params
        .get("dimming")
        .is_some_and(|value| !matches!(value.as_u64(), Some(10..=100)))
        || params
            .get("temp")
            .is_some_and(|value| !matches!(value.as_u64(), Some(2700..=6500)))
    {
        return false;
    }
    if ["temp", "r", "sceneId"]
        .iter()
        .any(|key| params.contains_key(*key))
    {
        for key in ["temp", "r", "g", "b"] {
            pilot.remove(key);
        }
        pilot.insert("sceneId".into(), json!(0));
    }
    for key in ["state", "dimming", "temp", "r", "g", "b", "sceneId"] {
        if let Some(value) = params.get(key) {
            pilot.insert(key.into(), value.clone());
        }
    }
    true
}
