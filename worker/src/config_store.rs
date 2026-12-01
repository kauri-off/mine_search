use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, anyhow};
use proto::worker::{DiscoveryFilter, ServerFilter, WorkerConfig};
use toml_edit::{DocumentMut, Item, Table, table, value};
use tracing::{info, warn};

// EBUSY (single-file bind mount), EXDEV, EROFS, EACCES, EPERM
const IN_PLACE_FALLBACK_ERRNOS: [i32; 5] = [16, 18, 30, 13, 1];

pub fn persist_config(path: &Path, c: &WorkerConfig) -> bool {
    let result = edit_worker_table(path, |worker| apply_config(worker, c));
    let saved = result.is_ok();
    report("config", path, result);
    saved
}

pub fn persist_id(path: &Path, id: &str) {
    report(
        "worker id",
        path,
        edit_worker_table(path, |worker| {
            worker["id"] = value(id);
        }),
    );
}

pub fn persist_name(path: &Path, name: Option<&str>) {
    report(
        "name",
        path,
        edit_worker_table(path, |worker| match name {
            Some(n) => worker["name"] = value(n),
            None => {
                worker.remove("name");
            }
        }),
    );
}

fn report(what: &str, path: &Path, result: anyhow::Result<()>) {
    match result {
        Ok(()) => info!("persisted {what} to {}", path.display()),
        Err(e) => warn!("could not persist {what} to {}: {e:#}", path.display()),
    }
}

// A failed read must abort: rewriting from an empty document would erase the token.
fn edit_worker_table(path: &Path, apply: impl FnOnce(&mut Table)) -> anyhow::Result<()> {
    let existing = fs::read_to_string(path).context("reading config")?;
    let mut doc = existing.parse::<DocumentMut>().context("parsing config")?;
    let worker = doc
        .entry("worker")
        .or_insert(table())
        .as_table_mut()
        .ok_or_else(|| anyhow!("[worker] is not a standard table"))?;
    apply(worker);
    write_atomic(path, doc.to_string().as_bytes()).context("writing config")
}

fn apply_config(worker: &mut Table, c: &WorkerConfig) {
    worker["threads"] = value(c.threads as i64);
    worker["search_module"] = value(c.search_module);
    worker["update_module"] = value(c.update_module);
    worker["update_with_connection"] = value(c.update_with_connection);
    worker["update_interval_secs"] = value(c.update_interval_secs as i64);
    worker["update_concurrency"] = value(c.update_concurrency as i64);
    worker["update_filter"] = Item::Table(filter_table(c.update_filter.as_ref()));
    worker["search_filter"] = Item::Table(discovery_table(c.search_filter.as_ref()));
}

fn filter_table(f: Option<&ServerFilter>) -> Table {
    let mut t = Table::new();
    let Some(f) = f else {
        return t;
    };
    let bools = [
        ("online", f.online),
        ("licensed", f.licensed),
        ("checked", f.checked),
        ("crashed", f.crashed),
        ("requires_mods", f.requires_mods),
        ("has_players", f.has_players),
        ("has_none_players", f.has_none_players),
    ];
    for (key, v) in bools {
        if let Some(v) = v {
            t[key] = value(v);
        }
    }
    for (key, v) in [("join_status", &f.join_status), ("query", &f.query)] {
        if let Some(v) = v {
            t[key] = value(v.as_str());
        }
    }
    t
}

fn discovery_table(f: Option<&DiscoveryFilter>) -> Table {
    let mut t = Table::new();
    let Some(f) = f else {
        return t;
    };
    let bools = [
        ("licensed", f.licensed),
        ("requires_mods", f.requires_mods),
        ("has_players", f.has_players),
    ];
    for (key, v) in bools {
        if let Some(v) = v {
            t[key] = value(v);
        }
    }
    t
}

pub fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    match replace_via_rename(&target, contents) {
        Ok(()) => Ok(()),
        Err(e)
            if e.raw_os_error()
                .is_some_and(|c| IN_PLACE_FALLBACK_ERRNOS.contains(&c)) =>
        {
            warn!(
                "atomic replace of {} unavailable ({e}); writing in place",
                target.display()
            );
            write_in_place(&target, contents)
        }
        Err(e) => Err(e),
    }
}

fn replace_via_rename(target: &Path, contents: &[u8]) -> io::Result<()> {
    let tmp = temp_path(target);
    let result = write_temp_then_rename(target, &tmp, contents);
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn write_temp_then_rename(target: &Path, tmp: &Path, contents: &[u8]) -> io::Result<()> {
    // Starts private so the token is never briefly world-readable.
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(tmp)?;
    if let Ok(meta) = fs::metadata(target) {
        file.set_permissions(meta.permissions())?;
    }
    file.write_all(contents)?;
    file.sync_all()?;
    drop(file);
    fs::rename(tmp, target)?;
    if let Some(Ok(dir)) = target
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .map(File::open)
    {
        let _ = dir.sync_all();
    }
    Ok(())
}

fn write_in_place(target: &Path, contents: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).open(target)?;
    file.write_all(contents)?;
    file.set_len(contents.len() as u64)?;
    file.sync_all()
}

