//! The PostgreSQL client tools (`pg_dump`, `psql`, `pg_restore`, ...) for systems without them:
//! a portable build from theseus-rs/postgresql-binaries (compiled from PostgreSQL's release tags),
//! downloaded with the system's `curl`, checked against its SHA-256, unpacked with `tar` into
//! Tuskwright's data folder and used from there.

use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// The release downloaded. Same major as the SQL parser; its `pg_dump` reads servers up to 18.
pub const VERSION: &str = "18.7.0";
const RELEASES: &str = "https://github.com/theseus-rs/postgresql-binaries/releases/download";

/// Tuskwright's own folder for `name` in the user's data folder: `%LOCALAPPDATA%\tuskwright`,
/// `~/Library/Application Support/tuskwright`, or `$XDG_DATA_HOME/tuskwright`
/// (`~/.local/share/tuskwright`).
pub(crate) fn data(name: &str) -> Option<PathBuf> {
    let var = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let data = if cfg!(windows) {
        var("LOCALAPPDATA")?
    } else if cfg!(target_os = "macos") {
        var("HOME")?.join("Library/Application Support")
    } else {
        var("XDG_DATA_HOME").or_else(|| var("HOME").map(|h| h.join(".local/share")))?
    };
    Some(data.join("tuskwright").join(name))
}

/// Where the downloaded tools are.
pub fn dir() -> Option<PathBuf> {
    data("pg")
}

pub(crate) fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// The downloaded tools' `bin` folder, when they are there.
pub fn bin() -> Option<PathBuf> {
    let b = dir()?.join("bin");
    b.join(exe("pg_dump")).is_file().then_some(b)
}

/// The `pg_dump` to run: `TUSKWRIGHT_PG_DUMP`, else the downloaded one, else `pg_dump` on PATH.
pub fn pg_dump() -> String {
    std::env::var("TUSKWRIGHT_PG_DUMP")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| bin().map(|b| b.join(exe("pg_dump")).to_string_lossy().into_owned()))
        .unwrap_or_else(|| "pg_dump".to_owned())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// The `pg_dump` Tuskwright runs.
    pub pg_dump: String,
    /// What it prints for `--version`; `None` when it cannot run.
    pub version: Option<String>,
    /// The downloaded tools are in use.
    pub downloaded: bool,
    /// The release `install` downloads, and whether there is one for this system.
    pub available: String,
    pub can_install: bool,
}

pub fn status() -> Status {
    let pg_dump = pg_dump();
    let version = crate::live::command(&pg_dump)
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned());
    Status {
        downloaded: bin().is_some_and(|b| Path::new(&pg_dump).starts_with(b)),
        pg_dump,
        version,
        available: VERSION.to_owned(),
        can_install: target().is_some() && dir().is_some(),
    }
}

/// The build for this system; the Windows x64 one also runs on Windows on ARM.
pub(crate) fn target() -> Option<&'static str> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64" | "aarch64") => "x86_64-pc-windows-msvc",
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        _ => return None,
    })
}

/// Windows' own `curl` and `tar`: a GNU tar earlier on PATH (Git Bash) misreads `C:` paths.
fn system_tool(name: &str) -> PathBuf {
    if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        PathBuf::from(root).join("System32").join(exe(name))
    } else {
        PathBuf::from(name)
    }
}

pub(crate) fn run(name: &str, args: &[&str], at: &Path, progress: bool) -> Result<(), String> {
    let mut c = crate::live::command(&system_tool(name).to_string_lossy());
    c.args(args).current_dir(at);
    if progress {
        c.stderr(std::process::Stdio::inherit());
    }
    let out = c.output().map_err(|e| format!("cannot run {name}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{name} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

fn sha256(path: &Path) -> Result<String, String> {
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h).map_err(|e| e.to_string())?;
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Downloads `{url}/{archive}` into the folder `at` and checks it against `{archive}.sha256` there.
/// `progress`: show curl's progress bar on standard error (the command line).
pub(crate) fn fetch(url: &str, archive: &str, at: &Path, progress: bool) -> Result<(), String> {
    let curl = |file: &str, out: &str, p: bool| {
        let from = format!("{url}/{file}");
        let how = if p { "--progress-bar" } else { "-sS" };
        run(
            "curl",
            &[how, "-fL", "--retry", "2", "-o", out, &from],
            at,
            p,
        )
    };
    curl(&format!("{archive}.sha256"), "sum", false)?;
    curl(archive, archive, progress)?;
    let sums = std::fs::read_to_string(at.join("sum")).map_err(|e| e.to_string())?;
    let want = sums.split_whitespace().next().unwrap_or("");
    if want.to_ascii_lowercase() != sha256(&at.join(archive))? {
        return Err(format!(
            "{archive}: the checksum does not match; nothing was installed"
        ));
    }
    Ok(())
}

/// Downloads and unpacks the tools (replacing an earlier download); returns their `bin` folder.
/// `progress`: show curl's progress bar on standard error (the command line).
pub fn install(progress: bool) -> Result<PathBuf, String> {
    let target = target().ok_or(
        "there is no portable build for this system: install the PostgreSQL client tools with your package manager",
    )?;
    let dest = dir().ok_or("no data folder: HOME (LOCALAPPDATA on Windows) is not set")?;
    let parent = dest.parent().ok_or("no data folder")?;
    let tmp = parent.join(format!("pg-download-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let result = (|| {
        let name = format!("postgresql-{VERSION}-{target}");
        let archive = format!("{name}.tar.gz");
        fetch(&format!("{RELEASES}/{VERSION}"), &archive, &tmp, progress)?;
        run("tar", &["-xzf", &archive], &tmp, false)?;
        if dest.exists() {
            std::fs::remove_dir_all(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        }
        std::fs::rename(tmp.join(&name), &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        Ok(dest.join("bin"))
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_release_target_has_a_build() {
        // The five targets Tuskwright is released for (`.github/workflows/release.yml`).
        assert!(target().is_some());
        assert!(dir().is_some());
        assert_eq!(
            sha256(Path::new(file!())).map(|h| h.len()),
            Ok(64),
            "hex SHA-256"
        );
    }

    /// Downloads about 50 MB: `cargo test -- --ignored pgtools`.
    #[test]
    #[ignore]
    fn install_downloads_a_working_pg_dump() {
        let bin = install(false).unwrap();
        let s = status();
        assert!(s.downloaded, "{s:?}");
        assert!(s.version.unwrap().contains("18."), "{bin:?}");
    }
}
