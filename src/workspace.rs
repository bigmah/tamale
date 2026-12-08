//! The working directory and additional directories included in the agent's task.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

#[derive(Clone, Debug)]
pub struct Workspace {
    pub cwd: PathBuf,
    pub additional_dirs: Vec<PathBuf>,
}

impl Workspace {
    pub fn current() -> Result<Self> {
        Ok(Self {
            cwd: std::env::current_dir()?,
            additional_dirs: Vec::new(),
        })
    }

    /// `path` as typed, against cwd and with ~/ expanded.
    fn expand(&self, path: &Path) -> Result<PathBuf> {
        ensure!(
            !path.as_os_str().is_empty(),
            "directory path must not be empty"
        );
        if path == Path::new("~") || path.starts_with("~/") {
            let home = std::env::var_os("HOME").context("HOME is not set; use an absolute path")?;
            Ok(PathBuf::from(home).join(path.strip_prefix("~")?))
        } else {
            Ok(self.cwd.join(path))
        }
    }

    /// Resolve against cwd, expand ~/ and deduplicate canonical paths (including symlinks).
    /// Returns false if the directory is already included.
    pub fn add_dir(&mut self, path: &Path) -> Result<bool> {
        let expanded = self.expand(path)?;
        let resolved = expanded
            .canonicalize()
            .with_context(|| format!("opening directory {}", expanded.display()))?;
        ensure!(
            resolved.is_dir(),
            "{} is not a directory",
            resolved.display()
        );
        let cwd = self.cwd.canonicalize().unwrap_or_else(|_| self.cwd.clone());
        if resolved == cwd || self.additional_dirs.contains(&resolved) {
            return Ok(false);
        }
        self.additional_dirs.push(resolved);
        Ok(true)
    }

    /// Takes a directory `add_dir` added back out, and gives it. It's named as it was
    /// added (resolved the same way, so a symlink or `..` finds it), as it's listed, or by
    /// its folder's name when only one of them has it; one that's gone from the disk can
    /// still be named. The working directory is the session's own, and stays.
    pub fn remove_dir(&mut self, path: &Path) -> Result<PathBuf> {
        let expanded = self.expand(path)?;
        let resolved = expanded.canonicalize().unwrap_or_else(|_| expanded.clone());
        let at = |dir: &Path| self.additional_dirs.iter().position(|d| d == dir);
        let found = at(&resolved).or_else(|| at(&expanded)).or_else(|| {
            // A folder's name, when it says which.
            let mut named = self
                .additional_dirs
                .iter()
                .enumerate()
                .filter(|(_, dir)| dir.file_name() == Some(path.as_os_str()));
            match (named.next(), named.next()) {
                (Some((at, _)), None) => Some(at),
                _ => None,
            }
        });
        if let Some(at) = found {
            return Ok(self.additional_dirs.remove(at));
        }
        let cwd = self.cwd.canonicalize().unwrap_or_else(|_| self.cwd.clone());
        ensure!(
            resolved != cwd,
            "{} is the working directory, which stays in scope",
            resolved.display()
        );
        anyhow::bail!("{} isn't one of the added directories", resolved.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_paths_and_rejects_files_and_missing_directories_without_changing_scope() {
        let root =
            std::env::temp_dir().join(format!("tamale-workspace-{}", crate::session::new_id()));
        std::fs::create_dir_all(root.join("project")).unwrap();
        std::fs::create_dir_all(root.join("shared files")).unwrap();
        std::fs::write(root.join("file"), "text").unwrap();
        let mut workspace = Workspace {
            cwd: root.join("project"),
            additional_dirs: Vec::new(),
        };
        assert!(!workspace.add_dir(Path::new(".")).unwrap());
        assert!(workspace.add_dir(Path::new("../shared files")).unwrap());
        let canonical = root.join("shared files").canonicalize().unwrap();
        assert_eq!(workspace.additional_dirs, [canonical.clone()]);
        assert!(!workspace.add_dir(&canonical).unwrap());
        assert!(
            !workspace
                .add_dir(Path::new("../shared files/../shared files"))
                .unwrap()
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&canonical, root.join("alias")).unwrap();
            assert!(!workspace.add_dir(Path::new("../alias")).unwrap());
        }
        for path in ["", "../file", "../missing"] {
            assert!(workspace.add_dir(Path::new(path)).is_err());
        }
        assert_eq!(workspace.additional_dirs, [canonical]);
        assert_eq!(workspace.cwd, root.join("project"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn removes_an_added_directory_however_it_is_named_and_never_the_working_directory() {
        let root =
            std::env::temp_dir().join(format!("tamale-workspace-{}", crate::session::new_id()));
        for dir in ["project", "shared", "a/lib", "b/lib"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let mut workspace = Workspace {
            cwd: root.join("project"),
            additional_dirs: Vec::new(),
        };
        let canonical = |dir: &str| root.join(dir).canonicalize().unwrap();
        let fill = |workspace: &mut Workspace| {
            for dir in ["../shared", "../a/lib", "../b/lib"] {
                workspace.add_dir(Path::new(dir)).unwrap();
            }
        };
        fill(&mut workspace);
        // As it was added, as it's listed, and by its folder's name.
        assert_eq!(
            workspace.remove_dir(Path::new("../shared")).unwrap(),
            canonical("shared")
        );
        assert_eq!(
            workspace.remove_dir(&canonical("a/lib")).unwrap(),
            canonical("a/lib")
        );
        assert_eq!(workspace.additional_dirs, [canonical("b/lib")]);
        assert_eq!(
            workspace.remove_dir(Path::new("lib")).unwrap(),
            canonical("b/lib")
        );
        assert!(workspace.additional_dirs.is_empty());
        // A name two of them have doesn't say which.
        fill(&mut workspace);
        assert!(workspace.remove_dir(Path::new("lib")).is_err());
        assert_eq!(workspace.additional_dirs.len(), 3);
        // One that's gone from the disk can still be taken out.
        std::fs::remove_dir_all(root.join("shared")).unwrap();
        let gone = workspace.additional_dirs[0].clone();
        assert_eq!(workspace.remove_dir(&gone).unwrap(), gone);
        // Not the working directory, nor what was never added, nor nothing.
        for path in [".", "../project", "../missing", ""] {
            assert!(workspace.remove_dir(Path::new(path)).is_err(), "{path}");
        }
        assert_eq!(workspace.additional_dirs.len(), 2);
        assert_eq!(workspace.cwd, root.join("project"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn expands_home_without_changing_the_process_directory() {
        let Some(home) = std::env::var_os("HOME") else {
            return;
        };
        let mut workspace = Workspace::current().unwrap();
        let cwd = workspace.cwd.clone();
        workspace.add_dir(Path::new("~")).unwrap();
        let expected = PathBuf::from(home).canonicalize().unwrap();
        assert!(
            workspace.additional_dirs.contains(&expected)
                || cwd.canonicalize().unwrap() == expected
        );
        assert!(!workspace.add_dir(Path::new("~/.")).unwrap());
        assert_eq!(std::env::current_dir().unwrap(), cwd);
    }
}
