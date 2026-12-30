use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use thiserror::Error;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Error)]
pub enum PathError {
    #[error("unsafe live user path rejected in isolated/test context: {0}")]
    LivePathRejected(PathBuf),
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoraVoicePaths {
    pub home_dir: PathBuf,
    pub personal_context_dir: PathBuf,
}

pub fn real_user_home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").map(PathBuf::from)
    }
}

fn canonical_or_normalized(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| {
        if let Some(parent) = p.parent() {
            if let Ok(cp) = fs::canonicalize(parent) {
                if let Some(name) = p.file_name() {
                    return cp.join(name);
                }
            }
        }
        p.to_path_buf()
    })
}

fn is_real_live_dir(candidate: &Path, folder_name: &str) -> bool {
    let Some(home) = real_user_home_dir() else {
        return false;
    };
    let live = canonical_or_normalized(&home.join(folder_name));
    let cand = canonical_or_normalized(candidate);
    cand == live || cand.starts_with(&live)
}

impl DoraVoicePaths {
    /// Creates paths rooted inside an isolated temporary or test directory.
    /// In debug/test builds, asserts the paths never resolve to `~/.doravoice` or `~/.personal-context`.
    pub fn for_isolated_dir(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref();
        let paths = Self {
            home_dir: root.join("doravoice"),
            personal_context_dir: root.join("personal-context"),
        };
        #[cfg(any(test, debug_assertions))]
        if let Err(err) = paths.assert_not_live_home() {
            panic!("{err}");
        }
        paths
    }

    /// Creates paths with explicit `home_dir` and `personal_context_dir`.
    pub fn new(home_dir: impl AsRef<Path>, personal_context_dir: impl AsRef<Path>) -> Self {
        Self {
            home_dir: home_dir.as_ref().to_path_buf(),
            personal_context_dir: personal_context_dir.as_ref().to_path_buf(),
        }
    }

    /// Resolves `DORAVOICE_HOME` and `PERSONAL_CONTEXT_DIR` (falling back to `~/.doravoice` and `~/.personal-context`).
    /// Under `#[cfg(test)]`, rejects resolving to the real user `~/.doravoice` or `~/.personal-context`.
    pub fn from_env() -> Result<Self, PathError> {
        let home = real_user_home_dir().unwrap_or_else(|| PathBuf::from("."));
        let doravoice_home = std::env::var("DORAVOICE_HOME")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".doravoice"));
        let personal_context = std::env::var("PERSONAL_CONTEXT_DIR")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".personal-context"));

        let paths = Self {
            home_dir: doravoice_home,
            personal_context_dir: personal_context,
        };
        #[cfg(test)]
        paths.assert_not_live_home()?;
        Ok(paths)
    }

    /// Guard verifying neither directory resolves to real `~/.doravoice` or `~/.personal-context`.
    pub fn assert_not_live_home(&self) -> Result<(), PathError> {
        if is_real_live_dir(&self.home_dir, ".doravoice") {
            return Err(PathError::LivePathRejected(self.home_dir.clone()));
        }
        if is_real_live_dir(&self.personal_context_dir, ".personal-context") {
            return Err(PathError::LivePathRejected(
                self.personal_context_dir.clone(),
            ));
        }
        Ok(())
    }

    pub fn ensure_layout(&self) -> Result<(), PathError> {
        ensure_private_dir(&self.home_dir).map_err(|source| PathError::Io {
            path: self.home_dir.clone(),
            source,
        })?;
        for sub in ["utterances", "hot-audio", "handoff"] {
            let p = self.home_dir.join(sub);
            ensure_private_dir(&p).map_err(|source| PathError::Io { path: p, source })?;
        }
        ensure_private_dir(&self.personal_context_dir).map_err(|source| PathError::Io {
            path: self.personal_context_dir.clone(),
            source,
        })?;
        Ok(())
    }

    pub fn index_sqlite_path(&self) -> PathBuf {
        self.home_dir.join("index.sqlite")
    }

    pub fn meta_lock_path(&self) -> PathBuf {
        self.home_dir.join(".meta.lock")
    }

    pub fn config_path(&self) -> PathBuf {
        self.home_dir.join("config.json")
    }

    pub fn memory_path(&self) -> PathBuf {
        self.home_dir.join("memory.md")
    }

    pub fn stats_path(&self) -> PathBuf {
        self.home_dir.join("stats.json")
    }

    pub fn lexicon_path(&self) -> PathBuf {
        self.home_dir.join("lexicon.json")
    }

    pub fn handoff_latest_path(&self) -> PathBuf {
        self.home_dir.join("handoff").join("latest.json")
    }

    pub fn utterances_dir(&self) -> PathBuf {
        self.home_dir.join("utterances")
    }

    pub fn utterances_jsonl_path(&self, date_utc: &str) -> PathBuf {
        let year = date_utc.get(0..4).unwrap_or("1970");
        let month = date_utc.get(5..7).unwrap_or("01");
        self.home_dir
            .join("utterances")
            .join(year)
            .join(month)
            .join(format!("{date_utc}.jsonl"))
    }

    pub fn hot_audio_dir(&self) -> PathBuf {
        self.home_dir.join("hot-audio")
    }

    pub fn hot_audio_rel_path(date_utc: &str, id: &str) -> String {
        format!("hot-audio/{date_utc}/{id}.opus")
    }

    pub fn hot_audio_path(&self, date_utc: &str, id: &str) -> PathBuf {
        self.home_dir
            .join("hot-audio")
            .join(date_utc)
            .join(format!("{id}.opus"))
    }

    pub fn hot_audio_upgraded_rel_path(date_utc: &str, id: &str) -> String {
        format!("hot-audio/{date_utc}/{id}_hq.opus")
    }

    pub fn hot_audio_upgraded_path(&self, date_utc: &str, id: &str) -> PathBuf {
        self.home_dir
            .join("hot-audio")
            .join(date_utc)
            .join(format!("{id}_hq.opus"))
    }

    pub fn is_safe_id_component(raw: &str) -> bool {
        !raw.is_empty()
            && raw.len() <= 128
            && raw
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    }

    pub fn events_jsonl_path(&self) -> PathBuf {
        self.personal_context_dir.join("events.jsonl")
    }

    pub fn audit_jsonl_path(&self) -> PathBuf {
        self.personal_context_dir.join("audit.jsonl")
    }
}

