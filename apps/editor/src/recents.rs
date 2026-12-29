use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use mttx_client::definitions::Os;
use serde::{Deserialize, Serialize};

const CAP: usize = 20;
const FILE: &str = "recents.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecentKind {
    Folder,
    File,
}

impl RecentKind {
    pub fn of_dir(is_dir: bool) -> Self {
        if is_dir { Self::Folder } else { Self::File }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recent {
    pub path: PathBuf,
    pub kind: RecentKind,
    pub opened: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Recents(Vec<Recent>);

impl Recents {
    pub fn items(&self) -> &[Recent] {
        &self.0
    }

    pub fn touch(self, path: PathBuf, kind: RecentKind, now: u64) -> Self {
        let mut items: Vec<Recent> = self
            .0
            .into_iter()
            .filter(|recent| recent.path != path)
            .collect();
        items.insert(
            0,
            Recent {
                path,
                kind,
                opened: now,
            },
        );
        items.truncate(CAP);
        Self(items)
    }

    pub fn remove(self, path: &Path) -> Self {
        Self(
            self.0
                .into_iter()
                .filter(|recent| recent.path != path)
                .collect(),
        )
    }

    pub fn prune(self, exists: impl Fn(&Path) -> bool) -> Self {
        Self(
            self.0
                .into_iter()
                .filter(|recent| exists(&recent.path))
                .collect(),
        )
    }
}

pub fn ago(now: u64, then: u64) -> String {
    let secs = now.saturating_sub(then);
    match secs {
        0..60 => "Just now".to_owned(),
        60..3_600 => count(secs / 60, "minute"),
        3_600..86_400 => count(secs / 3_600, "hour"),
        86_400..172_800 => "Yesterday".to_owned(),
        _ => count(secs / 86_400, "day"),
    }
}

fn count(n: u64, unit: &str) -> String {
    match n {
        1 => format!("1 {unit} ago"),
        _ => format!("{n} {unit}s ago"),
    }
}

pub fn name_of(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

pub fn display_parent(path: &Path, home: Option<&Path>) -> String {
    tilde(path.parent().unwrap_or(path), home)
}

pub fn tilde(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => Path::new("~").join(rest).display().to_string(),
        None => path.display().to_string(),
    }
}

pub fn state_file_in(os: Os, env: impl Fn(&str) -> Option<String>) -> Result<PathBuf, String> {
    if let Some(xdg) = env("XDG_STATE_HOME") {
        return Ok(PathBuf::from(xdg).join("mattrax").join("editor").join(FILE));
    }
    let required = |name: &str| {
        env(name).ok_or_else(|| format!("{name} is not set; cannot locate the editor's state"))
    };
    let base = match os {
        Os::MacOs => PathBuf::from(required("HOME")?)
            .join("Library")
            .join("Application Support")
            .join("Mattrax"),
        Os::Windows => PathBuf::from(required("APPDATA")?).join("Mattrax"),
        Os::Other => PathBuf::from(required("HOME")?)
            .join(".local")
            .join("state")
            .join("mattrax"),
    };
    Ok(base.join("editor").join(FILE))
}

fn process_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

pub fn state_file() -> Result<PathBuf, String> {
    state_file_in(Os::current(), process_env)
}

pub fn home_dir() -> Option<PathBuf> {
    process_env("HOME")
        .or_else(|| process_env("USERPROFILE"))
        .map(PathBuf::from)
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

pub fn load(path: &Path) -> Recents {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save(path: &Path, recents: &Recents) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let bytes = serde_json::to_vec_pretty(recents).map_err(io::Error::other)?;
    let temp = path.with_extension("json.tmp");
    fs::write(&temp, bytes)?;
    fs::rename(&temp, path)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn fill(paths: &[String]) -> Recents {
        paths.iter().fold(Recents::default(), |recents, path| {
            recents.touch(PathBuf::from(path), RecentKind::File, 0)
        })
    }

    #[tear_pbt::test]
    fn touching_puts_a_path_first_once_and_keeps_the_list_capped(paths: Vec<String>, last: String) {
        let touched = fill(&paths).touch(PathBuf::from(&last), RecentKind::Folder, 1);
        let items = touched.items();
        assert_eq!(items[0].path, PathBuf::from(&last));
        assert!(items.len() <= CAP);
        let unique: BTreeSet<&PathBuf> = items.iter().map(|recent| &recent.path).collect();
        assert_eq!(unique.len(), items.len());
    }

    #[tear_pbt::test]
    fn pruning_keeps_exactly_the_existing_paths_in_their_order(paths: Vec<String>) {
        let exists = |path: &Path| path.as_os_str().len().is_multiple_of(2);
        let recents = fill(&paths);
        let want: Vec<PathBuf> = recents
            .items()
            .iter()
            .map(|recent| recent.path.clone())
            .filter(|path| exists(path))
            .collect();
        let got: Vec<PathBuf> = recents
            .prune(exists)
            .items()
            .iter()
            .map(|recent| recent.path.clone())
            .collect();
        assert_eq!(got, want);
    }

    #[tear_pbt::test]
    fn the_state_file_reads_back_what_was_written(paths: Vec<String>) {
        let recents = fill(&paths);
        let json = serde_json::to_vec(&recents).unwrap();
        let back: Recents = serde_json::from_slice(&json).unwrap();
        assert_eq!(back, recents);
    }

    #[tear_pbt::test]
    fn a_path_under_home_is_shown_with_a_tilde(segments: Vec<String>) {
        let rest: PathBuf = segments
            .iter()
            .map(|segment| {
                segment
                    .chars()
                    .filter(char::is_ascii_alphanumeric)
                    .collect::<String>()
            })
            .filter(|segment| !segment.is_empty())
            .collect();
        if rest.as_os_str().is_empty() {
            return;
        }
        let home = Path::new("/home/someone");
        assert_eq!(
            tilde(&home.join(&rest), Some(home)),
            Path::new("~").join(&rest).display().to_string()
        );
    }

    #[tear_pbt::test]
    fn a_timestamp_ahead_of_now_reads_as_just_now(now: u64, ahead: u64) {
        assert_eq!(ago(now, now.saturating_add(ahead)), "Just now");
    }

    #[tear_pbt::test]
    fn the_state_file_honours_xdg_state_home_on_every_os(os: u8, xdg: String) {
        let os = match os % 3 {
            0 => Os::MacOs,
            1 => Os::Windows,
            _ => Os::Other,
        };
        let expected = PathBuf::from(&xdg)
            .join("mattrax")
            .join("editor")
            .join(FILE);
        assert_eq!(
            state_file_in(os, |name| (name == "XDG_STATE_HOME").then(|| xdg.clone())),
            Ok(expected)
        );
    }
}
