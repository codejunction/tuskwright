//! `list plugins`, `install plugin` and `uninstall plugin`, with a release in a folder in place of
//! GitHub's. Its plugins are all the one in `examples/tuskwright-plugin-fake.rs` (version 1.0.0).

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn program(name: &str) -> String {
    format!("tuskwright-plugin-{name}{}", std::env::consts::EXE_SUFFIX)
}

/// A home folder and a release of its own per test, gone afterwards.
struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("tw-install-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        Home(dir)
    }
    /// Publishes `plugins` as this version's release.
    fn release(&self, plugins: &[&str]) {
        let at = self.0.join("releases").join(format!("v{VERSION}"));
        std::fs::create_dir_all(&at).unwrap();
        for p in plugins {
            self.copy_fake(&at.join(program(p)));
        }
        let archive = at.join(self.archive());
        let tar = if cfg!(windows) {
            r"C:\Windows\System32\tar.exe"
        } else {
            "tar"
        };
        let mut c = Command::new(tar);
        c.current_dir(&at).arg("-czf").arg(&archive);
        assert!(
            c.args(plugins.iter().map(|p| program(p)))
                .status()
                .unwrap()
                .success()
        );
        let sum = Sha256::digest(std::fs::read(&archive).unwrap());
        let hex: String = sum.iter().map(|b| format!("{b:02x}")).collect();
        let file = archive.with_file_name(format!("{}.sha256", self.archive()));
        std::fs::write(file, format!("{hex}  {}\n", self.archive())).unwrap();
    }
    fn archive(&self) -> String {
        let os = match std::env::consts::OS {
            "macos" => "apple-darwin",
            "windows" => "pc-windows-msvc",
            _ => "unknown-linux-gnu",
        };
        format!(
            "tuskwright-plugins-{}-{os}.tar.gz",
            std::env::consts::ARCH.replace("arm64", "aarch64")
        )
    }
    fn copy_fake(&self, to: &Path) {
        let exe = Path::new(env!("CARGO_BIN_EXE_tuskwright"));
        let fake = exe.parent().unwrap().join("examples").join(program("fake"));
        // `cargo test` builds it, `cargo test --test install` does not.
        std::fs::copy(fake, to).expect("run `cargo build --examples` first");
    }
    /// Runs `tuskwright`: what it printed, what it said on standard error, and whether it went well.
    fn run(&self, args: &str) -> (String, String, bool) {
        self.run_with(args, &[])
    }
    fn run_with(&self, args: &str, env: &[(&str, &str)]) -> (String, String, bool) {
        let releases = self.0.join("releases").to_string_lossy().replace('\\', "/");
        let slash = if releases.starts_with('/') { "" } else { "/" };
        let system = std::env::var_os("PATH").unwrap_or_default();
        let mut path = vec![self.0.join("bin")];
        path.extend(std::env::split_paths(&system));
        let mut c = Command::new(env!("CARGO_BIN_EXE_tuskwright"));
        c.args(args.split(' '))
            .env("HOME", &self.0)
            .env("LOCALAPPDATA", &self.0)
            .env("XDG_DATA_HOME", self.0.join("data"))
            .env("PATH", std::env::join_paths(path).unwrap())
            .env("TUSKWRIGHT_RELEASES", format!("file://{slash}{releases}"))
            .env_remove("TUSKWRIGHT_PLUGIN_PATH")
            .envs(env.iter().copied());
        let o = c.output().unwrap();
        let text = |b: Vec<u8>| String::from_utf8(b).unwrap();
        (text(o.stdout), text(o.stderr), o.status.success())
    }
    /// The line `list plugins` has for `name`.
    fn listed(&self, name: &str) -> String {
        let (out, err, ok) = self.run("list plugins");
        assert!(ok, "{err}");
        let line = out.lines().find(|l| l.split(' ').next() == Some(name));
        line.unwrap_or_else(|| panic!("no {name} in:\n{out}"))
            .to_owned()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn lists_every_plugin_there_is() {
    let h = Home::new("list");
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins/providers/src/bin");
    let mut programs = 0;
    for f in std::fs::read_dir(dir).unwrap() {
        let file = f.unwrap().file_name().into_string().unwrap();
        let name = file.strip_prefix("tuskwright-plugin-").unwrap();
        let line = h.listed(name.strip_suffix(".rs").unwrap());
        assert!(line.ends_with("not installed"), "{line}");
        programs += 1;
    }
    let (out, _, _) = h.run("list plugins");
    assert_eq!(out.lines().count(), programs, "{out}");
}

/// `list plugins` compares a plugin's version with Tuskwright's: docs/RELEASING.md sets both.
#[test]
fn the_plugins_have_tuskwrights_version() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins/providers/Cargo.toml");
    let toml = std::fs::read_to_string(file).unwrap();
    assert!(toml.contains(&format!("version = \"{VERSION}\"\n")));
}

