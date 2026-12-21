//! tamale's web UI, in Dioxus. Built for WebAssembly it's the page tamale's `/web` serves
//! (tamale's `build.rs` builds it); built for this machine it's the desktop app, the same
//! components in a window of their own (see `desktop`). What differs between the two is
//! `host`: how the app reaches whatever it runs in.

#![allow(unused_mut)]

mod app;
mod board;
mod calendar;
mod conn;
#[cfg(not(target_arch = "wasm32"))]
mod desktop;
mod host;
mod html;
mod icons;
#[cfg(target_os = "macos")]
mod macs;
mod prs;
#[cfg(not(target_arch = "wasm32"))]
mod rail;
mod review;
mod ui;
mod voice;
mod wire;

fn main() {
    #[cfg(target_arch = "wasm32")]
    dioxus::launch(ui::Root);
    #[cfg(not(target_arch = "wasm32"))]
    desktop::run();
}
