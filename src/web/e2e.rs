//! End-to-end encryption between tamale and a browser, across a tamale-hub that only
//! moves opaque bytes. The design and threat model are in `e2e.md`.
//!
//! The encryption itself is `tamale_core::e2e`, which every end of it shares: tamale
//! answers each channel's handshake here ([`Keys::respond`]), and the page, the desktop app
//! (`web/`) and a tamale driving this session from another machine (`crate::remote`) start
//! it ([`Keys::initiate`]).

use std::path::PathBuf;

pub use tamale_core::e2e::*;

/// Deletes the pairing key tamale kept per machine before keys came from the hub's site.
/// Nothing uses it now, and it's still a secret some browsers trust until the hub upgrades.
pub fn remove_old_pairing_key() {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    if let Some(data) = data {
        let _ = std::fs::remove_file(data.join("tamale").join("hub-pairing.key"));
    }
}

#[cfg(test)]
pub mod testing {
    //! A viewer's side of the handshake, for tests of tamale's.
    use super::*;

    pub struct Initiator {
        keys: Keys,
        sid: String,
        nonce: Vec<u8>,
        fixed: Option<[u8; 32]>,
        hs: Option<Handshake>,
    }

    impl Initiator {
        pub fn new(psk: &[u8; 32], sid: &str, nonce: &[u8], fixed: Option<&[u8; 32]>) -> Self {
            Self {
                keys: Keys::from_psk(*psk),
                sid: sid.to_string(),
                nonce: nonce.to_vec(),
                fixed: fixed.copied(),
                hs: None,
            }
        }

        pub fn hs1(&mut self, payload: &[u8]) -> String {
            let (hs, hs1) = match &self.fixed {
                Some(key) => self.keys.initiate_with_ephemeral_for_testing_only(
                    &self.sid,
                    &self.nonce,
                    payload,
                    key,
                ),
                None => self.keys.initiate(&self.sid, &self.nonce, payload),
            }
            .unwrap();
            self.hs = Some(hs);
            hs1
        }

        pub fn finish(self, hs2: &str) -> Result<Channel> {
            self.hs.expect("hs1 comes first").finish(hs2)
        }
    }
}

#[cfg(test)]
mod tests {
    use base64::Engine;
    use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
    use sha2::Sha256;

    use super::testing::Initiator;
    use super::*;

    const SID: &str = "0123456789abcdef0123456789abcdef";
    const NONCE: &[u8; 16] = b"channel-nonce-16";

    fn hex_sha256(text: &str) -> String {
        use sha2::Digest;
        Sha256::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// The hub page's `seal.js` under Node against this module, byte for
    /// byte. Skipped without Node 22+, unless `CI` is set.
    #[test]
    fn the_hub_page_agrees_with_this_code() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let version = std::process::Command::new("node").arg("--version").output();
        let major = version
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|v| {
                v.trim()
                    .trim_start_matches('v')
                    .split('.')
                    .next()?
                    .parse::<u32>()
                    .ok()
            });
        if major.is_none_or(|m| m < 22) {
            assert!(
                std::env::var_os("CI").is_none(),
                "CI needs Node 22 or later"
            );
            eprintln!("skipped: needs Node 22 or later");
            return;
        }

        let key = [0x37u8; 32];
        let psk = tamale_hub_protocol::e2e_secret(&key);
        let keys = Keys::from_key(&key);
        let ephemeral = [0x11u8; 32];
        let mut browser = Initiator::new(&psk, SID, NONCE, Some(&ephemeral));
        let hs1 = browser.hs1(br#"{"v":1}"#);
        let (mut tamale, hs2) = keys.respond(SID, NONCE, &hs1).unwrap();
        let long = "λ".repeat(MAX_PIECE); // two pieces
        let down: Vec<Vec<String>> = ["hello from tamale", "", long.as_str()]
            .iter()
            .map(|m| tamale.seal(m).unwrap())
            .collect();
        let vectors = serde_json::json!({
            "key": tamale_hub_protocol::encode_key(&key),
            "auth": tamale_hub_protocol::auth_value(&key),
            "spelling": tamale_hub_protocol::encode_key(&tamale_hub_protocol::decode_key(&tamale_hub_protocol::encode_key(&key)).unwrap()),
            "id": hex_sha256(&tamale_hub_protocol::auth_value(&key))[..16],
            "psk": URL_SAFE_NO_PAD.encode(psk),
            "mid": keys.mid,
            "sid": SID,
            "nonce": STANDARD.encode(NONCE),
            "ephemeral": STANDARD.encode(ephemeral),
            "hs1": hs1,
            "hs2": hs2,
            "down": down,
            "long": long,
            "label": keys.seal(SID, "label", r#"{"host":"h","cwd":"~/x"}"#).unwrap(),
        });
        let output = std::process::Command::new("node")
            .arg(root.join("hub/static/seal.test.mjs"))
            .arg(vectors.to_string())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let answer: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();

        // A key the page made is one tamale takes.
        assert!(tamale_hub_protocol::decode_key(answer["fresh"].as_str().unwrap()).is_some());

        // The code the page draws scans to the exact link, at a real key's length.
        let rows: Vec<Vec<bool>> = serde_json::from_value(answer["rows"].clone()).unwrap();
        let mut image = rqrr::PreparedImage::prepare_from_greyscale(
            (rows.len() + 8) * 4,
            (rows.len() + 8) * 4,
            |x, y| {
                let dark = rows
                    .get((y / 4).wrapping_sub(4))
                    .and_then(|row| row.get((x / 4).wrapping_sub(4)))
                    .is_some_and(|d| *d);
                if dark { 0 } else { 255 }
            },
        );
        let grids = image.detect_grids();
        assert_eq!(grids.len(), 1);
        let (_, text) = grids[0].decode().unwrap();
        assert_eq!(
            text,
            format!(
                "https://tamale-hub.com/#{}",
                tamale_hub_protocol::encode_key(&key)
            )
        );
    }
}
