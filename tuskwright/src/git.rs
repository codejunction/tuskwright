//! Source control for a project through the `git` command line (the user's own git, config and
//! credentials). Paths are relative to the project folder, which may sit inside a larger repository.

use serde::Serialize;
use std::path::Path;

fn git(dir: &str, args: &[&str]) -> Result<String, String> {
    let out = crate::live::command("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        Ok(text)
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(format!(
            "{}{}",
            err.trim(),
            if text.trim().is_empty() {
                String::new()
            } else {
                format!("\n{}", text.trim())
            }
        ))
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    /// Relative to the project.
    pub path: String,
    /// `M` modified, `A` added, `D` deleted, `R` renamed, `?` untracked.
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub repo: bool,
    pub branch: String,
    /// `ahead 1, behind 2` as git writes it, or empty.
    pub sync: String,
    pub changes: Vec<Change>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub hash: String,
    pub author: String,
    pub date: String,
    pub subject: String,
}

/// The project's folder inside its repository (`db/` or empty).
fn prefix(dir: &str) -> Result<String, String> {
    Ok(git(dir, &["rev-parse", "--show-prefix"])?.trim().to_owned())
}

pub fn status(dir: &str) -> Result<Status, String> {
    if git(dir, &["rev-parse", "--is-inside-work-tree"]).is_err() {
        return Ok(Status {
            repo: false,
            branch: String::new(),
            sync: String::new(),
            changes: vec![],
        });
    }
    let pre = prefix(dir)?;
    let out = git(
        dir,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--branch",
            "--untracked-files=all",
            "--",
            ".",
        ],
    )?;
    let mut st = Status {
        repo: true,
        branch: String::new(),
        sync: String::new(),
        changes: vec![],
    };
    let mut items = out.split('\0').filter(|s| !s.is_empty());
    while let Some(item) = items.next() {
        if let Some(b) = item.strip_prefix("## ") {
            let b = b.strip_prefix("No commits yet on ").unwrap_or(b);
            let (name, sync) = b.split_once(" [").unwrap_or((b, ""));
            st.branch = name.split("...").next().unwrap_or(name).to_owned();
            st.sync = sync.trim_end_matches(']').to_owned();
            continue;
        }
        let (code, path) = item.split_at(3.min(item.len()));
        let code = code.trim();
        if code.starts_with('R') {
            items.next(); // the old name
        }
        let status = if code == "??" {
            "?"
        } else if code.contains('D') {
            "D"
        } else if code.contains('A') {
            "A"
        } else if code.contains('R') {
            "R"
        } else {
            "M"
        };
        st.changes.push(Change {
            path: path.strip_prefix(&pre).unwrap_or(path).to_owned(),
            status: status.to_owned(),
        });
    }
    Ok(st)
}

/// A project file as committed in HEAD (empty when it is new).
pub fn head_text(dir: &str, path: &str) -> Result<String, String> {
    let pre = prefix(dir)?;
    Ok(git(dir, &["show", &format!("HEAD:{pre}{path}")]).unwrap_or_default())
}

/// Commits every change in the project folder.
pub fn commit(dir: &str, message: &str) -> Result<String, String> {
    if message.trim().is_empty() {
        return Err("a commit message is needed".into());
    }
    git(dir, &["add", "-A", "--", "."])?;
    git(dir, &["commit", "-m", message, "--", "."])
}

pub fn log(dir: &str, path: &str) -> Result<Vec<Commit>, String> {
    let what = if path.is_empty() { "." } else { path };
    let out = git(
        dir,
        &[
            "log",
            "-n",
            "200",
            "--format=%H%x1f%an%x1f%aI%x1f%s",
            "--",
            what,
        ],
    )
    .unwrap_or_default();
    Ok(out
        .lines()
        .filter_map(|l| {
            let mut f = l.split('\x1f');
            Some(Commit {
                hash: f.next()?.to_owned(),
                author: f.next()?.to_owned(),
                date: f.next()?.to_owned(),
                subject: f.next().unwrap_or("").to_owned(),
            })
        })
        .collect())
}

/// A commit's message and its changes to the project as a patch.
pub fn show(dir: &str, hash: &str) -> Result<String, String> {
    if hash.is_empty() || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("not a commit hash".into());
    }
    git(
        dir,
        &[
            "show",
            "--stat",
            "--patch",
            "--format=commit %H%nAuthor: %an <%ae>%nDate:   %aD%n%n%B",
            hash,
            "--",
            ".",
        ],
    )
}

pub fn init(dir: &str) -> Result<String, String> {
    if !Path::new(dir).is_dir() {
        return Err(format!("{dir} is not a folder"));
    }
    git(dir, &["init"])
}

pub fn pull(dir: &str) -> Result<String, String> {
    git(dir, &["pull", "--ff-only"])
}

pub fn push(dir: &str) -> Result<String, String> {
    git(dir, &["push"]).or_else(|e| {
        if e.contains("has no upstream branch") {
            git(dir, &["push", "-u", "origin", "HEAD"])
        } else {
            Err(e)
        }
    })
}
