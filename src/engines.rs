//! Resolve installed editors, without installing software or launching a GUI.
use std::{collections::HashSet, env, ffi::OsString, path::{Path, PathBuf}, process::Stdio, time::Duration};

use serde::Serialize;
use tokio::{io::AsyncReadExt, time::{Instant, timeout}};

use crate::adapters::process::headless;

#[derive(Clone, Copy)]
pub struct Craft {
    name: &'static str,
    slug: &'static str,
    cli_env: &'static str,
    desktop_env: &'static str,
    cli_download_url: Option<&'static str>,
}

pub const FILM: Craft = Craft {
    name: "FilmCraft", slug: "filmcraft", cli_env: "FILMCRAFT_CLI", desktop_env: "FILMCRAFT_DESKTOP",
    cli_download_url: Some("https://www.getartcraft.com/apps/filmcraft"),
};
pub const EFFECT: Craft = Craft {
    name: "EffectCraft", slug: "effectcraft", cli_env: "EFFECTCRAFT_CLI", desktop_env: "EFFECTCRAFT_DESKTOP",
    cli_download_url: Some("https://www.getartcraft.com/apps/effectcraft"),
};
pub const PHOTO: Craft = Craft {
    name: "PhotoCraft", slug: "photocraft", cli_env: "PHOTOCRAFT_CLI", desktop_env: "PHOTOCRAFT_DESKTOP",
    cli_download_url: None,
};
pub const GIMP: Craft = Craft {
    name: "GIMP 3", slug: "gimp", cli_env: "GIMP_CLI", desktop_env: "GIMP_DESKTOP",
    cli_download_url: Some("https://www.gimp.org/downloads/"),
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Override,
    Path,
    NativeInstall,
    Snap,
    Workspace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ready,
    Missing,
    NotRunnable,
    FlatpakOnly,
}

#[derive(Debug, Clone, Serialize)]
pub struct CraftHealth {
    pub available: bool,
    pub status: Status,
    pub path: Option<PathBuf>,
    pub source: Option<Source>,
    pub version: Option<String>,
    pub desktop_available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cli_download_url: Option<&'static str>,
    pub detail: String,
}

#[derive(Clone)]
pub struct InstalledCraft {
    pub health: CraftHealth,
    pub desktop: Option<PathBuf>,
}

impl InstalledCraft {
    pub fn cli(&self) -> anyhow::Result<&Path> {
        if let (true, Some(path)) = (self.health.available, self.health.path.as_deref()) { return Ok(path); }
        anyhow::bail!("{}", self.health.detail)
    }
}

pub struct Locations {
    path: Vec<PathBuf>,
    bins: Vec<PathBuf>,
    #[cfg(windows)]
    msi_roots: Vec<PathBuf>,
    #[cfg(target_os = "macos")]
    applications: Vec<PathBuf>,
}

