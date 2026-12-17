//! `tamale --local`: opens the desktop app, which is the web UI built for this machine
//! (`web/`, see `docs/web.md`) with every session in a list beside the one showing.
//!
//! The app is a crate of its own, and tamale's build leaves it alone: it would double every
//! build for something most runs never open. It's built here instead, when it's asked for.
//! A tamale that still has the source it was built from builds the app there first, which
//! takes a few minutes the first time and a moment after that, so
//! `cargo run --release -- --local` is all it takes. One without its source runs the
//! `tamale-web` beside it, or on the search path.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

/// The app's executable.
const APP: &str = if cfg!(windows) {
    "tamale-web.exe"
} else {
    "tamale-web"
};

/// What cargo set for tamale's own build, which would put the app's somewhere else.
const NOT_THE_APPS: [&str; 2] = ["CARGO_TARGET_DIR", "CARGO_BUILD_TARGET"];

/// Who signs the app (see `web/macos/sign.sh`), and the profile that lets them.
const SIGNER: [&str; 2] = ["TAMALE_SIGN_IDENTITY", "TAMALE_TEAM"];
const PROFILE: &str = "TAMALE_PROFILE";

/// Builds the app if this tamale has its source, then becomes it. `args` are the app's own:
/// an address `/web` printed opens that session.
pub fn run(args: &[String]) -> Result<()> {
    let app = match source() {
        Some(web) => build(&web)?,
        None => installed().context(
            "The desktop app isn't installed here, and this tamale's source isn't on this \
             machine to build it from. In tamale's repository, `cargo run --release -- --local` \
             builds and opens it.",
        )?,
    };
    let mut command = Command::new(&app);
    command.args(args);
    if let Some(me) = tamale_bin() {
        command.env("TAMALE_BIN", me);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // In this process's place, so the terminal is the app's until its window closes.
        let why = command.exec();
        bail!("Couldn't run {}: {why}", app.display());
    }
    #[cfg(not(unix))]
    {
        let status = command
            .status()
            .with_context(|| format!("Couldn't run {}", app.display()))?;
        std::process::exit(status.code().unwrap_or(1));
    }
}

/// The `tamale` the app runs for this machine's sessions: this one, unless it's told another.
fn tamale_bin() -> Option<std::ffi::OsString> {
    std::env::var_os("TAMALE_BIN").or_else(|| std::env::current_exe().ok().map(Into::into))
}

/// The app's crate in the source this tamale was built from, if it's still there.
fn source() -> Option<PathBuf> {
    let web = Path::new(env!("CARGO_MANIFEST_DIR")).join("web");
    web.join("Cargo.toml").is_file().then_some(web)
}

/// Builds the app in `web`, with cargo's progress on the terminal, and returns its
/// executable. `web/bundle-desktop.sh` does it where there's a shell: on macOS it puts the
/// app in a bundle, with the logo, which is what may use the microphone and what the Finder
/// and the Dock open.
fn build(web: &Path) -> Result<PathBuf> {
    eprintln!("Building the desktop app in {}…", web.display());
    let mut command = if cfg!(unix) {
        let mut command = Command::new("sh");
        command.arg("bundle-desktop.sh");
        command
    } else {
        let mut command = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
        command.args(["build", "--release", "--locked"]);
        command
    };
    for name in NOT_THE_APPS {
        command.env_remove(name);
    }
    let set = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if signed_in_vain(set) {
        eprintln!(
            "{} is set without {PROFILE}, and macOS stops an app signed that way as it opens: \
             signing it for this Mac only.",
            SIGNER[0]
        );
        for name in SIGNER {
            command.env_remove(name);
        }
    }
    // Kept in the macOS bundle, so the app opened from the Finder runs this tamale as well.
    if let Some(me) = tamale_bin() {
        command.env("TAMALE_BIN", me);
    }
    let out = command
        .current_dir(web)
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .context("Couldn't build the desktop app (it takes cargo)")?;
    if !out.status.success() {
        bail!("Building the desktop app failed.");
    }
    let printed = String::from_utf8_lossy(&out.stdout);
    let app = match printed.lines().rev().find(|line| !line.trim().is_empty()) {
        // The script says where it left the app.
        Some(built) if cfg!(unix) => executable(Path::new(built.trim())),
        _ => web.join("target/release").join(APP),
    };
    if !app.is_file() {
        bail!("The desktop app was built, but isn't at {}.", app.display());
    }
    Ok(app)
}

/// Whether the app would be signed for a developer team without the profile that allows what
/// it's signed with, which macOS kills at launch without a word. `web/macos/release.sh` takes
/// the identity alone, since the app is signed again after, so it can be in the environment
/// for that. `set` says whether a variable is.
fn signed_in_vain(set: impl Fn(&str) -> bool) -> bool {
    cfg!(target_os = "macos") && set(SIGNER[0]) && !set(PROFILE)
}

/// The executable of what was built: in a macOS bundle it's inside.
fn executable(built: &Path) -> PathBuf {
    if built.extension().is_some_and(|ext| ext == "app") {
        built.join("Contents/MacOS").join(APP)
    } else {
        built.to_path_buf()
    }
}

/// An app that was installed: beside this tamale, on the search path, or on macOS among the
/// applications.
fn installed() -> Option<PathBuf> {
    let beside = std::env::current_exe()
        .ok()
        .and_then(|me| me.parent().map(|dir| dir.join(APP)));
    let path = std::env::var_os("PATH").unwrap_or_default();
    let on_path = std::env::split_paths(&path).map(|dir| dir.join(APP));
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let applications = [Some(PathBuf::from("/")), home]
        .into_iter()
        .flatten()
        .flat_map(|root| {
            // `web/macos/package.sh` makes Tamale.app; `web/bundle-desktop.sh`, TamaleWeb.app.
            ["Tamale.app", "TamaleWeb.app"]
                .map(|app| executable(&root.join("Applications").join(app)))
        });
    beside
        .into_iter()
        .chain(on_path)
        .chain(applications)
        .find(|app| app.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_is_inside_a_bundle_and_is_the_executable_otherwise() {
        assert_eq!(
            executable(Path::new("/src/web/target/TamaleWeb.app")),
            Path::new("/src/web/target/TamaleWeb.app/Contents/MacOS").join(APP)
        );
        assert_eq!(
            executable(Path::new("/src/web/target/release/tamale-web")),
            Path::new("/src/web/target/release/tamale-web")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_team_signs_the_app_only_with_its_profile() {
        let with = |names: &'static [&'static str]| signed_in_vain(|name| names.contains(&name));
        assert!(with(&["TAMALE_SIGN_IDENTITY", "TAMALE_TEAM"]));
        assert!(!with(&[
            "TAMALE_SIGN_IDENTITY",
            "TAMALE_TEAM",
            "TAMALE_PROFILE"
        ]));
        assert!(!with(&["TAMALE_TEAM"]));
        assert!(!with(&[]));
    }

    #[test]
    fn a_tamale_built_from_source_knows_where_the_apps_is() {
        // The tests run from a checkout, which is where the app is built.
        let web = source().expect("tamale's source has web/");
        assert!(web.join("bundle-desktop.sh").is_file());
    }
}
