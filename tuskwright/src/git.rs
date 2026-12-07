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

/// HEAD's short hash and whether the project folder has changes not committed; `None` outside
/// a repository or before the first commit.
pub fn head(dir: &str) -> Option<(String, bool)> {
    let hash = git(dir, &["rev-parse", "--short", "HEAD"]).ok()?;
    // Deployments and snapshots Tuskwright writes itself do not count.
    let dirty = !git(
        dir,
        &["status", "--porcelain", "--", ".", ":(exclude).tuskwright"],
    )
    .ok()?
    .trim()
    .is_empty();
    Some((hash.trim().to_owned(), dirty))
}

/// Commits in `to` that `from` does not have; `None` when either is unknown.
pub fn behind(dir: &str, from: &str, to: &str) -> Option<u64> {
    git(dir, &["rev-list", "--count", &format!("{from}..{to}")])
        .ok()?
        .trim()
        .parse()
        .ok()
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

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Branches {
    pub current: String,
    pub local: Vec<String>,
    /// Remote branches without a local one of the same name, as `origin/name`.
    pub remote: Vec<String>,
}

pub fn branches(dir: &str) -> Result<Branches, String> {
    let list = |args: &[&str]| -> Result<Vec<String>, String> {
        Ok(git(dir, args)?
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect())
    };
    let current = git(dir, &["branch", "--show-current"])?.trim().to_owned();
    let local = list(&["branch", "--format=%(refname:short)"])?;
    let remote = list(&["branch", "-r", "--format=%(refname:short)"])?
        .into_iter()
        // `origin` alone is the remote's HEAD.
        .filter(|r| {
            r.split_once('/')
                .is_some_and(|(_, n)| n != "HEAD" && !local.iter().any(|l| l == n))
        })
        .collect();
    Ok(Branches {
        current,
        local,
        remote,
    })
}

fn branch_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() || name.starts_with('-') {
        return Err(format!("'{name}' is not a branch name"));
    }
    Ok(name)
}

/// Switches to a branch; a remote one (`origin/name`) gets a local branch that tracks it.
pub fn switch(dir: &str, name: &str) -> Result<String, String> {
    let name = branch_name(name)?;
    let out = git(dir, &["switch", name]);
    match out {
        Err(e) if name.contains('/') && e.contains("invalid reference") => {
            let local = name.split_once('/').map_or(name, |(_, n)| n);
            git(dir, &["switch", "-c", local, "--track", name])
        }
        r => r,
    }
}

/// Creates a branch from the current commit and switches to it.
pub fn new_branch(dir: &str, name: &str) -> Result<String, String> {
    let name = branch_name(name)?;
    git(dir, &["check-ref-format", "--branch", name])?;
    git(dir, &["switch", "-c", name])
}

/// Throws away the changes to `path` (every change in the project when empty): tracked files go
/// back to the last commit, new files are deleted.
pub fn discard(dir: &str, path: &str) -> Result<String, String> {
    let what = if path.is_empty() { "." } else { path };
    // Unstage first; fails harmlessly before the first commit or for untracked files.
    let _ = git(dir, &["reset", "-q", "--", what]);
    let tracked = !git(dir, &["ls-files", "--", what])?.trim().is_empty();
    if tracked {
        git(dir, &["checkout", "--", what])?;
    }
    git(dir, &["clean", "-fdq", "--", what])?;
    Ok(format!(
        "Discarded changes to {}",
        if path.is_empty() { "the project" } else { path }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branches_and_discard() {
        let root = std::env::temp_dir().join(format!("tusk-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let dir = root.to_string_lossy().into_owned();
        let d = dir.as_str();
        init(d).unwrap();
        git(d, &["config", "user.email", "t@example.com"]).unwrap();
        git(d, &["config", "user.name", "T"]).unwrap();
        std::fs::write(root.join("a.sql"), "one").unwrap();
        commit(d, "first").unwrap();

        new_branch(d, "feature").unwrap();
        assert_eq!(branches(d).unwrap().current, "feature");
        assert!(new_branch(d, "-x").is_err());
        let main = branches(d)
            .unwrap()
            .local
            .into_iter()
            .find(|b| b != "feature")
            .unwrap();
        switch(d, &main).unwrap();
        assert_eq!(branches(d).unwrap().current, main);

        std::fs::write(root.join("a.sql"), "two").unwrap();
        std::fs::write(root.join("b.sql"), "new").unwrap();
        assert_eq!(status(d).unwrap().changes.len(), 2);
        discard(d, "b.sql").unwrap();
        assert!(!root.join("b.sql").exists());
        discard(d, "").unwrap();
        assert_eq!(std::fs::read_to_string(root.join("a.sql")).unwrap(), "one");
        assert!(status(d).unwrap().changes.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
