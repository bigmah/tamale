//! Where your other Macs are on Tailscale, for when they aren't on this network: asked of the
//! Tailscale that's installed here, which knows each machine by the name its Mac gives itself.

use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;

/// Where its command is. An app opened from the Finder has little on its PATH, and the app
/// has the command in it whether or not it was ever installed for the terminal.
const COMMANDS: [&str; 4] = [
    "tailscale",
    "/usr/local/bin/tailscale",
    "/opt/homebrew/bin/tailscale",
    "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
];

/// A machine on your tailnet, other than this one.
#[derive(Clone, PartialEq, Debug)]
pub struct Peer {
    pub name: String,
    pub address: String,
    pub online: bool,
}

/// The machines on your tailnet: none without Tailscale, or while it's off.
pub async fn peers() -> Vec<Peer> {
    for command in COMMANDS {
        let asked = tokio::process::Command::new(command)
            .args(["status", "--json"])
            // The app's own program is its command only when told to be.
            .env("TAILSCALE_BE_CLI", "1")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output();
        let Ok(Ok(said)) = tokio::time::timeout(Duration::from_secs(5), asked).await else {
            continue;
        };
        if said.status.success()
            && let Ok(status) = serde_json::from_slice(&said.stdout)
        {
            return read(&status);
        }
    }
    Vec::new()
}

/// The machines in what `tailscale status --json` says.
fn read(status: &Value) -> Vec<Peer> {
    // Off, it still lists the machines it knew.
    if status["BackendState"] != "Running" {
        return Vec::new();
    }
    let Some(peers) = status["Peer"].as_object() else {
        return Vec::new();
    };
    peers
        .values()
        .filter_map(|peer| {
            Some(Peer {
                name: peer["HostName"].as_str()?.to_string(),
                address: peer["TailscaleIPs"].get(0)?.as_str()?.to_string(),
                online: peer["Online"].as_bool().unwrap_or(false),
            })
        })
        .collect()
}

/// The address of the one machine that goes by `name`. A Mac that was set up again can be
/// there twice, the old one never to be online again; when that doesn't settle it, neither is
/// taken for it.
pub fn address_of(name: &str, peers: &[Peer]) -> Option<String> {
    let named: Vec<&Peer> = peers
        .iter()
        .filter(|peer| crate::rail::same_name(&peer.name, name))
        .collect();
    let online: Vec<&Peer> = named.iter().copied().filter(|peer| peer.online).collect();
    match (named.as_slice(), online.as_slice()) {
        ([only], _) | (_, [only]) => Some(only.address.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn peer(name: &str, address: &str, online: bool) -> Value {
        json!({ "HostName": name, "TailscaleIPs": [address, "fd7a::1"], "Online": online })
    }

    #[test]
    fn a_mac_is_found_by_the_name_it_gives_itself() {
        let mut status = json!({
            "BackendState": "Running",
            "Self": peer("here", "100.0.0.1", true),
            "Peer": {
                "a": peer("Tony’s Mac mini", "100.0.0.2", true),
                "b": peer("Tony’s Mac mini 2", "100.0.0.3", false),
                "c": { "HostName": "half there", "TailscaleIPs": null },
            },
        });
        let peers = read(&status);
        assert_eq!(peers.len(), 2);
        let at = |name: &str| address_of(name, &peers);
        assert_eq!(at("Tony's Mac mini").as_deref(), Some("100.0.0.2"));
        // One that's offline now is remembered for when it isn't.
        assert_eq!(at("Tony’s Mac mini 2").as_deref(), Some("100.0.0.3"));
        assert_eq!(at("here"), None);
        assert_eq!(at(""), None);
        status["BackendState"] = json!("Stopped");
        assert_eq!(read(&status), []);
        assert_eq!(read(&json!({})), []);
    }

    #[test]
    fn of_two_with_one_name_the_one_online_is_meant() {
        let two = |first: bool, second: bool| {
            let peer = |address: &str, online| Peer {
                name: "mini".into(),
                address: address.into(),
                online,
            };
            address_of(
                "mini",
                &[peer("100.0.0.2", first), peer("100.0.0.3", second)],
            )
        };
        assert_eq!(two(false, true).as_deref(), Some("100.0.0.3"));
        assert_eq!(two(true, true), None);
        assert_eq!(two(false, false), None);
    }
}
