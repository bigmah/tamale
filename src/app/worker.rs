//! Being a worker: a session started by another to carry out a spec (see `crate::worker`).

use std::path::{Path, PathBuf};

use anyhow::Result;

use super::App;
use crate::session::Entry;
use crate::worker::{self, Outcome};

/// A worker's job: where to leave its result, and whether it has.
pub struct WorkerJob {
    dir: PathBuf,
    reported: bool,
    /// The session that started it, by its `sid`.
    parent: String,
}

impl App {
    /// Becomes the worker of the job in `dir`: takes its permission mode, and starts on its
    /// spec.
    pub fn start_worker(&mut self, dir: &Path) -> Result<()> {
        let job = worker::read_job(dir)?;
        crate::power::expect_answers();
        if let Some(mode) = crate::permissions::Mode::parse(&job.mode) {
            self.permissions.lock().unwrap().mode = mode;
        }
        self.worker_job = Some(WorkerJob {
            dir: dir.to_path_buf(),
            reported: false,
            parent: job.parent.clone(),
        });
        self.entries.push(Entry::Info(format!(
            "Working on a spec from another session, on branch {}. It gets the summary at the end.",
            job.branch
        )));
        self.send_user_prompt(job.spec);
        Ok(())
    }

    pub fn is_worker(&self) -> bool {
        self.worker_job.is_some()
    }

    /// The `sid` of the session that started this worker; empty for any other session.
    pub fn worker_parent(&self) -> String {
        self.worker_job
            .as_ref()
            .map(|job| job.parent.clone())
            .unwrap_or_default()
    }

    /// The worker's turn is over: leaves its summary for the session that started it, and
    /// exits (it stays saved).
    pub(super) fn worker_finished(&mut self) {
        if self.is_running() || !self.report_worker(self.turn_failed, None) {
            return;
        }
        self.should_quit = true;
    }

    /// Someone interrupted the worker, here or through `/sessions`: the session that started
    /// it gets what it has so far, and this one stays open for whoever took it over.
    pub(super) fn worker_interrupted(&mut self) {
        self.report_worker(
            true,
            Some("The user interrupted the worker before it finished. Its work so far:"),
        );
    }

    /// Writes the result, once. Whether it did.
    fn report_worker(&mut self, error: bool, preface: Option<&str>) -> bool {
        let Some(job) = &mut self.worker_job else {
            return false;
        };
        if job.reported {
            return false;
        }
        job.reported = true;
        let dir = job.dir.clone();
        let mut summary = summary(&self.entries);
        if let Some(preface) = preface {
            summary = format!("{preface}\n\n{summary}");
        }
        if let Err(e) = worker::write_outcome(&dir, &Outcome { summary, error }) {
            self.entries.push(Entry::Error(format!(
                "Couldn't hand the summary back: {e:#}"
            )));
        }
        true
    }
}

/// What the worker said last, with the errors after it.
fn summary(entries: &[Entry]) -> String {
    let start = entries
        .iter()
        .rposition(|e| matches!(e, Entry::Assistant(_)))
        .unwrap_or(entries.len());
    let mut parts: Vec<String> = Vec::new();
    for entry in &entries[start..] {
        match entry {
            Entry::Assistant(text) => parts.push(text.trim().to_string()),
            Entry::Error(text) => parts.push(format!("Error: {text}")),
            _ => {}
        }
    }
    if parts.is_empty() {
        parts.extend(entries.iter().rev().find_map(|e| match e {
            Entry::Error(text) => Some(format!("Error: {text}")),
            _ => None,
        }));
    }
    parts.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_is_the_last_reply_and_errors_after_it() {
        let entries = vec![
            Entry::User("spec".into()),
            Entry::Assistant("Looking.".into()),
            Entry::Tool {
                name: "bash".into(),
                summary: String::new(),
                description: String::new(),
                output: None,
            },
            Entry::Assistant("Done: added the flag.".into()),
        ];
        assert_eq!(summary(&entries), "Done: added the flag.");
        let mut failed = entries.clone();
        failed.push(Entry::Error("overloaded".into()));
        assert_eq!(
            summary(&failed),
            "Done: added the flag.\n\nError: overloaded"
        );
        let nothing = vec![Entry::User("spec".into()), Entry::Error("no key".into())];
        assert_eq!(summary(&nothing), "Error: no key");
    }
}
