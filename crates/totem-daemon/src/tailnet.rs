//! Private HTTPS for the installed HapHome hub. Keep the listener on loopback and
//! run Serve in the foreground so an ordinary shutdown removes our route.
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use tokio::process::{Child, Command};
use tokio::time::{sleep, timeout};

const TARGET: &str = "http://127.0.0.1:8788";
const LIMIT: Duration = Duration::from_secs(3);

fn cli() -> Command {
    let mut cmd = Command::new("tailscale");
    cmd.stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    cmd
}

async fn read<T: serde::de::DeserializeOwned>(args: &[&str]) -> Option<T> {
    let output = timeout(LIMIT, cli().args(args).output()).await.ok()?.ok()?;
    if !output.status.success() {
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

fn authority(status: &Value) -> Option<String> {
    let name = status["Self"]["DNSName"].as_str()?.trim_end_matches('.');
    // Use only this node's own HTTPS-enabled name, never a peer or a supplied URL.
    if status["BackendState"] != "Running"
        || !name.ends_with(".ts.net")
        || !name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
        || !status["CertDomains"]
            .as_array()?
            .iter()
            .any(|domain| domain == name)
    {
        return None;
    }
    Some(format!("{name}:8788"))
}

pub async fn detect(addr: SocketAddr) -> Option<String> {
    if !totem_daemon::locate::haphome()
        || addr != SocketAddr::from(([127, 0, 0, 1], 8788))
        || std::env::var("HAPHOME_TAILSCALE").as_deref() == Ok("off")
    {
        return None;
    }
    authority(&read(&["status", "--json"]).await?)
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct Serve {
    #[serde(rename = "TCP")]
    tcp: BTreeMap<String, Value>,
    web: BTreeMap<String, Value>,
    allow_funnel: BTreeMap<String, bool>,
    foreground: BTreeMap<String, Serve>,
}

#[derive(Debug, PartialEq)]
enum Route {
    Free,
    Private,
    Conflict,
}

impl Serve {
    fn proxy_state(&self, host: &str) -> Route {
        let on_port = |key: &String| key.ends_with(":8788");
        if self
            .allow_funnel
            .iter()
            .any(|(key, enabled)| *enabled && on_port(key))
            || self.web.keys().any(|key| on_port(key) && key != host)
        {
            return Route::Conflict;
        }
        let mut route = match (self.tcp.get("8788"), self.web.get(host)) {
            (None, None) => Route::Free,
            (Some(tcp), Some(web))
                if tcp["HTTPS"] == true
                    && web["Handlers"].as_object().is_some_and(|m| m.len() == 1)
                    && web["Handlers"]["/"]["Proxy"] == TARGET =>
            {
                Route::Private
            }
            _ => Route::Conflict,
        };
        for session in self.foreground.values() {
            match session.proxy_state(host) {
                Route::Free => {}
                Route::Private if route == Route::Free => route = Route::Private,
                _ => return Route::Conflict,
            }
        }
        route
    }
}

async fn route(host: &str) -> Option<Route> {
    Some(
        read::<Serve>(&["serve", "status", "--json"])
            .await?
            .proxy_state(host),
    )
}

pub async fn active(host: &str) -> bool {
    route(host).await == Some(Route::Private)
}

/// Reuse a matching route without owning it. Never replace an existing service.
pub async fn start(host: &str) -> Result<Option<Child>, &'static str> {
    match route(host).await {
        Some(Route::Private) => return Ok(None),
        Some(Route::Free) => {}
        Some(Route::Conflict) => return Err("port 8788 is already in use by another route"),
        None => return Err("could not check Tailscale Serve status"),
    }
    let mut child = cli()
        .args(["serve", "--https=8788", TARGET])
        .stdout(Stdio::null())
        .spawn()
        .map_err(|_| "could not start Tailscale Serve")?;
    timeout(LIMIT, async {
        loop {
            sleep(Duration::from_millis(150)).await;
            if !matches!(child.try_wait(), Ok(None)) {
                return Err("Tailscale Serve exited, check your Serve permissions");
            }
            if active(host).await {
                return Ok(Some(child));
            }
        }
    })
    .await
    .unwrap_or(Err("Tailscale Serve did not confirm a private route"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_this_nodes_certified_name_can_receive_a_link() {
        let mut status = json!({"BackendState":"Running","Self":{"DNSName":"hub.example.ts.net."},
            "CertDomains":["hub.example.ts.net"]});
        assert_eq!(
            authority(&status).as_deref(),
            Some("hub.example.ts.net:8788")
        );
        status["Self"]["DNSName"] = json!("other.example.ts.net.");
        assert_eq!(authority(&status), None);
        status["Self"]["DNSName"] = json!("user@hub.example.ts.net");
        status["CertDomains"] = json!(["user@hub.example.ts.net"]);
        assert_eq!(authority(&status), None);
    }

    #[test]
    fn only_a_private_dedicated_proxy_is_reused() {
        let host = "hub.example.ts.net:8788";
        let route = |value| serde_json::from_value::<Serve>(value).unwrap().proxy_state(host);
        let private = json!({"TCP":{"8788":{"HTTPS":true}},
            "Web":{(host):{"Handlers":{"/":{"Proxy":TARGET}}}}});
        assert_eq!(route(json!({"TCP":{"443":{"HTTPS":true}}})), Route::Free);
        assert_eq!(route(private.clone()), Route::Private);
        assert_eq!(
            route(json!({"Foreground":{"session":private}})),
            Route::Private
        );
        assert_eq!(
            route(json!({"TCP":{"8788":{"HTTP":true}}})),
            Route::Conflict
        );
        let mut public = private.clone();
        public["AllowFunnel"] = json!({(host):true});
        assert_eq!(route(public), Route::Conflict);
        let mut other = private;
        other["Web"][host]["Handlers"]["/"]["Proxy"] = json!("http://127.0.0.1:9000");
        assert_eq!(route(other), Route::Conflict);
    }
}