fn temp_path(target: &Path) -> PathBuf {
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config".into());
    target.with_file_name(format!(".{name}.{}.tmp", uuid::Uuid::new_v4()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    struct TempDir(PathBuf);

    impl TempDir {
        fn with_config(contents: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("cfg-test-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("worker.toml"), contents).unwrap();
            Self(dir)
        }

        fn path(&self) -> PathBuf {
            self.0.join("worker.toml")
        }

        fn read(&self) -> String {
            fs::read_to_string(self.path()).unwrap()
        }

        fn entries(&self) -> usize {
            fs::read_dir(&self.0).unwrap().count()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const BASE: &str = "# keep me\n[worker]\nbackend_url = \"http://b\"\ntoken = \"secret\"\n";

    fn tuned() -> WorkerConfig {
        WorkerConfig {
            threads: 7,
            search_module: true,
            update_interval_secs: 90,
            update_filter: Some(ServerFilter {
                licensed: Some(true),
                query: Some("hub".into()),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn persist_config_keeps_comments_and_credentials() {
        let dir = TempDir::with_config(BASE);
        persist_config(&dir.path(), &tuned());
        let out = dir.read();
        assert!(out.contains("# keep me"));
        assert!(out.contains("token = \"secret\""));
        let cfg: crate::config::Config = toml::from_str(&out).unwrap();
        let worker = cfg.worker.unwrap();
        assert_eq!(worker.threads, 7);
        assert_eq!(worker.update_filter.licensed, Some(true));
        assert_eq!(worker.update_filter.query.as_deref(), Some("hub"));
    }

    #[test]
    fn exclusion_settings_survive_a_retune() {
        let dir = TempDir::with_config(&format!("{BASE}exclude = [\"1.2.3.0/24\"]\n"));
        persist_config(&dir.path(), &tuned());
        assert!(dir.read().contains("exclude = [\"1.2.3.0/24\"]"));
    }

    #[test]
    fn clearing_a_filter_removes_its_keys() {
        let dir = TempDir::with_config(BASE);
        persist_config(&dir.path(), &tuned());
        persist_config(&dir.path(), &WorkerConfig::default());
        assert!(!dir.read().contains("licensed"));
    }

    #[test]
    fn name_can_be_set_and_cleared() {
        let dir = TempDir::with_config(BASE);
        persist_name(&dir.path(), Some("Alpha"));
        assert!(dir.read().contains("name = \"Alpha\""));
        persist_name(&dir.path(), None);
        assert!(!dir.read().contains("Alpha"));
    }

    #[test]
    fn missing_file_is_not_recreated_without_credentials() {
        let dir = TempDir::with_config(BASE);
        fs::remove_file(dir.path()).unwrap();
        persist_config(&dir.path(), &tuned());
        assert!(!dir.path().exists());
    }

    #[test]
    fn unparsable_file_is_left_untouched() {
        let dir = TempDir::with_config("not [valid toml");
        persist_id(&dir.path(), "abc");
        assert_eq!(dir.read(), "not [valid toml");
    }

    #[test]
    fn inline_worker_table_is_refused_without_panicking() {
        let original = "worker = { token = \"secret\" }\n";
        let dir = TempDir::with_config(original);
        persist_config(&dir.path(), &tuned());
        assert_eq!(dir.read(), original);
    }

    #[test]
    fn atomic_write_preserves_mode_and_leaves_no_temp_files() {
        let dir = TempDir::with_config(BASE);
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o640)).unwrap();
        write_atomic(&dir.path(), b"new").unwrap();
        assert_eq!(dir.read(), "new");
        let mode = fs::metadata(dir.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o640);
        assert_eq!(dir.entries(), 1);
    }

    #[test]
    fn atomic_write_replaces_the_symlink_target() {
        let dir = TempDir::with_config(BASE);
        let link = dir.0.join("link.toml");
        std::os::unix::fs::symlink(dir.path(), &link).unwrap();
        write_atomic(&link, b"via link").unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(dir.read(), "via link");
    }

    #[test]
    fn in_place_write_shrinks_the_file() {
        let dir = TempDir::with_config("a much longer original body");
        write_in_place(&dir.path(), b"short").unwrap();
        assert_eq!(dir.read(), "short");
    }
}
