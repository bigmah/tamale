//! A directory's subdirectories: what `/add-dir`'s browser shows (see `app/dir_browser.rs`),
//! and what the web page's repository picker is sent (a `dirs` message, see `web.rs`). Names
//! only: nothing here reads a file.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// The names of `dir`'s subdirectories, sorted case-insensitively. A symlink to a directory
/// counts as one; files don't. Hidden ones are included: [`visible`] leaves them out.
pub fn subdirs(dir: &Path) -> io::Result<Vec<String>> {
    let mut names: Vec<String> = std::fs::read_dir(dir)?
        .flatten()
        // `metadata` follows symlinks, so a link to a directory counts as one.
        .filter(|entry| std::fs::metadata(entry.path()).is_ok_and(|m| m.is_dir()))
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_by_key(|name| (name.to_lowercase(), name.clone()));
    Ok(names)
}

/// The names matching `filter` (a case-insensitive substring). Hidden ones (`.git`) are
/// left out unless `show_hidden`, or the filter itself starts with `.`.
pub fn visible<'a>(names: &'a [String], filter: &str, show_hidden: bool) -> Vec<&'a str> {
    let lower = filter.to_lowercase();
    let hidden = show_hidden || filter.starts_with('.');
    names
        .iter()
        .filter(|n| hidden || !n.starts_with('.'))
        .filter(|n| n.to_lowercase().contains(&lower))
        .map(String::as_str)
        .collect()
}

/// Whether `dir` is a git repository's top: it has a `.git` (a directory, or the file a
/// worktree has).
pub fn is_git(dir: &Path) -> bool {
    dir.join(".git").exists()
}

