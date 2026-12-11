//! An isolated machine: one whose tamale neither lists nor reaches the sessions on your
//! other machines, though it has the hub key they share. Its own sessions still go to the
//! hub, so the machine you work from sees them, opens them and starts more; what's switched
//! off is this machine looking back: `/sessions` here, a chef here, a factory's reach, and
//! the desktop app's list (which has the lock that turns this on).
//!
//! It's a file in tamale's data directory, looked for each time a hub is asked, so a
//! session that's already running goes by it too. `TAMALE_ISOLATED=1` says the same for one
//! process. It's a setting of this machine's, not a wall: the key in its environment still
//! opens the hub to whoever uses it by hand. A machine that must not be able to needs a
//! key of its own.

use std::path::PathBuf;

/// Where the flag is: `~/.local/share/tamale/isolated`.
pub fn path() -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
        })?;
    Some(data.join("tamale").join(tamale_core::hub::ISOLATED))
}

/// Whether this machine is isolated now.
pub fn on() -> bool {
    let said = std::env::var("TAMALE_ISOLATED").unwrap_or_default();
    matches!(said.trim(), "1" | "true" | "on") || path().is_some_and(|flag| flag.exists())
}

/// What this machine keeps of a hub's list of sessions: all of it, or only its own.
pub fn seen(sessions: Vec<tamale_core::hub::Session>) -> Vec<tamale_core::hub::Session> {
    if on() {
        tamale_core::hub::only_on(sessions, &crate::web::hostname())
    } else {
        sessions
    }
}
