//! `tamale update`: replaces this tamale with the latest release, using the installer that
//! `dist` publishes with each one (the same one `install.sh` runs). On a Mac it brings
//! Tamale.app up to date as well, when the app is there, with the installer a release has
//! for that (`install-app.sh`).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

const REPO: &str = "bigmah/tamale";
const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Deserialize)]
struct Release {
    tag_name: String,
}

pub async fn run() -> Result<()> {
    if !cfg!(unix) {
        bail!(
            "`tamale update` works on macOS and Linux; download the latest release from \
             https://github.com/{REPO}/releases/latest"
        );
    }
    let exe = std::env::current_exe().context("couldn't find the running tamale")?;
    let exe = exe.canonicalize().unwrap_or(exe);
    // The installer puts tamale in `<dir>/bin`; anything else wasn't installed by it. The
    // tamale inside Tamale.app comes with the app, and is replaced with it.
    let install_dir = install_dir(&exe);
    let app = app(&exe);
    if install_dir.is_none() && app.is_none() {
        bail!(
            "This tamale ({}) wasn't installed by the tamale installer, so `tamale update` \
             can't replace it. Rebuild it from source, or install a release with:\n  \
             curl -fsSL https://raw.githubusercontent.com/{REPO}/main/install.sh | sh",
            exe.display()
        );
    }

    let client = reqwest::Client::builder()
        .user_agent(concat!("tamale/", env!("CARGO_PKG_VERSION")))
        .build()?;
    println!("Checking for a newer tamale (this is {CURRENT})…");
    let release: Release = client
        .get(format!(
            "https://api.github.com/repos/{REPO}/releases/latest"
        ))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .context("couldn't reach GitHub to find the latest release")?
        .json()
        .await
        .context("couldn't read the latest release from GitHub")?;
    if let Some(install_dir) = install_dir {
        update_tamale(&client, &release, &exe, &install_dir).await?;
    } else if bundle(&exe).is_none() {
        println!(
            "This tamale ({}) wasn't installed by the tamale installer, so it's left as it is.",
            exe.display()
        );
    }
    if let Some(app) = app {
        update_app(&client, &release, &app).await?;
    }
    Ok(())
}

/// Replaces the tamale at `exe`, which the installer put in `install_dir`, with `release`'s
/// when that's newer.
async fn update_tamale(
    client: &reqwest::Client,
    release: &Release,
    exe: &Path,
    install_dir: &Path,
) -> Result<()> {
    let latest = release.tag_name.trim_start_matches('v');
    if !newer(latest, CURRENT) {
        println!("tamale {CURRENT} is the latest version.");
        return Ok(());
    }

    println!("Installing tamale {latest}…");
    let script = client
        .get(format!(
            "https://github.com/{REPO}/releases/download/{}/tamale-installer.sh",
            release.tag_name
        ))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .context("couldn't download the installer")?
        .bytes()
        .await
        .context("couldn't download the installer")?;
    let path = std::env::temp_dir().join(format!("tamale-installer-{}.sh", std::process::id()));
    std::fs::write(&path, &script).context("couldn't save the installer")?;
    let status = tokio::process::Command::new("sh")
        .arg(&path)
        .arg("--quiet")
        .env("TAMALE_INSTALL_DIR", install_dir)
        // PATH was set up by the first install; an update leaves shell profiles alone.
        .env("TAMALE_NO_MODIFY_PATH", "1")
        .stdin(std::process::Stdio::null())
        .status()
        .await;
    let _ = std::fs::remove_file(&path);
    let status = status.context("couldn't run the installer")?;
    if !status.success() {
        bail!("the installer failed ({status})");
    }
    println!("Updated tamale {CURRENT} → {latest} ({}).", exe.display());
    #[cfg(unix)]
    {
        let running = crate::background::list().len();
        if running > 0 {
            let (sessions, keep) = if running == 1 {
                ("session", "keeps")
            } else {
                ("sessions", "keep")
            };
            println!(
                "{running} {sessions} already running {keep} {CURRENT} until they end \
                 (`tamale ls` lists them)."
            );
        }
        renew_standby(exe).await;
    }
    Ok(())
}

/// Has the tamale now at `exe` put a standby of its own in place of the one that's running,
/// if one is. Nobody looks at a standby to end it, and left alone it would go on answering
/// your other machines as the old version, which can't start what's new.
#[cfg(unix)]
async fn renew_standby(exe: &Path) {
    if crate::background::running_standby().is_none() {
        return;
    }
    let said = tokio::process::Command::new(exe)
        .arg("standby")
        .stdin(std::process::Stdio::null())
        .output()
        .await;
    match said {
        Ok(said) if said.status.success() => {
            print!("{}", String::from_utf8_lossy(&said.stdout));
        }
        _ => println!(
            "This machine's standby still runs {CURRENT}: `tamale standby`, where \
             TAMALE_HUB_KEY is set, puts a new one in its place."
        ),
    }
}

/// Brings the Mac app at `app` up to date, with the installer `release` has for it. That
/// looks for the newest app itself, since a release may be out a while before its app is,
/// says what it did, and leaves an app built from the source as it is.
async fn update_app(client: &reqwest::Client, release: &Release, app: &Path) -> Result<()> {
    let response = client
        .get(format!(
            "https://github.com/{REPO}/releases/download/{}/install-app.sh",
            release.tag_name
        ))
        .send()
        .await
        .context("couldn't download the installer for Tamale.app")?;
    // A release from before the app was in them.
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        println!(
            "tamale {} has no app to bring {} up to date with.",
            release.tag_name.trim_start_matches('v'),
            app.display()
        );
        return Ok(());
    }
    let script = response
        .error_for_status()
        .context("couldn't download the installer for Tamale.app")?
        .bytes()
        .await
        .context("couldn't download the installer for Tamale.app")?;
    install_app(&script, app).await
}

