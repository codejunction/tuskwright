//! `list plugins`, `install plugin` and `uninstall plugin` (ADR-035): the plugins that come with
//! Tuskwright, built with each release for every system and put in Tuskwright's data folder.

use crate::pgtools::{data, exe, fetch, run, target};
use crate::plugins::{OURS, PREFIX, Plugin, installed};
use std::path::{Path, PathBuf};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASES: &str = "https://github.com/codejunction/tuskwright/releases/download";

fn folder() -> Result<PathBuf, String> {
    data("plugins")
        .ok_or_else(|| "no data folder: HOME (LOCALAPPDATA on Windows) is not set".to_owned())
}

fn program(name: &str) -> String {
    exe(&format!("{PREFIX}{name}"))
}

/// A line of `list plugins`.
pub struct Listed {
    pub name: String,
    pub provider: String,
    pub state: String,
}

/// Tuskwright's plugins, installed or not, and any others there are.
pub fn list() -> Vec<Listed> {
    let mut there = installed();
    let own = folder().ok();
    let mut state = |name: &str, ours: bool| {
        let path = there.remove(name)?;
        Some(match Plugin::start(&path) {
            Err(e) => (None, format!("does not work: {e}")),
            Ok(p) => {
                let m = &p.manifest;
                let mut s = format!("installed {}", m.version);
                if !own.as_ref().is_some_and(|o| path.starts_with(o)) {
                    s += &format!(", {}", path.display());
                }
                if ours && m.version != VERSION {
                    s += &format!(" (for {VERSION}: tuskwright install plugin {name})");
                }
                (Some(m.display_name.clone()), s)
            }
        })
    };
    let mut all: Vec<Listed> = OURS
        .iter()
        .map(|(name, provider)| Listed {
            name: (*name).to_owned(),
            provider: (*provider).to_owned(),
            state: state(name, true).map_or("not installed".to_owned(), |(_, s)| s),
        })
        .collect();
    for name in installed().into_keys() {
        if let Some((provider, s)) = state(&name, false) {
            all.push(Listed {
                provider: provider.unwrap_or_else(|| name.clone()),
                name,
                state: s,
            });
        }
    }
    all
}

/// Downloads the plugins `names` of this version of Tuskwright, replacing the ones there are;
/// returns each one's name and version. All of them or, when one is not right, none.
pub fn install(names: &[String], progress: bool) -> Result<Vec<(String, String)>, String> {
    for n in names {
        if !OURS.iter().any(|(o, _)| o == n) {
            let ours: Vec<&str> = OURS.iter().map(|(o, _)| *o).collect();
            return Err(format!("no plugin {n}. There are {}", ours.join(", ")));
        }
    }
    let target = target().ok_or("there are no prebuilt plugins for this system")?;
    let to = folder()?;
    let tmp = to.join(format!("download-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let result = download(names, target, &tmp, progress).and_then(|done| {
        for n in names {
            let f = to.join(program(n));
            std::fs::rename(tmp.join(program(n)), &f)
                .map_err(|e| format!("{}: {e}", f.display()))?;
        }
        Ok(done)
    });
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

/// Puts the programs in the folder `at`, tried out.
fn download(
    names: &[String],
    target: &str,
    at: &Path,
    progress: bool,
) -> Result<Vec<(String, String)>, String> {
    // Another place with the same files: a mirror, or a folder (file://) in the tests.
    let base = std::env::var("TUSKWRIGHT_RELEASES").unwrap_or_else(|_| RELEASES.to_owned());
    let archive = format!("tuskwright-plugins-{target}.tar.gz");
    fetch(&format!("{base}/v{VERSION}"), &archive, at, progress).map_err(|e| {
        if e.contains("404") || e.contains("open file") {
            format!("Tuskwright {VERSION} has no plugins to download for {target}")
        } else {
            e
        }
    })?;
    let programs: Vec<String> = names.iter().map(|n| program(n)).collect();
    let mut args = vec!["-xzf", &archive];
    args.extend(programs.iter().map(String::as_str));
    run("tar", &args, at, false)?;
    let mut done = vec![];
    for n in names {
        let version = Plugin::start(&at.join(program(n)))?
            .manifest
            .version
            .clone();
        done.push((n.clone(), version));
    }
    Ok(done)
}

/// Removes the plugin `name`, if it is one `install` put there; returns another copy there is,
/// which is the one used from then on.
pub fn uninstall(name: &str) -> Result<Option<PathBuf>, String> {
    let own = folder()?;
    // A name read back from the folder, never a path.
    let ours = std::fs::read_dir(&own)
        .into_iter()
        .flatten()
        .flatten()
        .find(|f| f.file_name() == program(name).as_str());
    if let Some(f) = ours {
        std::fs::remove_file(f.path()).map_err(|e| format!("{}: {e}", f.path().display()))?;
        return Ok(installed().remove(name));
    }
    Err(match installed().remove(name) {
        Some(path) => format!(
            "{name} was not installed by Tuskwright: remove {} yourself",
            path.display()
        ),
        None => format!("{name} is not installed"),
    })
}
