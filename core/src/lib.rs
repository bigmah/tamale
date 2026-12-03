//! What tamale and every way of looking at a session share.
//!
//! A session is looked at from a terminal (tamale's own TUI, which can also drive a session
//! on another machine), from a browser (the `/web` page, `web/` built for WebAssembly) and
//! from the desktop app (`web/` built for this machine). All of them speak the same
//! protocol to the session, and through a tamale-hub they seal it the same way:
//!
//! - [`wire`]: the messages a session sends its viewers, and the ones it takes back;
//! - [`e2e`]: the end-to-end encryption over a hub, both ends of it;
//! - [`hub`]: a key's sessions on every machine, as a hub lists them;
//! - [`local`]: the sessions running on this machine, as they list themselves.
//!
//! Nothing here touches a machine, a terminal or a browser, so it builds for all of them.

pub mod e2e;
pub mod hub;
pub mod local;
pub mod wire;