/// Runs the app's installer, `script`, on the app at `app`.
async fn install_app(script: &[u8], app: &Path) -> Result<()> {
    let path = std::env::temp_dir().join(format!("tamale-app-installer-{}.sh", std::process::id()));
    std::fs::write(&path, script).context("couldn't save the installer for Tamale.app")?;
    let mut command = tokio::process::Command::new("sh");
    command
        .arg(&path)
        .args(["--update", "--quiet"])
        .stdin(std::process::Stdio::null());
    // The app is where it was found, which the installer is told: it's made for an app among
    // the applications.
    if let Some(folder) = app.parent() {
        command.env("TAMALE_APP_DIR", folder);
    }
    let status = command.status().await;
    let _ = std::fs::remove_file(&path);
    let status = status.context("couldn't run the installer for Tamale.app")?;
    if !status.success() {
        bail!("the installer for Tamale.app failed ({status})");
    }
    Ok(())
}

/// The Mac app to bring up to date as well: the one this tamale is inside or, for a tamale
/// of its own, the one among the applications, where the app's installer puts it.
fn app(exe: &Path) -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    bundle(exe).or_else(|| {
        let app = PathBuf::from("/Applications/Tamale.app");
        app.is_dir().then_some(app)
    })
}

/// The Tamale.app that `exe` is the tamale of: `<folder>/Tamale.app/Contents/MacOS/tamale`.
fn bundle(exe: &Path) -> Option<PathBuf> {
    exe.ends_with("Tamale.app/Contents/MacOS/tamale")
        .then(|| exe.ancestors().nth(3).map(Path::to_path_buf))?
}

/// The directory the installer was given for `exe`, which it puts in `<dir>/bin`.
fn install_dir(exe: &Path) -> Option<PathBuf> {
    let bin = exe.parent()?;
    (bin.file_name()? == "bin").then(|| bin.parent().map(Path::to_path_buf))?
}

/// Whether something that says it runs `version` was started by an older tamale than this
/// one. Nothing said is older: it's from before they did.
#[cfg(unix)]
pub fn outdated(version: &str) -> bool {
    newer(CURRENT, version)
}

/// Whether version `a` is newer than `b`, comparing dotted numbers (a pre-release suffix,
/// like `-beta.1`, is ignored).
fn newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> {
        v.split(['-', '+'])
            .next()
            .unwrap_or("")
            .split('.')
            .map(|n| n.parse().unwrap_or(0))
            .collect()
    };
    parts(a) > parts(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions_numerically() {
        assert!(newer("0.1.10", "0.1.9"));
        assert!(newer("0.2.0", "0.1.7"));
        assert!(newer("1.0", "0.9.9"));
        assert!(!newer("0.1.7", "0.1.7"));
        assert!(!newer("0.1.6", "0.1.7"));
    }

    #[cfg(unix)]
    #[test]
    fn what_an_older_tamale_started_is_outdated() {
        assert!(outdated("0.0.1"));
        // One from before they said which they were.
        assert!(outdated(""));
        assert!(!outdated(CURRENT));
        // Started by a newer one than this, it's left alone.
        assert!(!outdated("999.0.0"));
    }

    #[test]
    fn installs_next_to_the_running_binary() {
        assert_eq!(
            install_dir(Path::new("/home/me/.cargo/bin/tamale")),
            Some(PathBuf::from("/home/me/.cargo"))
        );
        assert_eq!(
            install_dir(Path::new("/opt/tamale/bin/tamale")),
            Some(PathBuf::from("/opt/tamale"))
        );
        assert_eq!(
            install_dir(Path::new("/src/tamale/target/release/tamale")),
            None
        );
        assert_eq!(
            install_dir(Path::new("/Applications/Tamale.app/Contents/MacOS/tamale")),
            None
        );
    }

    #[test]
    fn finds_the_app_a_tamale_is_inside() {
        assert_eq!(
            bundle(Path::new("/Applications/Tamale.app/Contents/MacOS/tamale")),
            Some(PathBuf::from("/Applications/Tamale.app"))
        );
        assert_eq!(
            bundle(Path::new(
                "/Users/me/Applications/Tamale.app/Contents/MacOS/tamale"
            )),
            Some(PathBuf::from("/Users/me/Applications/Tamale.app"))
        );
        assert_eq!(bundle(Path::new("/home/me/.cargo/bin/tamale")), None);
        // The app built to run from the source has no tamale of its own.
        assert_eq!(
            bundle(Path::new(
                "/src/web/target/TamaleWeb.app/Contents/MacOS/tamale-web"
            )),
            None
        );
    }

    /// The app's installer is told to update only, in a line, and where the app is.
    #[cfg(unix)]
    #[tokio::test]
    async fn runs_the_apps_installer_on_the_app() {
        let folder = std::env::temp_dir().join(format!(
            "tamale-update-test-{}-{}",
            std::process::id(),
            crate::session::new_id()
        ));
        std::fs::create_dir_all(&folder).unwrap();
        let said = folder.join("said");
        let script = format!("echo \"$TAMALE_APP_DIR|$*\" > '{}'\n", said.display());
        install_app(script.as_bytes(), &folder.join("Tamale.app"))
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(&said).unwrap().trim(),
            format!("{}|--update --quiet", folder.display())
        );
        // What the installer couldn't do is an error here too.
        assert!(
            install_app(b"exit 3\n", &folder.join("Tamale.app"))
                .await
                .is_err()
        );
        let _ = std::fs::remove_dir_all(&folder);
    }
}
