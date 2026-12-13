//! Native Nanoleaf Essentials lights. No Apple Home or Matter credentials are involved.
//! https://nanoleaf.atlassian.net/wiki/spaces/nlapid/pages/2296381472/
mod thread;

use crate::catalog::Validated;
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{net::IpAddr, time::Duration};
use tokio::sync::{mpsc, oneshot, watch};
use totem_adapter_sdk::{
    adapter_ack_name, adapter_ack_schema,
    http::{EgressPolicy, HttpClient, HttpClientConfig},
    schemas,
    totem_core::{PrincipalKind, Schema},
    AdapterApp, AdapterRuntime, HandlerResponse, RequestContext, SdkError, SdkResult,
};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, &'static str>;
const WIFI_ERROR: &str = "Nanoleaf Wi-Fi request failed. Check the address and API token.";
const BAD: &str = "Invalid light state";
const PAIR_ERROR: &str =
    "Open the bulb's API pairing window in the Nanoleaf app and try again within 30 seconds.";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Section {
    pub enabled: bool,
    pub devices: Vec<Device>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub name: String,
    pub owned_prefix: String,
    pub host: String,
    pub model: String,
    pub secret_handle: Option<String>,
    pub allowed_cidrs: Vec<String>,
}

pub(crate) fn address(host: &str, model: &str) -> Result<IpAddr> {
    let ip = host
        .parse::<IpAddr>()
        .map_err(|_| "Enter a numeric IP address")?;
    match (model, ip) {
        ("NL45", IpAddr::V6(v6)) if v6.is_unique_local() => Ok(ip),
        ("NL75K1", IpAddr::V4(v4)) if v4.is_private() => Ok(ip),
        _ => Err(
            "NL45 needs a local Thread IPv6 address. NL75K1 needs a private Wi-Fi IPv4 address.",
        ),
    }
}

impl Device {
    pub(crate) fn validate(&self) -> std::result::Result<(), String> {
        let ip = address(&self.host, &self.model)?;
        if self
            .secret_handle
            .as_deref()
            .is_none_or(|s| !s.starts_with("secret://"))
            || !totem_adapter_vault::network::ip_in_cidrs(ip, &self.allowed_cidrs)
            || !self
                .allowed_cidrs
                .iter()
                .all(|c| totem_core::is_strictly_local_cidr(c))
        {
            return Err(
                "Nanoleaf requires a vault handle and a matching local address policy".into(),
            );
        }
        Ok(())
    }
}

fn wifi(ip: IpAddr) -> Result<HttpClient> {
    HttpClient::new(
        HttpClientConfig::new(EgressPolicy::local_only([format!("{ip}/32")]))
            .request_timeout(Duration::from_secs(4))
            .max_response_bytes(16384),
    )
    .map_err(|_| WIFI_ERROR)
}

fn valid_token(token: &str) -> bool {
    (16..=128).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub(crate) async fn pair(values: &Validated) -> Result<Validated> {
    let mut paired = values.clone();
    for item in values.items("devices") {
        let text = |key: &str| item.get(key).and_then(Value::as_str).ok_or(BAD);
        let key = format!("devices.{}.credential", text("name")?);
        let Some(credential) = paired.secrets.get_mut(&key) else {
            continue;
        };
        let ip = address(text("host")?, text("model")?)?;
        if ip.is_ipv6() {
            *credential = Zeroizing::new(thread::Session::pair(ip, credential).await?);
        } else {
            if credential.as_str() == "pair" {
                #[derive(Deserialize)]
                struct Authorization {
                    auth_token: String,
                }
                let response: Authorization = wifi(ip)?
                    .request_json::<(), _>(
                        Method::POST,
                        &format!("http://{ip}:16021/api/v1/new"),
                        None,
                        None,
                    )
                    .await
                    .map_err(|_| PAIR_ERROR)?;
                *credential = Zeroizing::new(response.auth_token);
            }
            if !valid_token(credential) {
                return Err(PAIR_ERROR);
            }
        }
    }
    Ok(paired)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Power,
    Level,
    Hue,
    Saturation,
    White,
}
use Field::*;
type Change = (Field, Option<u16>);
const READ: [Change; 5] = [
    (Power, None),
    (Level, None),
    (Hue, None),
    (Saturation, None),
    (White, None),
];
impl Field {
    fn path(self) -> &'static str {
        match self {
            Power => "lb/0/oo",
            Level => "lb/0/pb",
            Hue => "lb/0/hu",
            Saturation => "lb/0/sa",
            White => "lb/0/ct",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Power => "on",
            Level => "brightness",
            Hue => "hue",
            Saturation => "sat",
            White => "ct",
        }
    }
}