/// `typed` as a path: `~` is `home`, and a relative path is from `base`.
pub fn resolve(typed: &str, base: &Path, home: Option<&Path>) -> PathBuf {
    let typed = typed.trim();
    let path = match (typed.strip_prefix('~'), home) {
        (Some(""), Some(home)) => home.to_path_buf(),
        (Some(rest), Some(home)) if rest.starts_with('/') => {
            home.join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(typed),
    };
    if path.is_absolute() {
        path
    } else {
        base.join(path)
    }
}

/// `path` as it's shown and written in a ticket: under `home`, from `~`.
pub fn shown(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// Where the picker opens, given the last path in the field (`typed`): beside it (in the
/// directory holding it, so the repositories next to it are there to pick too) when it's a
/// repository or isn't there; in it when it's some other directory, like `~/dev`; and at
/// the home directory when the field is empty or nothing near it is there.
pub fn start(typed: &str, base: &Path, home: Option<&Path>) -> PathBuf {
    let home = home
        .map(Path::to_path_buf)
        .unwrap_or_else(|| base.to_path_buf());
    if typed.trim().is_empty() {
        return home;
    }
    let path = resolve(typed, base, Some(&home));
    // `~/dev/api/` is `~/dev/api`; `..` and `.` are left to the system.
    let path: PathBuf = path.components().collect();
    if path.is_dir() && !is_git(&path) {
        return path;
    }
    match path.parent() {
        Some(parent) if parent.is_dir() => parent.to_path_buf(),
        _ => home,
    }
}

/// The `dirs` reply: the directory `typed` names (or, with `opening`, where the picker
/// starts for it), its parent, and its subdirectories, each marked if it's a repository.
/// What went wrong listing it is `error`, with the rest still there to go up from.
pub fn listing(typed: &str, opening: bool, base: &Path, home: Option<&Path>) -> Value {
    let dir = if opening {
        start(typed, base, home)
    } else {
        resolve(typed, base, home)
    };
    let dir: PathBuf = dir.components().collect();
    let mut reply = json!({
        "t": "dirs",
        "path": dir.display().to_string(),
        "shown": shown(&dir, home),
        "parent": dir.parent().map(|p| p.display().to_string()),
        "git": is_git(&dir),
    });
    match subdirs(&dir) {
        Ok(names) => {
            reply["dirs"] = names
                .into_iter()
                .map(|name| {
                    let git = is_git(&dir.join(&name));
                    json!({ "name": name, "git": git })
                })
                .collect();
        }
        Err(e) => {
            let at = shown(&dir, home);
            reply["dirs"] = json!([]);
            reply["error"] = json!(match e.kind() {
                io::ErrorKind::NotFound => format!("There's no directory {at}."),
                io::ErrorKind::PermissionDenied => format!("Not allowed to look in {at}."),
                io::ErrorKind::NotADirectory => format!("{at} isn't a directory."),
                _ => format!("Couldn't list {at}: {e}"),
            });
        }
    }
    reply
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tamale-dirs-{name}-{}", crate::session::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn lists_subdirectories_sorted_without_files() {
        let root = scratch("list");
        // Case-insensitively: byte order would put `Bravo` first.
        for dir in ["beta", "Bravo", "alpha", ".hidden", "gamma/inner"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::write(root.join("file.txt"), "x").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("beta"), root.join("link")).unwrap();
            std::os::unix::fs::symlink(root.join("file.txt"), root.join("filelink")).unwrap();
        }
        let names = subdirs(&root).unwrap();
        #[cfg(unix)]
        assert_eq!(
            names,
            [".hidden", "alpha", "beta", "Bravo", "gamma", "link"]
        );
        assert_eq!(
            visible(&names, "", false)
                .into_iter()
                .filter(|n| *n != "link")
                .collect::<Vec<_>>(),
            ["alpha", "beta", "Bravo", "gamma"]
        );
        assert_eq!(visible(&names, "B", false), ["beta", "Bravo"]);
        assert_eq!(visible(&names, ".h", false), [".hidden"]);
        assert!(visible(&names, "", true).contains(&".hidden"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_listing_marks_repositories_and_says_what_went_wrong() {
        let root = scratch("listing");
        std::fs::create_dir_all(root.join("api/.git")).unwrap();
        std::fs::create_dir_all(root.join("notes")).unwrap();
        std::fs::create_dir_all(root.join(".cache")).unwrap();
        let home = root.clone();
        let reply = listing("~", false, Path::new("/"), Some(&home));
        assert_eq!(reply["t"], "dirs");
        assert_eq!(reply["shown"], "~");
        assert_eq!(reply["path"], root.display().to_string());
        assert_eq!(reply["git"], false);
        assert_eq!(
            reply["dirs"],
            json!([
                { "name": ".cache", "git": false },
                { "name": "api", "git": true },
                { "name": "notes", "git": false },
            ])
        );
        assert!(reply.get("error").is_none());

        let missing = listing("~/nope", false, Path::new("/"), Some(&home));
        assert_eq!(missing["error"], "There's no directory ~/nope.");
        assert_eq!(missing["dirs"], json!([]));
        assert_eq!(missing["parent"], root.display().to_string());

        std::fs::write(root.join("file.txt"), "x").unwrap();
        let file = listing("file.txt", false, &root, Some(&home));
        assert!(file["error"].as_str().unwrap().contains("~/file.txt"));
        assert!(subdirs(&root.join("nope")).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn opens_beside_the_last_repository_or_at_home() {
        let root = scratch("start");
        std::fs::create_dir_all(root.join("dev/api/.git")).unwrap();
        let home = root.clone();
        let base = Path::new("/");
        // Beside a repository; in any other directory.
        assert_eq!(start("~/dev/api", base, Some(&home)), root.join("dev"));
        assert_eq!(start("~/dev/api/", base, Some(&home)), root.join("dev"));
        assert_eq!(start("~/dev", base, Some(&home)), root.join("dev"));
        assert_eq!(
            start("~/dev/api/.git", base, Some(&home)),
            root.join("dev/api/.git")
        );
        // Not there yet, but where it would go is.
        assert_eq!(start("~/dev/new", base, Some(&home)), root.join("dev"));
        assert_eq!(start("~/gone/api", base, Some(&home)), root);
        assert_eq!(start("", base, Some(&home)), root);
        assert_eq!(start("dev/api", &root, Some(&home)), root.join("dev"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn paths_are_shown_from_home() {
        let home = Path::new("/home/me");
        assert_eq!(shown(Path::new("/home/me"), Some(home)), "~");
        assert_eq!(
            shown(Path::new("/home/me/dev/api"), Some(home)),
            "~/dev/api"
        );
        assert_eq!(shown(Path::new("/home/meant"), Some(home)), "/home/meant");
        assert_eq!(shown(Path::new("/srv"), None), "/srv");
        assert_eq!(
            resolve("~/dev", Path::new("/x"), Some(home)),
            PathBuf::from("/home/me/dev")
        );
        assert_eq!(
            resolve("dev", Path::new("/x"), Some(home)),
            PathBuf::from("/x/dev")
        );
        assert_eq!(
            resolve("/abs", Path::new("/x"), Some(home)),
            PathBuf::from("/abs")
        );
    }
}
