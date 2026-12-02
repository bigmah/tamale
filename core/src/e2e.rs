//! End-to-end encryption between tamale and whoever looks at a session across a tamale-hub,
//! which only moves opaque bytes. The design and threat model are in `e2e.md`.
//!
//! The handshake's secret (PSK) comes from the key every machine and browser share (see
//! `tamale_hub_protocol::e2e_secret`), and never reaches the hub. From it come the id
//! browsers find their key by and the key that seals the session list's labels. Each
//! channel then runs a Noise NNpsk0 handshake for keys of its own: tamale answers it
//! ([`Keys::respond`]), and the page, the desktop app or another tamale starts it
//! ([`Keys::initiate`]). Long messages are cut into pieces whose first byte says whether
//! more follow.

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use hkdf::Hkdf;
use sha2::Sha256;
use snow::{Builder, TransportState};

const NOISE: &str = "Noise_NNpsk0_25519_AESGCM_SHA256";
const PROLOGUE: &[u8] = b"tamale-hub e2e v1";
/// The largest Noise message there is; longer `/web` messages go in several.
const MAX_NOISE: usize = 65535;
const TAG: usize = 16;
/// Each transport message's plaintext is this flag, then a piece of a `/web` message.
/// It's inside the encryption, so a hub can't cut a message short or join two.
const MORE: u8 = 0;
const LAST: u8 = 1;
/// The most of a `/web` message that fits in one transport message.
pub const MAX_PIECE: usize = MAX_NOISE - TAG - 1;

/// Why something couldn't be sealed or opened. A failure on a channel is final, and the
/// connection with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<Error> for String {
    fn from(e: Error) -> String {
        e.0
    }
}

pub type Result<T> = std::result::Result<T, Error>;

fn err(e: impl std::fmt::Display) -> Error {
    Error(e.to_string())
}

/// Base64 in either alphabet, padded or not: the key in a page's address is URL-safe, the
/// sealed messages standard.
pub fn decode(text: &str) -> Option<Vec<u8>> {
    let clean: String = text
        .trim_end_matches('=')
        .chars()
        .map(|c| match c {
            '+' => '-',
            '/' => '_',
            c => c,
        })
        .collect();
    URL_SAFE_NO_PAD.decode(clean).ok()
}

