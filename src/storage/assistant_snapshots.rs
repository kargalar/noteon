use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};

use crate::config::DATABASE_FILE;
use crate::error::{Error, Result};

use super::{Repository, rebase_attachments, referenced_attachment_files};

impl Repository {
    pub(crate) fn backup_assistant_snapshot(&self, path: &Path, data: &Path) -> Result<()> {
        let result = (|| {
            self.backup(path)?;
            let attachments = data.join("attachments");
            if attachments.is_dir() {
                let root = attachments.canonicalize()?;
                let snapshot = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
                for source in referenced_attachment_files(&snapshot, &attachments)? {
                    if let Ok(relative) = source.strip_prefix(&root) {
                        let destination = path.with_extension("media").join(relative);
                        link_or_copy(&source, &destination)?;
                    }
                }
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(path);
            let _ = fs::remove_dir_all(path.with_extension("media"));
        }
        result
    }

    pub(crate) fn restore_assistant_snapshot(&mut self, path: &Path) -> Result<PathBuf> {
        let data = path
            .parent()
            .and_then(Path::parent)
            .ok_or(Error::DataDirectory)?;
        {
            let snapshot = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let intact: String =
                snapshot.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
            if intact != "ok" {
                return Err(Error::Invalid(
                    "The assistant restore point is damaged.".into(),
                ));
            }
            snapshot.query_row("SELECT count(*) FROM pages", [], |row| row.get::<_, i64>(0))?;
        }

        let recovery_directory = data.join("recovery");
        fs::create_dir_all(&recovery_directory)?;
        let key = hex::encode(crate::sync::random::<8>()?);
        let recovery = recovery_directory.join(format!("before-assistant-undo-{key}.sqlite"));
        self.backup_assistant_snapshot(&recovery, data)?;
        let media = path.with_extension("media");
        if media.is_dir() {
            restore_missing_files(&media, &data.join("attachments"))?;
        }
        let result = self
            .restore_from(path)
            .and_then(|()| rebase_attachments(&self.connection, &data.join(DATABASE_FILE)));
        if let Err(error) = result {
            if let Err(recovery_error) = self.restore_from(&recovery) {
                return Err(Error::Invalid(format!(
                    "{error}. Automatic recovery failed ({recovery_error}). Recovery copy: {}",
                    recovery.display()
                )));
            }
            return Err(error);
        }
        Ok(recovery)
    }
}

fn link_or_copy(source: &Path, destination: &Path) -> Result<()> {
    fs::create_dir_all(destination.parent().ok_or(Error::DataDirectory)?)?;
    if fs::hard_link(source, destination).is_err() {
        fs::copy(source, destination)?;
    }
    Ok(())
}

fn restore_missing_files(source: &Path, destination: &Path) -> Result<()> {
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let target = destination.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            restore_missing_files(&entry.path(), &target)?;
        } else if kind.is_file() && !target.try_exists()? {
            link_or_copy(&entry.path(), &target)?;
        }
    }
    Ok(())
}