pub fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub fn set_private_file_permissions(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if path.exists() {
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

pub fn write_atomic_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    ensure_private_dir(dir)?;

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = dir.join(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));

    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let write_res = (|| -> io::Result<()> {
        let mut f = opts.open(&tmp_path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = f.set_permissions(fs::Permissions::from_mode(0o600));
        }
        f.write_all(data)?;
        f.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

pub fn append_atomic_line(path: &Path, line: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        ensure_private_dir(dir)?;
    }

    let payload = if line.ends_with('\n') {
        line.to_string()
    } else {
        format!("{line}\n")
    };

    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let mut f = opts.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = f.set_permissions(fs::Permissions::from_mode(0o600));
    }
    f.write_all(payload.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolated_paths_create_0700_dirs_and_0600_files() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DoraVoicePaths::for_isolated_dir(tmp.path());
        paths.assert_not_live_home().unwrap();
        paths.ensure_layout().unwrap();

        let cfg_path = paths.config_path();
        write_atomic_private(&cfg_path, b"{\"ok\":true}\n").unwrap();
        assert_eq!(fs::read_to_string(&cfg_path).unwrap(), "{\"ok\":true}\n");

        let evt_path = paths.events_jsonl_path();
        append_atomic_line(&evt_path, "{\"id\":\"evt_1\"}").unwrap();
        append_atomic_line(&evt_path, "{\"id\":\"evt_2\"}\n").unwrap();
        assert_eq!(
            fs::read_to_string(&evt_path).unwrap(),
            "{\"id\":\"evt_1\"}\n{\"id\":\"evt_2\"}\n"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = fs::metadata(&paths.home_dir).unwrap().permissions().mode() & 0o777;
            let file_mode = fs::metadata(&cfg_path).unwrap().permissions().mode() & 0o777;
            let evt_mode = fs::metadata(&evt_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
            assert_eq!(evt_mode, 0o600);
        }
    }

    #[test]
    fn hot_audio_and_utterances_paths_match_legacy_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DoraVoicePaths::for_isolated_dir(tmp.path());
        assert_eq!(
            DoraVoicePaths::hot_audio_rel_path("2026-12-29", "utt_abc123def456"),
            "hot-audio/2026-12-29/utt_abc123def456.opus"
        );
        assert!(paths
            .utterances_jsonl_path("2026-12-29")
            .ends_with("utterances/2026/12/2026-12-29.jsonl"));
    }

    #[test]
    fn live_home_guard_rejects_real_home_subpaths() {
        if let Some(real) = real_user_home_dir() {
            let live = DoraVoicePaths::new(real.join(".doravoice"), real.join(".personal-context"));
            assert!(matches!(
                live.assert_not_live_home(),
                Err(PathError::LivePathRejected(_))
            ));
        }
    }
}