fn command(schema: &str, body: Value) -> Result<Vec<Change>> {
    let mut out = Vec::new();
    let mut set = |field, n: f64, min: f64, max: f64, scale: f64| {
        if !(min..=max).contains(&n) {
            return Err("Light value out of range");
        }
        out.push((field, Some((n * scale).round() as u16)));
        Ok(())
    };
    match schema {
        "switch@1" => set(
            Power,
            u8::from(body["on"].as_bool().ok_or(BAD)?) as f64,
            0.,
            1.,
            1.,
        )?,
        "brightness@1" => set(Level, body["level"].as_f64().ok_or(BAD)?, 0., 1., 100.)?,
        "color_temp@1" => set(White, body["kelvin"].as_f64().ok_or(BAD)?, 1200., 6500., 1.)?,
        "color@1" => {
            let color: schemas::ColorRequest = serde_json::from_value(body).map_err(|_| BAD)?;
            if let Some(h) = color.hue {
                set(Hue, h, 0., 360., 1.)?
            }
            if let Some(s) = color.saturation {
                set(Saturation, s, 0., 1., 100.)?
            }
        }
        _ => return Err(BAD),
    }
    if out.is_empty() {
        return Err(BAD);
    }
    Ok(out)
}

fn wifi_body(changes: &[Change]) -> Value {
    let mut body = json!({});
    for &(field, value) in changes {
        let Some(n) = value else { continue };
        body[field.key()] = json!({"value":if field==Power{json!(n!=0)}else{json!(n)}});
    }
    body
}

fn wifi_state(state: &Value) -> Result<Vec<u32>> {
    READ.iter()
        .map(|(field, _)| {
            let v = &state[field.key()]["value"];
            if *field == Power {
                v.as_bool().map(u32::from)
            } else {
                v.as_u64().and_then(|v| v.try_into().ok())
            }
            .ok_or(BAD)
        })
        .collect()
}

struct Light {
    ip: IpAddr,
    token: Zeroizing<String>,
    session: Option<thread::Session>,
    http: Option<HttpClient>,
}

// Never include the request URL in a failure. Its path contains the API token.
fn wifi_failure(error: SdkError) -> &'static str {
    match error {
        SdkError::HttpTransport(_) | SdkError::Timeout(_) => "Could not reach the device",
        _ => WIFI_ERROR,
    }
}

impl Light {
    async fn transfer(&mut self, changes: &[Change]) -> Result<Vec<u32>> {
        if let Some(client) = &self.http {
            let url = Zeroizing::new(format!(
                "http://{}:16021/api/v1/{}/",
                self.ip,
                self.token.as_str()
            ));
            if changes[0].1.is_some() {
                let state_url = Zeroizing::new(format!("{}state", url.as_str()));
                client
                    .request_bytes(Method::PUT, &state_url, Some(&wifi_body(changes)), None)
                    .await
                    .map_err(wifi_failure)?;
                return Ok(Vec::new());
            }
            let info: Value = client.get_json(&url).await.map_err(wifi_failure)?;
            return wifi_state(&info["state"]);
        }
        let mut session = match self.session.take() {
            Some(s) => s,
            None => thread::Session::connect(self.ip, &self.token).await?,
        };
        let data = session.transfer(changes).await?;
        self.session = Some(session);
        Ok(data)
    }
}

pub(crate) fn definitions() -> Vec<Schema> {
    vec![
        schemas::switch_schema(),
        schemas::brightness_schema(),
        schemas::color_schema(),
        schemas::color_temp_schema(),
        adapter_ack_schema(),
    ]
}

struct Work {
    changes: Vec<Change>,
    reply: oneshot::Sender<Result<()>>,
}
pub(crate) struct State {
    tx: watch::Sender<Option<mpsc::Sender<Work>>>,
    path: String,
    ip: IpAddr,
    token: Zeroizing<String>,
}

fn failure(message: &'static str) -> SdkError {
    SdkError::handler("nanoleaf", message)
}

pub(crate) fn build(device: &Device, token: String) -> SdkResult<AdapterApp<State>> {
    let ip = address(&device.host, &device.model).map_err(failure)?;
    if !valid_token(&token) {
        return Err(failure("Invalid saved token"));
    }
    let path = format!("{}/light", device.owned_prefix);
    let names = vec![
        schemas::switch(),
        schemas::brightness(),
        schemas::color(),
        schemas::color_temp(),
    ];
    let mut builder = AdapterApp::builder(&device.name, &device.owned_prefix)?
        .principal_kind(PrincipalKind::ExternalUntrusted)
        .register_schemas(definitions())
        .emit_schema(adapter_ack_name())
        .emit_schemas(names.clone())
        .accept_schemas(names.clone())
        .egress_local_only(device.allowed_cidrs.clone())
        .with_state(State {
            tx: watch::channel(None).0,
            path: path.clone(),
            ip,
            token: Zeroizing::new(token),
        })
        .mount_thing(&path, names.clone(), names.clone())?;
    for schema in names {
        builder = builder.on_request::<Value, _, _>(
            &path,
            schema,
            |req: RequestContext<State>, body| async move {
                let changes = command(req.schema().as_str(), body).map_err(failure)?;
                let tx = req
                    .runtime
                    .state()
                    .tx
                    .borrow()
                    .clone()
                    .ok_or_else(|| failure("Starting light"))?;
                let (reply, rx) = oneshot::channel();
                tx.try_send(Work { changes, reply })
                    .map_err(|_| failure("Light busy"))?;
                rx.await
                    .map_err(|_| failure("Light stopped"))?
                    .map_err(failure)?;
                Ok(HandlerResponse::with_schema(
                    adapter_ack_name(),
                    json!({"ok":true}),
                ))
            },
        )?;
    }
    builder.on_run(run).build()
}