impl Locations {
    pub fn from_env() -> Self {
        let path = env::var_os("PATH").iter().flat_map(env::split_paths).filter(|path| path.is_absolute()).collect();
        let home = absolute_env(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
        let cargo = absolute_env("CARGO_HOME").or_else(|| home.as_ref().map(|home| home.join(".cargo")));
        let mut bins: Vec<_> = home.iter().map(|home| home.join(".local/bin")).chain(cargo.map(|cargo| cargo.join("bin"))).collect();
        #[cfg(unix)]
        bins.extend(["/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from));
        #[cfg(target_os = "linux")]
        bins.extend(["/snap/bin", "/var/lib/snapd/snap/bin"].map(PathBuf::from));
        #[cfg(target_os = "macos")]
        bins.extend(["/opt/homebrew/bin", "/opt/local/bin"].map(PathBuf::from));
        Self {
            path,
            bins,
            #[cfg(windows)]
            msi_roots: absolute_env("LOCALAPPDATA").map(|path| path.join("Programs/ArtCraft")).into_iter()
                .chain(["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"].into_iter()
                    .filter_map(absolute_env).map(|path| path.join("ArtCraft"))).collect(),
            #[cfg(target_os = "macos")]
            applications: home.iter().map(|home| home.join("Applications")).chain([PathBuf::from("/Applications")]).collect(),
        }
    }

    pub fn executable(&self, variable: &str, name: &str) -> Option<PathBuf> {
        if let Some(value) = env::var_os(variable).filter(|value| !value.is_empty()) { return Some(self.resolve_override(value)); }
        self.path.iter().chain(&self.bins).map(|dir| dir.join(binary_name(name))).find(|path| is_executable(path))
    }

    fn resolve_override(&self, value: OsString) -> PathBuf {
        let path = PathBuf::from(value);
        if path.is_absolute() { return path; }
        if path.components().count() == 1 && let Some(name) = path.file_name() {
            let name = if cfg!(windows) && path.extension().is_none() {
                let mut name = name.to_os_string();
                name.push(".exe");
                name
            } else { name.to_os_string() };
            if let Some(found) = self.path.iter().chain(&self.bins).map(|dir| dir.join(&name)).find(|path| path.is_file()) {
                return found;
            }
        }
        // A relative override is intentional. Never canonicalize an installed Snap shim:
        // /snap/bin/filmcraft.cli must keep its name, not turn into /usr/bin/snap.
        std::path::absolute(&path).unwrap_or(path)
    }

    fn candidates(&self, root: &Path, kind: Craft, cli: bool, registered: &[PathBuf]) -> Vec<(PathBuf, Source)> {
        if kind.slug == GIMP.slug { return self.gimp_candidates(cli, registered); }
        let name = binary_name(&if cli { format!("{}-cli", kind.slug) } else { kind.slug.into() });
        let mut found = Vec::new();
        if cfg!(target_os = "linux") && cli {
            let snap = format!("{}.cli", kind.slug);
            for (folders, source) in [(&self.path, Source::Path), (&self.bins, Source::NativeInstall)] {
                for dir in folders {
                    found.push((dir.join(&name), source_for(dir, source)));
                    found.push((dir.join(&snap), source_for(dir, source)));
                }
            }
        } else {
            for (folders, source) in [(&self.path, Source::Path), (&self.bins, Source::NativeInstall)] {
                found.extend(folders.iter().map(|dir| (dir.join(&name), source_for(dir, source))));
            }
        }
        for path in registered {
            found.push((if cli { path.with_file_name(&name) } else { path.clone() }, Source::NativeInstall));
        }
        #[cfg(windows)]
        found.extend(self.msi_roots.iter().map(|dir| (dir.join(kind.name).join(&name), Source::NativeInstall)));
        #[cfg(target_os = "macos")]
        found.extend(self.applications.iter().map(|dir| (dir.join(format!("{}.app/Contents/MacOS", kind.name)).join(&name), Source::NativeInstall)));
        found.push((root.join(".runtime").join(kind.slug).join("bin").join(&name), Source::Workspace));
        found
    }

    fn gimp_candidates(&self, cli: bool, registered: &[PathBuf]) -> Vec<(PathBuf, Source)> {
        let mut names = vec!["gimp", "gimp-3", "gimp-3.2", "gimp-3.0"];
        if cli { names.extend(["gimp-console", "gimp-console-3", "gimp-console-3.2", "gimp-console-3.0"]); }
        let mut found = Vec::new();
        for (folders, source) in [(&self.path, Source::Path), (&self.bins, Source::NativeInstall)] {
            for dir in folders {
                found.extend(names.iter().map(|name| (dir.join(binary_name(name)), source_for(dir, source))));
            }
        }
        for path in registered {
            found.push((path.clone(), Source::NativeInstall));
        }
        #[cfg(windows)]
        for dir in [absolute_env("LOCALAPPDATA").map(|path| path.join("Programs")), absolute_env("ProgramFiles")].into_iter().flatten() {
            found.extend(names.iter().map(|name| (dir.join("GIMP 3/bin").join(binary_name(name)), Source::NativeInstall)));
        }
        #[cfg(target_os = "macos")]
        found.extend(self.applications.iter().map(|dir| (dir.join("GIMP.app/Contents/MacOS/gimp"), Source::NativeInstall)));
        found
    }
}

pub async fn discover(root: &Path, locations: &Locations, kind: Craft) -> InstalledCraft {
    #[cfg(windows)]
    let registered = app_paths(kind);
    #[cfg(not(windows))]
    let registered = [];
    let manual = env::var_os(kind.cli_env).filter(|value| !value.is_empty());
    let candidates = match manual {
        Some(value) => vec![(locations.resolve_override(value), Source::Override)],
        None => locations.candidates(root, kind, true, &registered),
    };
    let (cli, version) = select_cli(kind, candidates).await;
    let desktop = match env::var_os(kind.desktop_env).filter(|value| !value.is_empty()) {
        Some(value) => Some(locations.resolve_override(value)).filter(|path| is_executable(path)),
        None => {
            let sibling = cli.as_ref().filter(|_| version.is_some()).map(|(cli, _)| cli.with_file_name(binary_name(kind.slug)));
            sibling.into_iter().chain(locations.candidates(root, kind, false, &registered).into_iter().map(|(path, _)| path))
                .find(|path| is_executable(path))
        }
    };
    let status = if version.is_some() { Status::Ready }
        else if cli.is_some() { Status::NotRunnable }
        else if flatpak_installed(locations, kind).await { Status::FlatpakOnly }
        else { Status::Missing };
    let mut detail = match status {
        Status::Ready => format!("{} CLI responded to --version; native workflows are checked separately", kind.name),
        Status::Missing => format!("{} CLI not found; install its native command-line tool and reopen CutBot ({} is an optional override)", kind.name, kind.cli_env),
        Status::NotRunnable => format!("{} CLI did not return its version; check the installation, sandbox and {}", kind.name, kind.cli_env),
        Status::FlatpakOnly => format!("Found the {} Flatpak, but no host CLI; install a native CLI or use a trusted host wrapper with explicit file access", kind.name),
    };
    if status != Status::Ready && let Some(url) = kind.cli_download_url {
        detail.push_str(&format!(". Official CLI downloads: {url}"));
    }
    let (path, source) = cli.map_or((None, None), |(path, source)| (Some(path), Some(source)));
    InstalledCraft {
        health: CraftHealth {
            available: status == Status::Ready, status, path, source, version,
            desktop_available: desktop.is_some(), cli_download_url: kind.cli_download_url, detail,
        },
        desktop,
    }
}

async fn select_cli(kind: Craft, candidates: Vec<(PathBuf, Source)>) -> (Option<(PathBuf, Source)>, Option<String>) {
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut seen = HashSet::new();
    let mut first_failed = None;
    for (path, source) in candidates {
        if !seen.insert(path.clone()) || (source != Source::Override && !path.is_file()) { continue; }
        let budget = deadline.saturating_duration_since(Instant::now()).min(Duration::from_secs(2));
        if is_executable(&path) && !budget.is_zero()
            && let Ok(Some(version)) = timeout(budget, probe_version(&path, kind)).await {
            return (Some((path, source)), Some(version));
        }
        first_failed.get_or_insert((path, source));
        if Instant::now() >= deadline { break; }
    }
    (first_failed, None)
}

async fn probe_version(path: &Path, kind: Craft) -> Option<String> {
    let mut command = headless(path);
    if kind.slug == GIMP.slug { command.env("LC_ALL", "C"); }
    let mut child = command.arg("--version").stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut bytes = Vec::new();
    child.stdout.take()?.take(1024).read_to_end(&mut bytes).await.ok()?;
    if bytes.len() == 1024 || !child.wait().await.ok()?.success() { return None; }
    parse_version(kind, std::str::from_utf8(&bytes).ok()?)
}

fn parse_version(kind: Craft, stdout: &str) -> Option<String> {
    let mut words = if kind.slug == GIMP.slug {
        stdout.lines().map(str::trim).find_map(|line| {
            line.strip_prefix("GNU Image Manipulation Program version ").or_else(|| line.strip_prefix("GIMP version "))
        })?.split_ascii_whitespace()
    } else {
        let mut words = stdout.trim().lines().next()?.split_ascii_whitespace();
        if words.next()?.strip_suffix("-cli")? != kind.slug { return None; }
        words
    };
    // Do not return upstream stdout/stderr as diagnostics. Only release-version text
    // makes it into health reports. Trailing build metadata is not required.
    let value = words.next()?;
    let numbers = value.split(['-', '+']).next()?;
    if kind.slug == GIMP.slug && !numbers.starts_with("3.") { return None; }
    if numbers.split('.').count() != 3 || !numbers.split('.').all(|part| !part.is_empty() && part.len() <= 8 && part.bytes().all(|byte| byte.is_ascii_digit())) {
        return None;
    }
    Some(numbers.to_owned())
}

async fn flatpak_installed(locations: &Locations, kind: Craft) -> bool {
    if !cfg!(target_os = "linux") { return false; }
    let Some(program) = locations.path.iter().chain(&locations.bins).map(|dir| dir.join("flatpak")).find(|path| is_executable(path)) else { return false; };
    // This reads the local package inventory only. It grants no sandbox permissions.
    let app_id = if kind.slug == GIMP.slug { "org.gimp.GIMP".into() } else { format!("ai.storyteller.{}", kind.slug) };
    let status = headless(&program).args(["info", &app_id])
        .stdout(Stdio::null()).stderr(Stdio::null()).status();
    matches!(timeout(Duration::from_secs(1), status).await, Ok(Ok(status)) if status.success())
}

fn absolute_env(name: &str) -> Option<PathBuf> { env::var_os(name).map(PathBuf::from).filter(|path| path.is_absolute()) }

fn binary_name(name: &str) -> OsString {
    let mut name = OsString::from(name);
    if cfg!(windows) { name.push(".exe"); }
    name
}

fn source_for(dir: &Path, other: Source) -> Source {
    if cfg!(target_os = "linux") && ["/snap/bin", "/var/lib/snapd/snap/bin"].into_iter().any(|snap| dir == Path::new(snap)) {
        Source::Snap
    } else { other }
}

pub(crate) fn is_executable(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else { return false; };
    if !meta.is_file() { return false; }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 { return false; }
    }
    true
}

#[cfg(windows)]
fn app_paths(kind: Craft) -> Vec<PathBuf> {
    use std::{ffi::OsStr, os::windows::ffi::{OsStrExt, OsStringExt}};
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RegGetValueW, RRF_RT_REG_SZ, RRF_RT_REG_EXPAND_SZ, RRF_SUBKEY_WOW6432KEY, RRF_SUBKEY_WOW6464KEY};

    let key = format!("Software\\Microsoft\\Windows\\CurrentVersion\\App Paths\\{}.exe", kind.slug);
    let key: Vec<_> = OsStr::new(&key).encode_wide().chain([0]).collect();
    let mut paths = Vec::new();
    let mut buffer = vec![0u16; 32_768];
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for view in [0, RRF_SUBKEY_WOW6464KEY, RRF_SUBKEY_WOW6432KEY] {
            let mut len = (buffer.len() * 2) as u32;
            // SAFETY: key is NUL terminated, the null value name requests the default
            // value, and the supplied buffer can hold `len` bytes. No key is opened for writing.
            let result = unsafe { RegGetValueW(hive, key.as_ptr(), std::ptr::null(), RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | view,
                std::ptr::null_mut(), buffer.as_mut_ptr().cast(), &mut len) };
            if result != 0 || len as usize / 2 > buffer.len() { continue; }
            let value = buffer[..(len as usize / 2)].split(|&value| value == 0).next().unwrap_or_default();
            let path = PathBuf::from(OsString::from_wide(value));
            if path.is_absolute() && path.file_name().is_some_and(|name| name.eq_ignore_ascii_case(binary_name(kind.slug).as_os_str())) && !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_cli_identity_and_extracts_only_a_release_version() {
        assert_eq!(parse_version(PHOTO, "photocraft-cli 0.23.1 (45066c482, 2026-11-12)\n"), Some("0.23.1".into()));
        assert!(parse_version(PHOTO, "effectcraft-cli 0.25.1").is_none());
        assert!(parse_version(FILM, "filmcraft-cli unexpected output").is_none());
        assert_eq!(parse_version(GIMP, "AppImage launcher\nGNU Image Manipulation Program version 3.2.8\n"), Some("3.2.8".into()));
        assert!(parse_version(GIMP, "GNU Image Manipulation Program version 2.10.38").is_none());
    }

    #[test]
    fn known_locations_are_added_without_path_and_workspace_is_last() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let user_bin = root.join("user/.local/bin");
        let locations = Locations {
            path: vec![], bins: vec![user_bin.clone()],
            #[cfg(windows)]
            msi_roots: vec![root.join("Programs/ArtCraft")],
            #[cfg(target_os = "macos")]
            applications: vec![root.join("Applications")],
        };
        let app = root.join("custom").join(binary_name("effectcraft"));
        let cli = binary_name("effectcraft-cli");
        let found = locations.candidates(root, EFFECT, true, std::slice::from_ref(&app));
        assert_eq!(found[0], (user_bin.join(&cli), Source::NativeInstall));
        assert!(found.contains(&(app.with_file_name(&cli), Source::NativeInstall)));
        assert_eq!(found.last(), Some(&(root.join(".runtime/effectcraft/bin").join(&cli), Source::Workspace)));
        #[cfg(windows)]
        assert!(found.contains(&(root.join("Programs/ArtCraft/EffectCraft").join(&cli), Source::NativeInstall)));
        #[cfg(target_os = "macos")]
        assert!(locations.candidates(root, EFFECT, false, &[]).contains(&(root.join("Applications/EffectCraft.app/Contents/MacOS/effectcraft"), Source::NativeInstall)));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn skips_nonworking_automatic_candidate_but_reports_failed_override() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("wrong-program");
        let target = directory.path().join("snap");
        let alias = directory.path().join("filmcraft.cli");
        for (path, script) in [(&first, "#!/bin/sh\necho unknown; exit 1"), (&target, "#!/bin/sh\ncase \"$0\" in *.cli) echo 'filmcraft-cli 0.20.1';; esac")] {
            std::fs::write(path, script).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        symlink(&target, &alias).unwrap();
        let (path, version) = select_cli(FILM, vec![(first.clone(), Source::Path), (alias.clone(), Source::Snap)]).await;
        assert_eq!(path, Some((alias, Source::Snap)));
        assert_eq!(version.as_deref(), Some("0.20.1"));
        assert_eq!(select_cli(FILM, vec![(first.clone(), Source::Override)]).await, (Some((first, Source::Override)), None));
    }
}
