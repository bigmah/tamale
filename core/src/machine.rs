//! What this machine is called: the name its sessions give a hub, which every list of them
//! puts them under, and which the desktop app tells its own machine's sessions by. tamale
//! and the app both ask here, so they can't come to different names.
//!
//! - `TAMALE_HOST_NAME`, where it's set, is the name.
//! - On a Mac it's the name the Mac goes by on its network, with `.local`
//!   (`tonys-mac-mini.local`): the one in System Settings → Sharing, which stays as it is
//!   wherever the Mac is taken.
//! - Anywhere else, and on a Mac that can't say, it's the system's host name.
//!
//! A Mac used to go by its host name too, which is whatever the network it's on handed it
//! (`Mac-735.lan`) unless one was set by hand: a name that matched nothing else the Mac is
//! called, and changed with the network. What was kept under that name (a factory's devs,
//! a name the app gave the machine) or still runs under it is this machine's all the same:
//! see [`is_this`].

use std::sync::OnceLock;

/// This machine's name, for the session list. Looked up once.
pub fn name() -> String {
    names().0.clone()
}

/// The name this machine went by before, where that's another: its system's host name.
pub fn legacy_name() -> Option<String> {
    names().1.clone()
}

/// Whether `host` is this machine: what it's called now, or what it was called before.
pub fn is_this(host: &str) -> bool {
    let (name, legacy) = names();
    is_one_of(host, name, legacy.as_deref())
}

/// `host` as this machine is called now, if it's a name this machine went by; any other
/// machine's is left as it is.
pub fn current(host: String) -> String {
    if is_this(&host) { name() } else { host }
}

fn is_one_of(host: &str, name: &str, legacy: Option<&str>) -> bool {
    !host.is_empty() && (host == name || legacy == Some(host))
}

fn names() -> &'static (String, Option<String>) {
    static NAMES: OnceLock<(String, Option<String>)> = OnceLock::new();
    NAMES.get_or_init(|| {
        chosen(
            std::env::var("TAMALE_HOST_NAME").ok(),
            bonjour_name(),
            system_name(),
        )
    })
}

/// The name and the one before it, from what there is to go by: what `TAMALE_HOST_NAME`
/// `said`, the name a Mac has on its network (`local`), and the `system`'s host name.
fn chosen(
    said: Option<String>,
    local: Option<String>,
    system: Option<String>,
) -> (String, Option<String>) {
    let name = named(said)
        .or(local)
        .or_else(|| system.clone())
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_else(|| "tamale".into());
    let legacy = system.filter(|system| *system != name);
    (name, legacy)
}

/// The name `TAMALE_HOST_NAME` gives this machine, if it gives one: a line of it, and not
/// so long that a list couldn't show it.
fn named(said: Option<String>) -> Option<String> {
    let said = said?;
    let name: String = said
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    (!name.is_empty()).then_some(name)
}

/// A Mac's name on its network with `.local`, as `scutil` reads it from the system's
/// settings: `None` if it can't be asked, or has none.
#[cfg(target_os = "macos")]
fn bonjour_name() -> Option<String> {
    let out = std::process::Command::new("/usr/sbin/scutil")
        .args(["--get", "LocalHostName"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    local_name(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(not(target_os = "macos"))]
fn bonjour_name() -> Option<String> {
    None
}

/// `label.local`, for what `scutil` printed, if that's one label of a host name.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn local_name(printed: &str) -> Option<String> {
    let label = printed.trim();
    let fits = !label.is_empty()
        && label.len() <= 63
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    fits.then(|| format!("{label}.local"))
}

/// The system's host name.
fn system_name() -> Option<String> {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        // SAFETY: the buffer is valid for its length; gethostname NUL-terminates or
        // truncates within it.
        if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } == 0 {
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            let name = String::from_utf8_lossy(&buf[..end]).into_owned();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_can_be_given_a_name_of_ones_own() {
        assert_eq!(named(None), None);
        assert_eq!(named(Some("  ".into())), None);
        assert_eq!(
            named(Some(" Build box\n".into())).as_deref(),
            Some("Build box")
        );
        // A name is one line that a list can show.
        let long = named(Some("m".repeat(200))).unwrap();
        assert_eq!(long.len(), 64);
        assert_eq!(
            named(Some("mini\u{7}\tone".into())).as_deref(),
            Some("minione")
        );
    }

    #[test]
    fn a_mac_goes_by_its_name_on_the_network_and_is_still_itself_by_the_old_one() {
        let s = |text: &str| Some(text.to_string());
        // A Mac whose host name is whatever the network handed it.
        let (name, legacy) = chosen(None, local_name("tony-mbp-m4\n"), s("Mac-735.lan"));
        assert_eq!(name, "tony-mbp-m4.local");
        assert_eq!(legacy.as_deref(), Some("Mac-735.lan"));
        assert!(is_one_of("tony-mbp-m4.local", &name, legacy.as_deref()));
        assert!(is_one_of("Mac-735.lan", &name, legacy.as_deref()));
        // Another machine, and one that doesn't say, aren't this one.
        assert!(!is_one_of("Mac-719.lan", &name, legacy.as_deref()));
        assert!(!is_one_of("", &name, legacy.as_deref()));
        assert!(!is_one_of("", "", None));

        // One whose host name is the same has only the one name.
        let (name, legacy) = chosen(None, s("mini.local"), s("mini.local"));
        assert_eq!((name.as_str(), legacy), ("mini.local", None));
        // What it was told to go by wins, and what it went by before is still its own.
        let (name, legacy) = chosen(s(" Build box "), s("mini.local"), s("Mac-719.lan"));
        assert_eq!(name, "Build box");
        assert_eq!(legacy.as_deref(), Some("Mac-719.lan"));
        // Anything but a Mac, or a Mac that can't say: the system's host name, as before.
        let (name, legacy) = chosen(None, None, s("vps-b"));
        assert_eq!((name.as_str(), legacy), ("vps-b", None));
    }

    #[test]
    fn what_scutil_prints_is_a_name_only_if_its_one_label() {
        assert_eq!(
            local_name("Tonys-Mac-mini\n").as_deref(),
            Some("Tonys-Mac-mini.local")
        );
        assert_eq!(local_name(""), None);
        assert_eq!(local_name("\n"), None);
        assert_eq!(local_name("not set.\n"), None);
        assert_eq!(local_name("a b"), None);
    }

    #[test]
    fn this_machine_has_a_name() {
        assert!(!name().is_empty());
        assert!(is_this(&name()));
        assert_eq!(current(name()), name());
        assert_eq!(
            current("some-other-box.example".into()),
            "some-other-box.example"
        );
        if let Some(legacy) = legacy_name() {
            assert!(is_this(&legacy));
            assert_eq!(current(legacy), name());
        }
    }
}