fn facts(data: &[u32]) -> Result<[Value; 4]> {
    let &[on, level, hue, sat, ct] = data else {
        return Err(BAD);
    };
    if on > 1 {
        return Err("The bulb returned an invalid power reading");
    }
    if level > 100 {
        return Err("The bulb returned an invalid brightness reading");
    }
    // Inactive colour channels may have no current value. Do not let them
    // suppress valid power, brightness or the other colour mode.
    Ok([
        json!({"on":on!=0}),
        json!({"level":level as f64/100.}),
        if hue <= 360 && sat <= 100 { json!({"hue":hue,"saturation":sat as f64/100.}) } else { Value::Null },
        if (1200..=6500).contains(&ct) { json!({"kelvin":ct}) } else { Value::Null },
    ])
}

async fn run(rt: AdapterRuntime<State>) -> SdkResult<()> {
    let state = rt.state();
    let (tx, mut rx) = mpsc::channel::<Work>(8);
    state.tx.send_replace(Some(tx));
    let mut light = Light {
        ip: state.ip,
        token: state.token.clone(),
        session: None,
        http: if state.ip.is_ipv4() {
            Some(wifi(state.ip).map_err(failure)?)
        } else {
            None
        },
    };
    let mut stop = rt.shutdown();
    let mut poll = tokio::time::interval(Duration::from_secs(15));
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let handle = rt
        .thing(&state.path)
        .ok_or_else(|| failure("Missing light"))?;
    let mut last = None;
    loop {
        tokio::select! {
            _=stop.changed()=>return Ok(()),
            _=poll.tick()=>{},
            Some(work)=rx.recv()=>{
                if work.reply.is_closed(){continue}
                let result=rt.track(light.transfer(&work.changes).await.map(|_|()));
                let _=work.reply.send(result);
                if result.is_err(){continue}
            }
        }
        let Ok(values) = rt.track(light.transfer(&READ).await.and_then(|v| facts(&v))) else {
            continue;
        };
        for (i, name) in [
            schemas::switch(),
            schemas::brightness(),
            schemas::color(),
            schemas::color_temp(),
        ]
        .into_iter()
        .enumerate()
        {
            if !values[i].is_null() && last
                .as_ref()
                .is_none_or(|old: &[Value; 4]| old[i] != values[i])
            {
                handle.emit(name, values[i].clone())?;
            }
        }
        last = Some(values);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_inactive_colour_mode_does_not_hide_the_light() {
        let values = facts(&[1, 40, 210, 75, 0]).unwrap();
        assert_eq!(values[0], json!({"on": true}));
        assert_eq!(values[1], json!({"level": 0.4}));
        assert_eq!(values[2]["hue"], 210);
        assert!(values[3].is_null());
        assert!(facts(&[1, 40, 65535, 65535, 3000]).unwrap()[2].is_null());
    }

    #[test]
    fn wifi_light_maps_to_standard_controls() {
        let state = json!({"on":{"value":true},"brightness":{"value":40},"hue":{"value":210},
            "sat":{"value":75},"ct":{"value":3200}});
        let values = facts(&wifi_state(&state).unwrap()).unwrap();
        assert_eq!(values[0], json!({"on":true}));
        assert_eq!(values[1], json!({"level":0.4}));
        assert_eq!(values[2]["saturation"], 0.75);
        for (index, schema) in ["switch@1", "brightness@1", "color@1", "color_temp@1"]
            .iter()
            .enumerate()
        {
            let payload = wifi_body(&command(schema, values[index].clone()).unwrap());
            for (k, v) in payload.as_object().unwrap() {
                assert_eq!(v, &state[k]);
            }
        }
        assert!(command("brightness@1", json!({"level":2})).is_err());
        assert!(wifi_state(&json!({})).is_err());
        assert!(address("203.0.113.1", "NL75K1").is_err());
        assert!(address("::1", "NL45").is_err());
    }
}