#[test]
fn installs_and_uninstalls_a_plugin() {
    let h = Home::new("one");
    h.release(&["neon", "supabase"]);
    let (out, err, ok) = h.run("install plugin supabase");
    assert!(ok && out.contains("supabase is installed"), "{out}{err}");
    assert!(h.listed("supabase").contains(" installed 1.0.0"));
    // Only the one asked for.
    assert!(h.listed("neon").ends_with("not installed"));
    // It is the one used from here on.
    let (out, _, _) = h.run("plugin list");
    assert!(out.contains("supabase  Fake 1.0.0"), "{out}");

    let (out, err, ok) = h.run("uninstall plugin supabase");
    assert!(ok && out.contains("supabase is uninstalled"), "{out}{err}");
    assert!(h.listed("supabase").ends_with("not installed"));
    let (_, err, ok) = h.run("uninstall plugin supabase");
    assert!(!ok && err.contains("supabase is not installed"), "{err}");
}

#[test]
fn takes_several_and_says_plugins_too() {
    let h = Home::new("several");
    h.release(&["neon", "supabase", "render"]);
    assert!(h.run("install plugins neon render").2);
    assert!(h.listed("neon").contains(" installed 1.0.0"));
    assert!(h.listed("render").contains(" installed 1.0.0"));
    assert!(h.run("uninstall plugins neon render").2);
    assert!(h.listed("neon").ends_with("not installed"));
}

#[test]
fn installing_again_replaces_it() {
    let h = Home::new("again");
    h.release(&["neon"]);
    assert!(h.run("install plugin neon").2);
    // The fake is of another version than Tuskwright: the way to the right one is shown.
    let line = h.listed("neon");
    assert!(line.contains("tuskwright install plugin neon"), "{line}");
    assert!(h.run("install plugin neon").2);
    // Nothing of the download stays behind.
    let mut left = vec![h.0.clone()];
    while let Some(d) = left.pop() {
        for f in std::fs::read_dir(d).unwrap().flatten() {
            let name = f.file_name().into_string().unwrap();
            assert!(!name.contains("download"), "{name}");
            if f.path().is_dir() {
                left.push(f.path());
            }
        }
    }
}

#[test]
fn an_unknown_name_shows_the_ones_there_are() {
    let h = Home::new("unknown");
    h.release(&["neon"]);
    for name in ["supabse", "../neon"] {
        let (_, err, ok) = h.run(&format!("install plugin {name}"));
        assert!(!ok && err.contains("supabase") && err.contains("neon"));
    }
    // A wrong name among good ones: nothing is installed.
    assert!(!h.run("install plugin neon supabse").2);
    assert!(h.listed("neon").ends_with("not installed"));
}

#[test]
fn a_damaged_download_is_not_installed() {
    let h = Home::new("damaged");
    h.release(&["neon"]);
    let at = h.0.join("releases").join(format!("v{VERSION}"));
    let zeros = format!("{:064}  x\n", 0);
    std::fs::write(at.join(format!("{}.sha256", h.archive())), zeros).unwrap();
    let (_, err, ok) = h.run("install plugin neon");
    assert!(!ok && err.contains("checksum"), "{err}");
    assert!(h.listed("neon").ends_with("not installed"));
}

#[test]
fn a_release_without_plugins_is_named() {
    let h = Home::new("none");
    let (_, err, ok) = h.run("install plugin neon");
    assert!(
        !ok && err.contains(&format!("Tuskwright {VERSION} has no plugins to download")),
        "{err}"
    );
}

#[test]
fn a_plugin_from_elsewhere_is_left_alone() {
    let h = Home::new("elsewhere");
    let theirs = h.0.join("bin").join(program("neon"));
    h.copy_fake(&theirs);
    h.copy_fake(&h.0.join("bin").join(program("acme")));
    let (_, err, ok) = h.run("uninstall plugin neon");
    let path = theirs.to_string_lossy();
    assert!(!ok && err.contains(&*path) && theirs.is_file(), "{err}");
    // One that is not Tuskwright's own is listed too.
    assert!(h.listed("acme").contains(" installed 1.0.0"));
}

#[test]
fn uninstalls_its_own_copy_when_there_is_another() {
    let h = Home::new("two");
    h.release(&["neon"]);
    assert!(h.run("install plugin neon").2);
    let theirs = h.0.join("mine").join(program("neon"));
    std::fs::create_dir_all(theirs.parent().unwrap()).unwrap();
    h.copy_fake(&theirs);
    let folder = theirs.parent().unwrap().to_str().unwrap();
    let env = [("TUSKWRIGHT_PLUGIN_PATH", folder)];
    let (out, err, ok) = h.run_with("uninstall plugin neon", &env);
    assert!(ok && out.contains("neon is uninstalled"), "{out}{err}");
    // The other one is used from now on, which is worth knowing.
    assert!(out.contains(folder) && theirs.is_file(), "{out}");
    assert!(h.listed("neon").ends_with("not installed"));
}

#[test]
fn an_environment_without_its_plugin_says_how_to_get_it() {
    let h = Home::new("missing");
    let (_, err, ok) = h.run("plugin discover neon");
    assert!(!ok && err.contains("tuskwright install plugin neon"));
}