pub fn encode(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

/// One Noise message, as it crosses the hub: standard base64, no longer than Noise allows.
fn decode_noise(text: &str) -> Result<Vec<u8>> {
    let bytes = STANDARD.decode(text).map_err(|_| err("not base64"))?;
    if bytes.len() > MAX_NOISE {
        return Err(err("too long for a Noise message"));
    }
    Ok(bytes)
}

/// The handshake's secret and what's derived from it.
#[derive(Clone)]
pub struct Keys {
    psk: [u8; 32],
    meta: [u8; 32],
    /// Tells the hub and browsers which key a session uses, and reveals nothing about it.
    pub mid: String,
}

impl Keys {
    /// What the key `key` means for the encrypted channel.
    pub fn from_key(key: &[u8; 32]) -> Self {
        Self::from_psk(tamale_hub_protocol::e2e_secret(key))
    }

    pub fn from_psk(psk: [u8; 32]) -> Self {
        let kdf = Hkdf::<Sha256>::new(None, &psk);
        let mut mid = [0u8; 16];
        let mut meta = [0u8; 32];
        // Both lengths are far below HKDF's limit.
        kdf.expand(b"tamale-hub mid", &mut mid)
            .expect("hkdf length");
        kdf.expand(b"tamale-hub meta", &mut meta)
            .expect("hkdf length");
        Self {
            psk,
            meta,
            mid: mid.iter().map(|b| format!("{b:02x}")).collect(),
        }
    }

    /// Seals a label for the session list: AES-256-GCM with a random nonce, bound to the
    /// session and to what kind of label it is. Base64 of nonce and ciphertext.
    pub fn seal(&self, sid: &str, kind: &str, plaintext: &str) -> Result<String> {
        let mut nonce = [0u8; 12];
        getrandom::fill(&mut nonce).map_err(|e| err(format!("no randomness: {e}")))?;
        self.seal_with(sid, kind, plaintext, nonce)
    }

    fn seal_with(&self, sid: &str, kind: &str, plaintext: &str, nonce: [u8; 12]) -> Result<String> {
        let cipher = Aes256Gcm::new_from_slice(&self.meta).map_err(err)?;
        let aad = format!("{sid}{kind}");
        let sealed = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: plaintext.as_bytes(),
                    aad: aad.as_bytes(),
                },
            )
            .map_err(err)?;
        Ok(STANDARD.encode([nonce.as_slice(), &sealed].concat()))
    }

    /// Opens a label [`Keys::seal`] sealed for the same session and kind.
    pub fn open(&self, sid: &str, kind: &str, sealed: &str) -> Result<String> {
        let bytes = STANDARD.decode(sealed).map_err(|_| err("not base64"))?;
        if bytes.len() < 12 {
            return Err(err("too short"));
        }
        let (nonce, sealed) = bytes.split_at(12);
        let cipher = Aes256Gcm::new_from_slice(&self.meta).map_err(err)?;
        let aad = format!("{sid}{kind}");
        let plain = cipher
            .decrypt(
                Nonce::from_slice(nonce),
                Payload {
                    msg: sealed,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| err("sealed with another key"))?;
        String::from_utf8(plain).map_err(err)
    }

    /// The initiator's first step, answering the nonce of a session's `hs0`: message 1,
    /// carrying `payload` (`{"v":1}`, and what the viewer wants of the session).
    pub fn initiate(&self, sid: &str, nonce: &[u8], payload: &[u8]) -> Result<(Handshake, String)> {
        self.initiate_with(sid, nonce, payload, None)
    }

    fn initiate_with(
        &self,
        sid: &str,
        nonce: &[u8],
        payload: &[u8],
        fixed: Option<&[u8; 32]>,
    ) -> Result<(Handshake, String)> {
        let prologue = prologue(sid, nonce);
        let mut builder = builder(&self.psk, &prologue)?;
        if let Some(key) = fixed {
            builder = builder.fixed_ephemeral_key_for_testing_only(key);
        }
        let mut hs = builder.build_initiator().map_err(err)?;
        let mut out = vec![0u8; MAX_NOISE];
        let n = hs.write_message(payload, &mut out).map_err(err)?;
        Ok((Handshake { hs }, STANDARD.encode(&out[..n])))
    }

    /// The handshake's first step for a responder: reads message 1 and writes message 2.
    /// Fails unless the sender holds this key and is answering `nonce` on session `sid`.
    pub fn respond(&self, sid: &str, nonce: &[u8], hs1: &str) -> Result<(Channel, String)> {
        self.respond_with(sid, nonce, hs1, None)
    }

    fn respond_with(
        &self,
        sid: &str,
        nonce: &[u8],
        hs1: &str,
        fixed: Option<&[u8; 32]>,
    ) -> Result<(Channel, String)> {
        let prologue = prologue(sid, nonce);
        let mut builder = builder(&self.psk, &prologue)?;
        if let Some(key) = fixed {
            builder = builder.fixed_ephemeral_key_for_testing_only(key);
        }
        let mut hs = builder.build_responder().map_err(err)?;
        let message = decode_noise(hs1)?;
        let mut payload = vec![0u8; MAX_NOISE];
        let n = hs.read_message(&message, &mut payload).map_err(err)?;
        let tail = serde_json::from_slice::<serde_json::Value>(&payload[..n])
            .ok()
            .and_then(|hello| hello.get("tail")?.as_u64())
            .map(|tail| tail as usize);
        let mut out = vec![0u8; MAX_NOISE];
        let n = hs.write_message(br#"{"ok":true}"#, &mut out).map_err(err)?;
        Ok((
            Channel {
                noise: hs.into_transport_mode().map_err(err)?,
                partial: Vec::new(),
                tail,
            },
            STANDARD.encode(&out[..n]),
        ))
    }
}

/// What tests need to make the same bytes every time: the vectors the iPhone app and the
/// hub's page are checked against. Nothing else should call these.
impl Keys {
    /// The key that seals labels.
    pub fn meta_key_for_testing_only(&self) -> [u8; 32] {
        self.meta
    }

    /// [`Keys::seal`] with a given nonce.
    pub fn seal_with_nonce_for_testing_only(
        &self,
        sid: &str,
        kind: &str,
        plaintext: &str,
        nonce: [u8; 12],
    ) -> Result<String> {
        self.seal_with(sid, kind, plaintext, nonce)
    }

    /// [`Keys::initiate`] with a given ephemeral key.
    pub fn initiate_with_ephemeral_for_testing_only(
        &self,
        sid: &str,
        nonce: &[u8],
        payload: &[u8],
        ephemeral: &[u8; 32],
    ) -> Result<(Handshake, String)> {
        self.initiate_with(sid, nonce, payload, Some(ephemeral))
    }

    /// [`Keys::respond`] with a given ephemeral key.
    pub fn respond_with_ephemeral_for_testing_only(
        &self,
        sid: &str,
        nonce: &[u8],
        hs1: &str,
        ephemeral: &[u8; 32],
    ) -> Result<(Channel, String)> {
        self.respond_with(sid, nonce, hs1, Some(ephemeral))
    }
}

fn builder<'a>(psk: &'a [u8; 32], prologue: &'a [u8]) -> Result<Builder<'a>> {
    Builder::new(NOISE.parse().map_err(err)?)
        .psk(0, psk)
        .map_err(err)?
        .prologue(prologue)
        .map_err(err)
}

/// Binds a handshake to its session and to a nonce tamale made for that channel, so one
/// recorded earlier can't be replayed, here or on another session of this machine.
fn prologue(sid: &str, nonce: &[u8]) -> Vec<u8> {
    [PROLOGUE, sid.as_bytes(), nonce].concat()
}

/// An initiator waiting for a session's `hs2`.
pub struct Handshake {
    hs: snow::HandshakeState,
}

impl Handshake {
    /// The channel, or a failure if tamale's answer isn't genuine.
    pub fn finish(mut self, hs2: &str) -> Result<Channel> {
        let mut out = vec![0u8; MAX_NOISE];
        self.hs
            .read_message(&decode_noise(hs2)?, &mut out)
            .map_err(err)?;
        Ok(Channel {
            noise: self.hs.into_transport_mode().map_err(err)?,
            partial: Vec::new(),
            tail: None,
        })
    }
}

/// One channel's keys, after its handshake. Noise's counters mean a message that was
/// dropped, repeated, reordered or reflected fails to decrypt; a failure is final.
pub struct Channel {
    noise: TransportState,
    partial: Vec<u8>,
    /// How many of the latest entries the other side wants first, if it loads the rest as it
    /// scrolls back (the handshake's first payload says). Older clients want them all.
    pub tail: Option<usize>,
}

impl Channel {
    /// Seals one `/web` message as one or more transport messages, in base64.
    pub fn seal(&mut self, message: &str) -> Result<Vec<String>> {
        let bytes = message.as_bytes();
        let mut pieces: Vec<&[u8]> = bytes.chunks(MAX_PIECE).collect();
        if pieces.is_empty() {
            pieces.push(&[]);
        }
        let count = pieces.len();
        let mut out = vec![0u8; MAX_NOISE];
        let mut sealed = Vec::with_capacity(count);
        for (i, piece) in pieces.into_iter().enumerate() {
            let flag = if i + 1 == count { LAST } else { MORE };
            let plain = [&[flag], piece].concat();
            let n = self.noise.write_message(&plain, &mut out).map_err(err)?;
            sealed.push(STANDARD.encode(&out[..n]));
        }
        Ok(sealed)
    }

    /// Opens one transport message. `None` until a message's last piece has arrived.
    /// `max` caps the whole message.
    pub fn open(&mut self, sealed: &str, max: usize) -> Result<Option<String>> {
        let message = decode_noise(sealed)?;
        let mut out = vec![0u8; MAX_NOISE];
        let n = self.noise.read_message(&message, &mut out).map_err(err)?;
        let (&flag, piece) = out[..n]
            .split_first()
            .ok_or_else(|| err("an empty message"))?;
        if self.partial.len() + piece.len() > max {
            return Err(err("the message is too long"));
        }
        self.partial.extend_from_slice(piece);
        match flag {
            MORE => Ok(None),
            LAST => String::from_utf8(std::mem::take(&mut self.partial))
                .map(Some)
                .map_err(|_| err("a message that isn't UTF-8")),
            _ => Err(err("a bad fragment flag")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SID: &str = "0123456789abcdef0123456789abcdef";
    const NONCE: &[u8; 16] = b"channel-nonce-16";
    const BIG: usize = 64 << 20;

    /// A viewer's channel and tamale's, after a handshake.
    fn pair() -> (Channel, Channel) {
        let keys = Keys::from_psk([7u8; 32]);
        let (viewer, hs1) = keys.initiate(SID, NONCE, b"{}").unwrap();
        let (tamale, hs2) = keys.respond(SID, NONCE, &hs1).unwrap();
        (viewer.finish(&hs2).unwrap(), tamale)
    }

    fn flip(sealed: &str) -> String {
        let mut bytes = STANDARD.decode(sealed).unwrap();
        bytes[0] ^= 1;
        STANDARD.encode(bytes)
    }

    #[test]
    fn a_round_trip_both_ways() {
        let (mut viewer, mut tamale) = pair();
        let up = viewer.seal(r#"{"t":"send"}"#).unwrap();
        assert_eq!(up.len(), 1);
        assert_eq!(
            tamale.open(&up[0], BIG).unwrap().unwrap(),
            r#"{"t":"send"}"#
        );
        let down = tamale.seal("hello").unwrap();
        assert_eq!(viewer.open(&down[0], BIG).unwrap().unwrap(), "hello");
        let empty = tamale.seal("").unwrap();
        assert_eq!(viewer.open(&empty[0], BIG).unwrap().unwrap(), "");
    }

    #[test]
    fn long_messages_cross_in_pieces() {
        let (mut viewer, mut tamale) = pair();
        let message = "é".repeat(MAX_PIECE); // two pieces, split inside a character
        let sealed = tamale.seal(&message).unwrap();
        assert_eq!(sealed.len(), 2);
        assert_eq!(viewer.open(&sealed[0], BIG).unwrap(), None);
        assert_eq!(viewer.open(&sealed[1], BIG).unwrap().unwrap(), message);

        // Exactly one piece's worth stays in one message.
        let sealed = tamale.seal(&"x".repeat(MAX_PIECE)).unwrap();
        assert_eq!(sealed.len(), 1);
        assert_eq!(
            viewer.open(&sealed[0], BIG).unwrap().unwrap().len(),
            MAX_PIECE
        );

        // The receiver's cap holds across pieces.
        let sealed = tamale.seal(&"x".repeat(MAX_PIECE * 2)).unwrap();
        assert_eq!(viewer.open(&sealed[0], MAX_PIECE + 1).unwrap(), None);
        assert!(viewer.open(&sealed[1], MAX_PIECE + 1).is_err());

        // And the other way: three pieces up.
        let (mut viewer, mut tamale) = pair();
        let long = "x".repeat(MAX_PIECE * 2 + 5);
        let boxes = viewer.seal(&long).unwrap();
        assert_eq!(boxes.len(), 3);
        let mut got = None;
        for b in &boxes {
            got = tamale.open(b, BIG).unwrap();
        }
        assert_eq!(got.as_deref(), Some(long.as_str()));
    }

    #[test]
    fn tampering_replay_reordering_and_reflection_fail() {
        let (mut viewer, mut tamale) = pair();
        let one = viewer.seal("one").unwrap().remove(0);
        assert!(tamale.open(&flip(&one), BIG).is_err(), "a flipped bit");

        let (mut viewer, mut tamale) = pair();
        let _first = viewer.seal("one").unwrap().remove(0);
        let second = viewer.seal("two").unwrap().remove(0);
        assert!(tamale.open(&second, BIG).is_err(), "out of order");

        let (mut viewer, mut tamale) = pair();
        let again = viewer.seal("one").unwrap().remove(0);
        tamale.open(&again, BIG).unwrap();
        assert!(tamale.open(&again, BIG).is_err(), "a replay");

        let (mut viewer, _tamale) = pair();
        let own = viewer.seal("one").unwrap().remove(0);
        assert!(viewer.open(&own, BIG).is_err(), "sent back to its sender");
    }

    #[test]
    fn a_handshake_needs_the_key_session_and_nonce() {
        let keys = Keys::from_psk([7u8; 32]);
        let (_, hs1) = keys.initiate(SID, NONCE, b"{}").unwrap();
        assert!(keys.respond(SID, NONCE, &hs1).is_ok());
        assert!(
            keys.respond(SID, b"another-nonce-16", &hs1).is_err(),
            "replayed on another channel"
        );
        assert!(
            keys.respond(&"f".repeat(32), NONCE, &hs1).is_err(),
            "another session"
        );
        assert!(
            Keys::from_psk([8u8; 32]).respond(SID, NONCE, &hs1).is_err(),
            "another key"
        );
        assert!(keys.respond(SID, NONCE, &flip(&hs1)).is_err(), "tampered");
        assert!(keys.respond(SID, NONCE, "not base64!").is_err());

        // A tampered answer doesn't complete the viewer's side.
        let (viewer, hs1) = keys.initiate(SID, NONCE, b"{}").unwrap();
        let (_, hs2) = keys.respond(SID, NONCE, &hs1).unwrap();
        assert!(viewer.finish(&flip(&hs2)).is_err());
    }

    #[test]
    fn the_first_message_says_how_much_of_the_session_to_send() {
        let keys = Keys::from_psk([7u8; 32]);
        let (_, hs1) = keys.initiate(SID, NONCE, br#"{"v":1,"tail":40}"#).unwrap();
        assert_eq!(keys.respond(SID, NONCE, &hs1).unwrap().0.tail, Some(40));
        let (_, hs1) = keys.initiate(SID, NONCE, br#"{"v":1}"#).unwrap();
        assert_eq!(keys.respond(SID, NONCE, &hs1).unwrap().0.tail, None);
    }

    #[test]
    fn sealed_labels_differ_each_time_and_hide_the_text() {
        let keys = Keys::from_psk([7u8; 32]);
        let a = keys.seal(SID, "label", "secret-cwd").unwrap();
        let b = keys.seal(SID, "label", "secret-cwd").unwrap();
        assert_ne!(a, b);
        assert!(!String::from_utf8_lossy(&STANDARD.decode(&a).unwrap()).contains("secret-cwd"));
        assert_eq!(keys.open(SID, "label", &a).unwrap(), "secret-cwd");
        assert!(keys.open(SID, "status", &a).is_err(), "another kind");
        assert!(
            keys.open("another", "label", &a).is_err(),
            "another session"
        );
    }

    #[test]
    fn base64_reads_in_either_alphabet() {
        assert_eq!(decode("-_8="), Some(vec![0xfb, 0xff]));
        assert_eq!(decode("+/8"), Some(vec![0xfb, 0xff]));
        assert_eq!(decode("not base64!"), None);
        assert_eq!(decode(&encode(b"tamale")), Some(b"tamale".to_vec()));
    }

    /// The vectors tamale's own tests keep current (`apple/Fixtures/e2e-vectors.json`,
    /// which the iPhone app is checked against too): a viewer makes the same handshake
    /// bytes, opens what tamale sealed, and seals what tamale expects.
    #[test]
    fn a_viewer_agrees_with_the_vectors_byte_for_byte() {
        let v: serde_json::Value =
            serde_json::from_str(include_str!("../../apple/Fixtures/e2e-vectors.json")).unwrap();
        let hex = |s: &str| -> Vec<u8> {
            (0..s.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
                .collect()
        };
        let text = |k: &str| v[k].as_str().unwrap().to_string();
        let long = v["long"]["repeat"]
            .as_str()
            .unwrap()
            .repeat(v["long"]["count"].as_u64().unwrap() as usize);
        let plain = |m: &serde_json::Value| match m["plain"].as_str().unwrap() {
            "<long>" => long.clone(),
            p => p.to_string(),
        };
        let psk: [u8; 32] = hex(&text("psk")).try_into().unwrap();
        let ephemeral: [u8; 32] = hex(&text("initiator_ephemeral")).try_into().unwrap();
        let keys = Keys::from_psk(psk);
        assert_eq!(keys.mid, text("mid"));
        let (hs, hs1) = keys
            .initiate_with_ephemeral_for_testing_only(
                &text("sid"),
                &decode(&text("nonce")).unwrap(),
                text("hs1_payload").as_bytes(),
                &ephemeral,
            )
            .unwrap();
        assert_eq!(hs1, text("hs1"));
        let mut channel = hs.finish(&text("hs2")).unwrap();
        for m in v["down"].as_array().unwrap() {
            let mut got = None;
            for sealed in m["sealed"].as_array().unwrap() {
                got = channel.open(sealed.as_str().unwrap(), BIG).unwrap();
            }
            assert_eq!(got, Some(plain(m)));
        }
        for m in v["up"].as_array().unwrap() {
            let sealed: Vec<String> = m["sealed"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s.as_str().unwrap().to_string())
                .collect();
            assert_eq!(channel.seal(&plain(m)).unwrap(), sealed);
        }
        for m in v["sealed"].as_array().unwrap() {
            let kind = m["kind"].as_str().unwrap();
            let sealed = m["sealed"].as_str().unwrap();
            assert_eq!(
                keys.open(&text("sid"), kind, sealed).unwrap(),
                m["plain"].as_str().unwrap()
            );
        }
    }
}
