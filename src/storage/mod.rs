mod assistant_snapshots;
mod blocks;
mod databases;
mod files;
mod page_comments;
mod page_properties;
mod pages;
mod schema;
mod search;
pub(crate) mod sync_data;
mod transfers;

use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{fs::File, io::Read};

use rusqlite::Connection;

use crate::config::{SettingKey, UNTITLED};
use crate::domain::model::{PageId, SaveBatch};
use crate::error::{Error, Result};

pub(crate) fn sql_index(value: usize) -> Result<i64> {
    i64::try_from(value)
        .map_err(|_| Error::Invalid("The row index exceeds the supported limit.".into()))
}

pub(crate) fn read_usize(row: &rusqlite::Row<'_>, column: usize) -> rusqlite::Result<usize> {
    let value: i64 = row.get(column)?;
    usize::try_from(value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Integer,
            Box::new(error),
        )
    })
}

fn attachment_component(title: &str, id: PageId) -> String {
    let title = title.trim();
    let title = if title.is_empty() { UNTITLED } else { title };
    let mut safe = String::new();
    for character in title.chars().take(48) {
        if character.is_alphanumeric() || matches!(character, ' ' | '-' | '_') {
            safe.push(character);
        } else {
            safe.push('_');
        }
    }
    let safe = safe.trim_matches([' ', '.', '_']);
    let safe = if safe.is_empty() { UNTITLED } else { safe };
    format!("{safe}-{id}")
}

fn remove_empty_attachment_directories(directory: &Path, attachments: &Path) {
    let mut current = directory;
    while current != attachments && current.starts_with(attachments) {
        let is_empty = std::fs::read_dir(current)
            .ok()
            .and_then(|mut entries| entries.next())
            .is_none();
        if !is_empty || std::fs::remove_dir(current).is_err() {
            break;
        }
        let Some(parent) = current.parent() else {
            break;
        };
        current = parent;
    }
}

fn attachment_files_match(first: &Path, second: &Path) -> Result<bool> {
    if std::fs::metadata(first)?.len() != std::fs::metadata(second)?.len() {
        return Ok(false);
    }
    let mut first = File::open(first)?;
    let mut second = File::open(second)?;
    let mut first_buffer = [0; 8192];
    let mut second_buffer = [0; 8192];
    loop {
        let first_read = first.read(&mut first_buffer)?;
        let second_read = second.read(&mut second_buffer)?;
        if first_read != second_read || first_buffer[..first_read] != second_buffer[..second_read] {
            return Ok(false);
        }
        if first_read == 0 {
            return Ok(true);
        }
    }
}

fn attachment_relative_path(path: &Path) -> Option<PathBuf> {
    path.ancestors().find_map(|ancestor| {
        (ancestor.file_name()?.to_str()? == "attachments")
            .then(|| path.strip_prefix(ancestor).ok().map(Path::to_path_buf))
            .flatten()
    })
}

fn linked_attachment(content: &str) -> Option<(&str, &str, PathBuf)> {
    let (prefix, path) = content.rsplit_once(" — ")?;
    let path = path.trim();
    let relative = attachment_relative_path(Path::new(path))?;
    Some((prefix, path, relative))
}

fn referenced_attachment_files(
    connection: &Connection,
    attachments: &Path,
) -> Result<std::collections::HashSet<PathBuf>> {
    let mut referenced = std::collections::HashSet::new();
    for query in [
        "SELECT cover_image FROM pages WHERE cover_image IS NOT NULL",
        "SELECT content FROM blocks WHERE kind IN ('image','video')",
    ] {
        let mut statement = connection.prepare(query)?;
        for row in statement.query_map([], |row| row.get::<_, String>(0))? {
            let value = row?;
            if Path::new(&value).starts_with(attachments)
                && let Ok(path) = std::fs::canonicalize(value)
            {
                referenced.insert(path);
            }
        }
    }
    let mut statement = connection.prepare("SELECT content FROM blocks WHERE kind='text'")?;
    for row in statement.query_map([], |row| row.get::<_, String>(0))? {
        if let Some((_, path, _)) = linked_attachment(&row?)
            && Path::new(path).starts_with(attachments)
            && let Ok(path) = std::fs::canonicalize(path)
        {
            referenced.insert(path);
        }
    }
    Ok(referenced)
}

fn read_internal_setting(connection: &Connection, key: &str) -> Option<String> {
    connection
        .query_row("SELECT value FROM settings WHERE key=?1", [key], |row| {
            row.get(0)
        })
        .ok()
}

fn write_internal_setting(connection: &Connection, key: &str, value: &str) {
    let _ = connection.execute(
        "INSERT OR REPLACE INTO settings(key,value) VALUES(?1,?2)",
        rusqlite::params![key, value],
    );
}

// Attachment paths in older workspaces are absolute. Refresh them whenever the
// workspace moves, but leave unrelated external paths untouched.
fn rebase_attachments(connection: &Connection, database: &Path) -> Result<()> {
    let Some(directory) = database.parent() else {
        return Ok(());
    };
    let attachments = directory.join("attachments");
    if !attachments.is_dir() {
        return Ok(());
    }
    for (query, update) in [
        (
            "SELECT id, cover_image FROM pages WHERE cover_image IS NOT NULL",
            "UPDATE pages SET cover_image=?1 WHERE id=?2",
        ),
        (
            "SELECT id, content FROM blocks WHERE kind IN ('image', 'video')",
            "UPDATE blocks SET content=?1 WHERE id=?2",
        ),
    ] {
        let mut statement = connection.prepare(query)?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (id, value) = row?;
            let old = Path::new(&value);
            let relative = attachment_relative_path(old);
            if let Some(relative) = relative {
                let new = attachments.join(relative);
                if new != old && new.is_file() {
                    connection.execute(update, rusqlite::params![new.to_string_lossy(), id])?;
                }
            }
        }
    }
    let mut statement = connection.prepare(
        "SELECT id,content FROM blocks WHERE kind='text' AND content LIKE '% — %attachments%'",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (id, content) = row?;
        let Some((prefix, old_value, relative)) = linked_attachment(&content) else {
            continue;
        };
        let new = attachments.join(relative);
        if new.to_string_lossy() != old_value && new.is_file() {
            connection.execute(
                "UPDATE blocks SET content=?1 WHERE id=?2",
                rusqlite::params![format!("{prefix} — {}", new.to_string_lossy()), id],
            )?;
        }
    }
    Ok(())
}

pub struct Repository {
    pub(crate) connection: Connection,
}

impl Repository {
    pub fn open(path: &Path) -> Result<Self> {
        let repository = Self::open_fast(path)?;
        repository.run_startup_maintenance(path)?;
        Ok(repository)
    }

    pub fn open_fast(path: &Path) -> Result<Self> {
        #[cfg(target_os = "android")]
        let t0 = std::time::Instant::now();
        if let Some(parent) = path.parent().filter(|path| !path.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON; PRAGMA cache_size=-8192;")?;
        #[cfg(target_os = "android")]
        let t_conn = t0.elapsed().as_millis();
        #[cfg(target_os = "android")]
        let t1 = std::time::Instant::now();
        schema::migrate(&connection)?;
        #[cfg(target_os = "android")]
        let t_schema = t1.elapsed().as_millis();
        #[cfg(target_os = "android")]
        let t2 = std::time::Instant::now();
        sync_data::initialize(&connection)?;
        #[cfg(target_os = "android")]
        log::info!(
            "[noteon-perf] open_fast conn={t_conn}ms schema={t_schema}ms sync_init={}ms",
            t2.elapsed().as_millis()
        );
        Ok(Self { connection })
    }

    pub fn run_startup_maintenance(&self, path: &Path) -> Result<()> {
        let data_directory = path.parent().unwrap_or_else(|| Path::new("."));
        let attachments = data_directory.join("attachments");
        let attachments_key = attachments.to_string_lossy();
        #[cfg(target_os = "android")]
        let t0 = std::time::Instant::now();
        if read_internal_setting(&self.connection, "last_attachments_dir").as_deref()
            != Some(attachments_key.as_ref())
        {
            rebase_attachments(&self.connection, path)?;
            if attachments.is_dir() {
                write_internal_setting(
                    &self.connection,
                    "last_attachments_dir",
                    attachments_key.as_ref(),
                );
            }
        }
        #[cfg(target_os = "android")]
        let t_rebase = t0.elapsed().as_millis();
        #[cfg(target_os = "android")]
        let t1 = std::time::Instant::now();
        migrate_legacy_sync_attachments(&self.connection, data_directory)?;
        #[cfg(target_os = "android")]
        let t_legacy = t1.elapsed().as_millis();
        #[cfg(target_os = "android")]
        let t2 = std::time::Instant::now();
        self.organize_database_attachments(data_directory)?;
        #[cfg(target_os = "android")]
        log::info!(
            "[noteon-perf] startup_maintenance rebase={t_rebase}ms legacy={t_legacy}ms org_db={}ms",
            t2.elapsed().as_millis()
        );
        Ok(())
    }

    pub(crate) fn attachment_directory(&self, page: i64, data_directory: &Path) -> Result<PathBuf> {
        attachment_directory_for(&self.connection, page, data_directory)
    }

    fn organize_database_attachments(&self, data_directory: &Path) -> Result<()> {
        let tx = self.connection.unchecked_transaction()?;
        let moved = organize_database_attachments_in_tx(&tx, data_directory)?;
        if moved.is_empty() {
            drop(tx);
            return Ok(());
        }
        tx.commit()?;
        cleanup_moved_attachments(&self.connection, data_directory, &moved)?;
        Ok(())
    }

    pub fn save(&mut self, batch: &SaveBatch) -> Result<()> {
        let transaction = self.connection.transaction()?;
        {
            let mut page_statement = transaction.prepare_cached(
                "UPDATE pages SET title=?1,icon=?2,cover=?3,cover_image=?4,cover_x=?5,cover_y=?6,full_width=?7,updated_at=unixepoch() WHERE id=?8",
            )?;
            for page in &batch.pages {
                let parent_info: Option<(Option<crate::domain::model::PageId>, String)> =
                    transaction
                        .query_row(
                            "SELECT parent_id, title FROM pages WHERE id=?1",
                            [page.id],
                            |row| Ok((row.get(0)?, row.get(1)?)),
                        )
                        .ok();
                let affected = page_statement.execute(rusqlite::params![
                    page.title,
                    page.icon,
                    page.cover,
                    page.cover_image,
                    page.cover_x.clamp(0.0, 1.0),
                    page.cover_y.clamp(0.0, 1.0),
                    i32::from(page.full_width),
                    page.id
                ])?;
                if affected != 1 {
                    return Err(Error::Invalid(format!(
                        "Page to save was not found: {}",
                        page.id
                    )));
                }
                if let Some((Some(parent_id), old_title)) = parent_info {
                    let clean_title = page.title.trim();
                    let display_title = if clean_title.is_empty() {
                        UNTITLED
                    } else {
                        clean_title
                    };
                    let new_marker = format!("↗ {display_title}");
                    let old_target = if old_title.trim().is_empty() {
                        UNTITLED
                    } else {
                        old_title.trim()
                    };
                    let old_marker = format!("↗ {old_target}");
                    transaction.execute(
                        "UPDATE blocks SET content=?1 WHERE page_id=?2 AND kind='text' AND (trim(content)=?3 OR (?4 AND trim(content)='↗'))",
                        rusqlite::params![new_marker, parent_id, old_marker, old_title.trim().is_empty()],
                    )?;
                }
            }
            let mut block_statement = transaction.prepare_cached(
                "UPDATE blocks SET kind=?1,content=?2,checked=?3,media_width=?4,text_styles=?5 WHERE id=?6 AND page_id=?7",
            )?;
            let mut touch_statement = transaction
                .prepare_cached("UPDATE pages SET updated_at=unixepoch() WHERE id=?1")?;
            let mut touched = std::collections::HashSet::new();
            for block in &batch.blocks {
                let affected = block_statement.execute(rusqlite::params![
                    block.kind.as_str(),
                    block.content,
                    block.checked,
                    block.media_width.clamp(0.25, 1.0),
                    serde_json::to_string(&block.text_styles).map_err(|error| {
                        Error::Invalid(format!("Invalid text formatting: {error}"))
                    })?,
                    block.id,
                    block.page_id
                ])?;
                if affected != 1 {
                    return Err(Error::Invalid(format!(
                        "Block to save was not found: {}",
                        block.id
                    )));
                }
                touched.insert(block.page_id);
            }
            for id in touched {
                touch_statement.execute([id])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn backup(&self, path: &Path) -> Result<()> {
        self.connection.backup(rusqlite::MAIN_DB, path, None)?;
        Ok(())
    }

    pub fn restore_from(&mut self, path: &Path) -> Result<()> {
        self.connection.restore(
            rusqlite::MAIN_DB,
            path,
            None::<fn(rusqlite::backup::Progress)>,
        )?;
        schema::migrate(&self.connection)?;
        sync_data::initialize(&self.connection)?;
        self.connection.execute(
            "UPDATE sync_generation SET generation=lower(hex(randomblob(16))) WHERE id=1",
            [],
        )?;
        Ok(())
    }

    pub(crate) fn restore_workspace_backup(
        &mut self,
        source: &Path,
        data: &Path,
    ) -> Result<PathBuf> {
        let staging = tempfile::tempdir_in(data)?;
        let staged = staging.path().join(crate::config::DATABASE_FILE);
        std::fs::copy(source, &staged)?;
        {
            let input =
                Connection::open_with_flags(&staged, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let intact: String = input.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
            let is_workspace: bool = input.query_row(
                "SELECT count(*)=3 FROM sqlite_schema WHERE type='table' AND name IN ('pages','blocks','settings')",
                [], |row| row.get(0),
            )?;
            if intact != "ok" || !is_workspace {
                return Err(Error::Invalid(
                    "Choose a valid Noteon SQLite backup.".into(),
                ));
            }
        }
        {
            let candidate = Self::open(&staged)?;
            candidate.list_pages()?;
            let broken_reference: bool = candidate.connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
                [],
                |row| row.get(0),
            )?;
            if broken_reference {
                return Err(Error::Invalid(
                    "The backup contains invalid page relationships.".into(),
                ));
            }
        }
        let directory = data.join("recovery");
        std::fs::create_dir_all(&directory)?;
        let recovery = directory.join(format!(
            "before-restore-{}.sqlite",
            hex::encode(crate::sync::random::<8>()?)
        ));
        self.backup(&recovery)?;
        self.restore_from(&staged)?;
        rebase_attachments(&self.connection, &data.join(crate::config::DATABASE_FILE))?;
        migrate_legacy_sync_attachments(&self.connection, data)?;
        self.organize_database_attachments(data)?;
        Ok(recovery)
    }

    pub fn setting(&self, key: SettingKey) -> Result<Option<String>> {
        use rusqlite::OptionalExtension;
        Ok(self
            .connection
            .query_row(
                "SELECT value FROM settings WHERE key=?1",
                [key.as_str()],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn set_setting(&self, key: SettingKey, value: &str) -> Result<()> {
        self.connection.execute("INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [key.as_str(), value])?;
        Ok(())
    }
}

fn attachment_directory_for(
    connection: &Connection,
    page: i64,
    data_directory: &Path,
) -> Result<PathBuf> {
    let ancestors = {
        let mut statement = connection.prepare(
            "WITH RECURSIVE ancestors(id,parent_id,title,depth) AS (
                SELECT id,parent_id,title,0 FROM pages WHERE id=?1
                UNION ALL
                SELECT page.id,page.parent_id,page.title,ancestors.depth+1
                FROM pages page JOIN ancestors ON page.id=ancestors.parent_id
             )
             SELECT id,title,depth,EXISTS(SELECT 1 FROM databases WHERE page_id=ancestors.id)
             FROM ancestors ORDER BY depth",
        )?;
        statement
            .query_map([page], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, bool>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let Some(database_index) = ancestors.iter().position(|ancestor| ancestor.3) else {
        return Ok(data_directory.join("attachments"));
    };
    let (database_id, database_title, _, _) = &ancestors[database_index];
    let mut directory = data_directory
        .join("attachments")
        .join(attachment_component(database_title, *database_id));
    for (id, title, _, _) in ancestors[..database_index].iter().rev() {
        directory.push(attachment_component(title, *id));
    }
    Ok(directory)
}

fn plan_attachment_move_for(
    connection: &Connection,
    attachments: &Path,
    page: i64,
    path: &str,
    dir_cache: &mut std::collections::HashMap<i64, PathBuf>,
    mut plan: impl FnMut(String),
) -> Result<()> {
    let source = Path::new(path);
    if !source.starts_with(attachments) || !source.is_file() {
        return Ok(());
    }
    let destination_directory = if let Some(cached) = dir_cache.get(&page) {
        cached.clone()
    } else {
        let dir = attachment_directory_for(
            connection,
            page,
            attachments.parent().unwrap_or(attachments),
        )?;
        dir_cache.insert(page, dir.clone());
        dir
    };
    if destination_directory == attachments {
        return Ok(());
    }
    if destination_directory == source.parent().unwrap_or(attachments) {
        return Ok(());
    }
    let destination = destination_directory.join(source.file_name().ok_or(Error::DataDirectory)?);
    plan(destination.to_string_lossy().into_owned());
    Ok(())
}

pub(crate) fn organize_database_attachments_in_tx(
    connection: &Connection,
    data_directory: &Path,
) -> Result<Vec<(String, String)>> {
    let attachments = data_directory.join("attachments");
    if !attachments.is_dir() {
        return Ok(Vec::new());
    }
    let mut moves = Vec::new();
    let mut dir_cache = std::collections::HashMap::new();
    {
        let mut statement =
            connection.prepare("SELECT id,cover_image FROM pages WHERE cover_image IS NOT NULL")?;
        for row in statement.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })? {
            let (page, path) = row?;
            plan_attachment_move_for(
                connection,
                &attachments,
                page,
                &path,
                &mut dir_cache,
                |new_path| {
                    moves.push(("pages", page, page, path.clone(), new_path, None));
                },
            )?;
        }
    }
    {
        let mut statement = connection
            .prepare("SELECT id,page_id,content FROM blocks WHERE kind IN ('image','video')")?;
        for row in statement.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })? {
            let (block, page, path) = row?;
            plan_attachment_move_for(
                connection,
                &attachments,
                page,
                &path,
                &mut dir_cache,
                |new_path| {
                    moves.push(("media", block, page, path.clone(), new_path, None));
                },
            )?;
        }
    }
    {
        let mut statement = connection.prepare(
            "SELECT id,page_id,content FROM blocks WHERE kind='text' AND content LIKE '% — %attachments%'",
        )?;
        for row in statement.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })? {
            let (block, page, content) = row?;
            let Some((prefix, path, _)) = linked_attachment(&content) else {
                continue;
            };
            plan_attachment_move_for(
                connection,
                &attachments,
                page,
                path,
                &mut dir_cache,
                |new_path| {
                    moves.push((
                        "text",
                        block,
                        page,
                        path.to_owned(),
                        new_path,
                        Some(prefix.to_owned()),
                    ));
                },
            )?;
        }
    }
    if moves.is_empty() {
        return Ok(Vec::new());
    }

    let mut destinations = std::collections::HashMap::new();
    for (table, id, page, old_path, requested_path, _) in &moves {
        let source = Path::new(old_path);
        let mut destination = PathBuf::from(requested_path);
        if source != destination
            && destination.exists()
            && !attachment_files_match(&destination, source)?
        {
            let requested_name = destination
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("attachment");
            let requested_name = Path::new(requested_name);
            let stem = requested_name
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or("attachment");
            let extension = requested_name
                .extension()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            let mut suffix = 1;
            loop {
                let name = if extension.is_empty() {
                    format!("{stem}-{page}-{suffix}")
                } else {
                    format!("{stem}-{page}-{suffix}.{extension}")
                };
                let candidate = destination.with_file_name(name);
                if !candidate.exists() || attachment_files_match(&candidate, source)? {
                    destination = candidate;
                    break;
                }
                suffix += 1;
            }
        }
        if source != destination {
            std::fs::create_dir_all(destination.parent().ok_or(Error::DataDirectory)?)?;
            if !destination.exists() {
                std::fs::copy(source, &destination)?;
            }
        }
        destinations.insert(
            (table.to_string(), *id),
            destination.to_string_lossy().into_owned(),
        );
    }

    let mut moved = Vec::new();
    for (table, id, _, old_path, _, prefix) in &moves {
        let new_path = &destinations[&(table.to_string(), *id)];
        match *table {
            "pages" => {
                connection.execute(
                    "UPDATE pages SET cover_image=?1 WHERE id=?2",
                    rusqlite::params![new_path, id],
                )?;
            }
            "media" => {
                connection.execute(
                    "UPDATE blocks SET content=?1 WHERE id=?2",
                    rusqlite::params![new_path, id],
                )?;
            }
            "text" => {
                let content = format!("{} — {new_path}", prefix.as_deref().unwrap_or("📎 Ek"));
                connection.execute(
                    "UPDATE blocks SET content=?1 WHERE id=?2",
                    rusqlite::params![content, id],
                )?;
            }
            _ => unreachable!(),
        }
        if old_path != new_path {
            crate::sync::assets::copy_asset_mapping(
                connection,
                data_directory,
                Path::new(old_path),
                Path::new(new_path),
            )?;
            moved.push((old_path.clone(), new_path.clone()));
        }
    }
    Ok(moved)
}

pub(crate) fn cleanup_moved_attachments(
    connection: &Connection,
    data_directory: &Path,
    moved: &[(String, String)],
) -> Result<()> {
    if moved.is_empty() {
        return Ok(());
    }
    let attachments = data_directory.join("attachments");
    let attachments_canon = std::fs::canonicalize(&attachments).ok();
    let referenced_files = referenced_attachment_files(connection, &attachments)?;
    let new_paths: std::collections::HashSet<&str> =
        moved.iter().map(|(_, new)| new.as_str()).collect();
    for old_path in moved
        .iter()
        .map(|(old, _)| old)
        .collect::<std::collections::HashSet<_>>()
    {
        if !new_paths.contains(old_path.as_str()) {
            let still_referenced = std::fs::canonicalize(old_path)
                .is_ok_and(|canonical| referenced_files.contains(&canonical));
            if !still_referenced {
                let old_relative = attachments_canon.as_ref().and_then(|canon| {
                    std::fs::canonicalize(old_path)
                        .ok()
                        .and_then(|old_canon| crate::sync::assets::relative_key(canon, &old_canon))
                });
                if std::fs::remove_file(old_path).is_ok() {
                    if let Some(parent) = Path::new(old_path).parent() {
                        remove_empty_attachment_directories(parent, &attachments);
                    }
                    if let Some(relative) = old_relative {
                        let _ = crate::sync::assets::remove_asset_path(connection, &relative);
                    }
                }
            }
        }
    }
    Ok(())
}

fn is_legacy_relative(relative: &Path) -> bool {
    relative
        .components()
        .next()
        .is_some_and(|component| component.as_os_str() == ".noteon-sync")
}

fn find_asset_file_in_attachments(
    attachments: &Path,
    attachments_canon: &Path,
    asset: &crate::sync::assets::Asset,
) -> Option<PathBuf> {
    let short = asset.short_filename();
    let full = asset.as_str();
    let mut stack = vec![attachments.to_path_buf()];
    while let Some(directory) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.file_name().and_then(|n| n.to_str()) == Some(".noteon-sync") {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file()
                && let Some(name) = path.file_name().and_then(|n| n.to_str())
                && (name == short || name == full)
                && std::fs::canonicalize(&path)
                    .is_ok_and(|canon| canon.starts_with(attachments_canon))
                && crate::sync::assets::hash_file(&path)
                    .is_ok_and(|(found, _, _, _)| &found == asset)
            {
                return Some(path);
            }
        }
    }
    None
}

fn remove_unreferenced_legacy_dir(
    legacy_dir: &Path,
    referenced: &std::collections::HashSet<PathBuf>,
) {
    if !legacy_dir.is_dir() {
        return;
    }
    let mut dirs = Vec::new();
    let mut stack = vec![legacy_dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        dirs.push(dir.clone());
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() {
                let keep = std::fs::canonicalize(&path)
                    .is_ok_and(|canonical| referenced.contains(&canonical));
                if !keep {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
    }
    for dir in dirs.into_iter().rev() {
        let _ = std::fs::remove_dir(&dir);
    }
}

fn migrate_legacy_sync_attachments(connection: &Connection, data_directory: &Path) -> Result<()> {
    let attachments = data_directory.join("attachments");
    if !attachments.is_dir() {
        return Ok(());
    }
    let legacy_dir = attachments.join(".noteon-sync");
    if !legacy_dir.is_dir()
        && read_internal_setting(connection, "legacy_sync_migrated").as_deref() == Some("1")
    {
        return Ok(());
    }
    let has_legacy_refs: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM pages WHERE cover_image LIKE '%.noteon-sync%')
         OR EXISTS(SELECT 1 FROM blocks WHERE kind IN ('image','video','text') AND content LIKE '%.noteon-sync%')",
        [],
        |row| row.get(0),
    )?;
    if !legacy_dir.is_dir() && !has_legacy_refs {
        write_internal_setting(connection, "legacy_sync_migrated", "1");
        return Ok(());
    }

    let mut legacy_refs: Vec<(&'static str, i64, String, Option<String>)> = Vec::new();
    {
        let mut statement =
            connection.prepare("SELECT id,cover_image FROM pages WHERE cover_image IS NOT NULL")?;
        for row in statement.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })? {
            let (id, path) = row?;
            if attachment_relative_path(Path::new(&path))
                .is_some_and(|rel| is_legacy_relative(&rel))
            {
                legacy_refs.push(("pages", id, path, None));
            }
        }
    }
    {
        let mut statement =
            connection.prepare("SELECT id,content FROM blocks WHERE kind IN ('image','video')")?;
        for row in statement.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })? {
            let (id, path) = row?;
            if attachment_relative_path(Path::new(&path))
                .is_some_and(|rel| is_legacy_relative(&rel))
            {
                legacy_refs.push(("media", id, path, None));
            }
        }
    }
    {
        let mut statement = connection.prepare(
            "SELECT id,content FROM blocks WHERE kind='text' AND content LIKE '%.noteon-sync%'",
        )?;
        for row in statement.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })? {
            let (id, content) = row?;
            if let Some((prefix, path, relative)) = linked_attachment(&content)
                && is_legacy_relative(&relative)
            {
                legacy_refs.push(("text", id, path.to_owned(), Some(prefix.to_owned())));
            }
        }
    }

    if !legacy_refs.is_empty()
        && let Ok(attachments_canon) = std::fs::canonicalize(&attachments)
    {
        let referenced = referenced_attachment_files(connection, &attachments)?;
        let mut normal_by_size: std::collections::HashMap<u64, Vec<PathBuf>> =
            std::collections::HashMap::new();
        for canonical in referenced {
            let Some(relative) = crate::sync::assets::relative_key(&attachments_canon, &canonical)
            else {
                continue;
            };
            if relative == ".noteon-sync" || relative.starts_with(".noteon-sync/") {
                continue;
            }
            let Some(normal_path) = crate::sync::assets::resolve_relative(&attachments, &relative)
            else {
                continue;
            };
            if let Ok(meta) = std::fs::metadata(&normal_path) {
                normal_by_size
                    .entry(meta.len())
                    .or_default()
                    .push(normal_path);
            }
        }

        let mut hashed_normal: std::collections::HashMap<
            PathBuf,
            (crate::sync::assets::Asset, i64, i64, i64),
        > = std::collections::HashMap::new();
        let mut resolved: std::collections::HashMap<String, PathBuf> =
            std::collections::HashMap::new();
        let mut discovered: Vec<crate::sync::assets::AssetRecord> = Vec::new();

        for (_, _, old_path, _) in &legacy_refs {
            if resolved.contains_key(old_path) {
                continue;
            }
            let legacy_path = Path::new(old_path);
            let asset = legacy_path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(crate::sync::assets::Asset::parse)
                .or_else(|| {
                    legacy_path
                        .is_file()
                        .then(|| {
                            crate::sync::assets::hash_file(legacy_path)
                                .ok()
                                .map(|(asset, _, _, _)| asset)
                        })
                        .flatten()
                });
            let Some(asset) = asset else {
                continue;
            };

            if let Some(existing) =
                crate::sync::assets::locate_asset(connection, data_directory, &asset)?
            {
                resolved.insert(old_path.clone(), existing);
                continue;
            }

            let mut matched_normal = None;
            if let Ok(meta) = std::fs::metadata(legacy_path)
                && let Some(candidates) = normal_by_size.get(&meta.len())
            {
                for candidate in candidates {
                    let info = if let Some(cached) = hashed_normal.get(candidate) {
                        Some(cached.clone())
                    } else if let Ok(computed) = crate::sync::assets::hash_file(candidate) {
                        hashed_normal.insert(candidate.clone(), computed.clone());
                        if let Ok(canon) = std::fs::canonicalize(candidate)
                            && let Some(rel) =
                                crate::sync::assets::relative_key(&attachments_canon, &canon)
                        {
                            discovered.push(crate::sync::assets::AssetRecord {
                                relative_path: rel,
                                asset: computed.0.clone(),
                                size: computed.1,
                                modified_secs: computed.2,
                                modified_nanos: computed.3,
                            });
                        }
                        Some(computed)
                    } else {
                        None
                    };
                    if info.is_some_and(|(found, _, _, _)| found == asset) {
                        matched_normal = Some(candidate.clone());
                        break;
                    }
                }
            }

            if let Some(normal) = matched_normal {
                resolved.insert(old_path.clone(), normal);
                continue;
            }

            if legacy_path.is_file() {
                if let Ok((stored, record)) =
                    crate::sync::assets::store_local_file(data_directory, &asset, legacy_path)
                {
                    discovered.push(record);
                    resolved.insert(old_path.clone(), stored);
                }
            } else if let Some(found) =
                find_asset_file_in_attachments(&attachments, &attachments_canon, &asset)
            {
                if let Ok(canon) = std::fs::canonicalize(&found)
                    && let Some(rel) = crate::sync::assets::relative_key(&attachments_canon, &canon)
                    && let Ok(meta) = std::fs::metadata(&found)
                {
                    let (size, modified_secs, modified_nanos) =
                        crate::sync::assets::file_stamp(&meta);
                    discovered.push(crate::sync::assets::AssetRecord {
                        relative_path: rel,
                        asset,
                        size,
                        modified_secs,
                        modified_nanos,
                    });
                }
                resolved.insert(old_path.clone(), found);
            }
        }

        if !resolved.is_empty() || !discovered.is_empty() {
            let tx = connection.unchecked_transaction()?;
            for (table, id, old_path, prefix) in &legacy_refs {
                let Some(new_path) = resolved.get(old_path) else {
                    continue;
                };
                let new_path = new_path.to_string_lossy();
                match *table {
                    "pages" => {
                        tx.execute(
                            "UPDATE pages SET cover_image=?1 WHERE id=?2",
                            rusqlite::params![new_path.as_ref(), id],
                        )?;
                    }
                    "media" => {
                        tx.execute(
                            "UPDATE blocks SET content=?1 WHERE id=?2",
                            rusqlite::params![new_path.as_ref(), id],
                        )?;
                    }
                    "text" => {
                        let content =
                            format!("{} — {new_path}", prefix.as_deref().unwrap_or("📎 Ek"));
                        tx.execute(
                            "UPDATE blocks SET content=?1 WHERE id=?2",
                            rusqlite::params![content, id],
                        )?;
                    }
                    _ => unreachable!(),
                }
            }
            crate::sync::assets::record_assets(&tx, &discovered)?;
            tx.commit()?;
        }
    }

    connection.execute(
        "DELETE FROM sync_assets WHERE relative_path='.noteon-sync' OR relative_path LIKE '.noteon-sync/%'",
        [],
    )?;
    if legacy_dir.is_dir() {
        let referenced = referenced_attachment_files(connection, &attachments)?;
        remove_unreferenced_legacy_dir(&legacy_dir, &referenced);
    }
    if !legacy_dir.is_dir() {
        let still_has_legacy_refs: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM pages WHERE cover_image LIKE '%.noteon-sync%')
             OR EXISTS(SELECT 1 FROM blocks WHERE kind IN ('image','video','text') AND content LIKE '%.noteon-sync%')",
            [],
            |row| row.get(0),
        )?;
        if !still_has_legacy_refs {
            write_internal_setting(connection, "legacy_sync_migrated", "1");
        }
    }
    Ok(())
}

#[cfg(test)]
mod attachment_relocation_tests {
    use super::*;

    #[test]
    fn rebases_nested_attachments_and_preserves_external_paths() {
        let root = tempfile::tempdir().unwrap();
        let attachments = root.path().join("attachments").join("nested");
        std::fs::create_dir_all(&attachments).unwrap();
        let image = attachments.join("image.png");
        std::fs::write(&image, b"image").unwrap();
        let old = root
            .path()
            .join("old")
            .join("attachments")
            .join("nested")
            .join("image.png");
        let connection = Connection::open_in_memory().unwrap();
        connection.execute_batch("CREATE TABLE pages(id INTEGER PRIMARY KEY, cover_image TEXT); CREATE TABLE blocks(id INTEGER PRIMARY KEY, kind TEXT, content TEXT);").unwrap();
        connection
            .execute(
                "INSERT INTO pages VALUES (1, ?1)",
                [old.to_string_lossy().as_ref()],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO blocks VALUES (1, 'image', ?1)",
                [old.to_string_lossy().as_ref()],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO blocks VALUES (2, 'image', 'https://example.com/image.png')",
                [],
            )
            .unwrap();
        rebase_attachments(&connection, &root.path().join("noteon.sqlite")).unwrap();
        let cover: String = connection
            .query_row("SELECT cover_image FROM pages", [], |row| row.get(0))
            .unwrap();
        let media: String = connection
            .query_row("SELECT content FROM blocks WHERE id=1", [], |row| {
                row.get(0)
            })
            .unwrap();
        let external: String = connection
            .query_row("SELECT content FROM blocks WHERE id=2", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(cover, image.to_string_lossy());
        assert_eq!(media, cover);
        assert_eq!(external, "https://example.com/image.png");
    }
}

#[cfg(test)]
mod restore_sync_tests {
    use super::*;
    use crate::domain::model::{PageEdit, SaveBatch};

    #[test]
    fn restoring_a_backup_preserves_recovery_and_invalidates_cached_sync_versions() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(crate::config::DATABASE_FILE);
        let backup = folder.path().join("original.sqlite");
        let mut repository = Repository::open(&path).unwrap();
        let page = repository.create_page(None, "Before").unwrap();
        let mut sync = crate::storage::sync_data::SyncStore::open(&path).unwrap();
        sync.mark(false, page, true).unwrap();
        let key = sync.manifest().unwrap().remove(0).key;
        repository.backup(&backup).unwrap();

        let rename = |repository: &mut Repository, title: &str| {
            let mut edit = PageEdit::from(&repository.page(page).unwrap());
            edit.title = title.to_owned();
            repository
                .save(&SaveBatch {
                    pages: vec![edit],
                    blocks: Vec::new(),
                })
                .unwrap();
        };
        rename(&mut repository, "Branch A");
        let old_version = sync.local_version(&key).unwrap();
        let bad = folder.path().join("bad.sqlite");
        std::fs::write(&bad, b"not a backup").unwrap();
        assert!(
            repository
                .restore_workspace_backup(&bad, folder.path())
                .is_err()
        );
        assert_eq!(repository.page(page).unwrap().title, "Branch A");
        let recovery = repository
            .restore_workspace_backup(&backup, folder.path())
            .unwrap();
        assert_eq!(
            Repository::open(&recovery)
                .unwrap()
                .page(page)
                .unwrap()
                .title,
            "Branch A"
        );
        assert_eq!(repository.page(page).unwrap().title, "Before");

        rename(&mut repository, "Branch B");
        assert_ne!(sync.local_version(&key).unwrap(), old_version);
    }
}

#[cfg(test)]
mod legacy_sync_migration_tests {
    use super::*;
    use crate::domain::model::{BlockKind, PageEdit, SaveBatch};

    fn collect_files(directory: &Path) -> Vec<PathBuf> {
        let mut files = Vec::new();
        if !directory.is_dir() {
            return files;
        }
        let mut stack = vec![directory.to_path_buf()];
        while let Some(current) = stack.pop() {
            for entry in std::fs::read_dir(&current).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.is_file() {
                    files.push(path);
                }
            }
        }
        files
    }

    #[test]
    fn case_a_removes_duplicate_noteon_sync_copy_and_keeps_normal_file() {
        let root = tempfile::tempdir().unwrap();
        let db_path = root.path().join(crate::config::DATABASE_FILE);
        let mut repository = Repository::open(&db_path).unwrap();
        let page = repository.create_page(None, "Notes").unwrap();
        let block = repository.blocks(page, 0, 1).unwrap()[0].id;
        let source = root.path().join("doc.txt");
        std::fs::write(&source, b"hello-attachment").unwrap();
        repository
            .attach_file(page, block, &source, root.path())
            .unwrap();
        let original_content = repository.blocks(page, 0, 1).unwrap()[0].content.clone();
        let (_, normal_path) = original_content.rsplit_once(" — ").unwrap();

        let (asset, _, _, _) = crate::sync::assets::hash_file(Path::new(normal_path)).unwrap();
        let legacy_dir = root.path().join("attachments").join(".noteon-sync");
        std::fs::create_dir_all(&legacy_dir).unwrap();
        std::fs::copy(normal_path, legacy_dir.join(asset.as_str())).unwrap();
        drop(repository);

        let reopened = Repository::open(&db_path).unwrap();
        assert!(!legacy_dir.exists());
        assert_eq!(
            reopened.blocks(page, 0, 1).unwrap()[0].content,
            original_content
        );
        assert_eq!(collect_files(&root.path().join("attachments")).len(), 1);
        assert_eq!(std::fs::read(normal_path).unwrap(), b"hello-attachment");
    }

    #[test]
    fn case_b_migrates_legacy_only_files_for_block_and_cover() {
        let root = tempfile::tempdir().unwrap();
        let db_path = root.path().join(crate::config::DATABASE_FILE);
        let mut repository = Repository::open(&db_path).unwrap();
        let page = repository.create_page(None, "Synced").unwrap();
        let block = repository.blocks(page, 0, 1).unwrap()[0].id;

        let legacy_dir = root.path().join("attachments").join(".noteon-sync");
        std::fs::create_dir_all(&legacy_dir).unwrap();
        let temp_file = root.path().join("photo.png");
        std::fs::write(&temp_file, b"png-bytes").unwrap();
        let (asset, _, _, _) = crate::sync::assets::hash_file(&temp_file).unwrap();
        let legacy_file = legacy_dir.join(asset.as_str());
        std::fs::copy(&temp_file, &legacy_file).unwrap();

        let mut page_edit = PageEdit::from(&repository.page(page).unwrap());
        page_edit.cover_image = Some(legacy_file.to_string_lossy().into_owned());
        let mut block_edit = repository.blocks(page, 0, 1).unwrap().remove(0);
        block_edit.kind = BlockKind::Image;
        block_edit.content = legacy_file.to_string_lossy().into_owned();
        repository
            .save(&SaveBatch {
                pages: vec![page_edit],
                blocks: vec![block_edit],
            })
            .unwrap();
        drop(repository);

        let reopened = Repository::open(&db_path).unwrap();
        assert!(!legacy_dir.exists());
        let migrated_cover = reopened.page(page).unwrap().cover_image.unwrap();
        let migrated_block = reopened.blocks(page, 0, 1).unwrap().remove(0).content;
        assert_eq!(migrated_cover, migrated_block);
        assert!(!migrated_cover.contains(".noteon-sync"));
        assert!(Path::new(&migrated_cover).starts_with(root.path().join("attachments")));
        assert_eq!(std::fs::read(&migrated_cover).unwrap(), b"png-bytes");
        assert_eq!(collect_files(&root.path().join("attachments")).len(), 1);
        let _ = block;
    }

    #[test]
    fn case_c_repoints_legacy_ref_to_existing_normal_copy() {
        let root = tempfile::tempdir().unwrap();
        let db_path = root.path().join(crate::config::DATABASE_FILE);
        let mut repository = Repository::open(&db_path).unwrap();
        let page1 = repository.create_page(None, "First").unwrap();
        let block1 = repository.blocks(page1, 0, 1).unwrap()[0].id;
        let source = root.path().join("shared.txt");
        std::fs::write(&source, b"shared-content").unwrap();
        repository
            .attach_file(page1, block1, &source, root.path())
            .unwrap();
        let normal_content = repository.blocks(page1, 0, 1).unwrap()[0].content.clone();
        let (_, normal_path) = normal_content.rsplit_once(" — ").unwrap();
        let (asset, _, _, _) = crate::sync::assets::hash_file(Path::new(normal_path)).unwrap();

        let page2 = repository.create_page(None, "Second").unwrap();
        let legacy_dir = root.path().join("attachments").join(".noteon-sync");
        std::fs::create_dir_all(&legacy_dir).unwrap();
        let legacy_file = legacy_dir.join(asset.as_str());
        std::fs::copy(normal_path, &legacy_file).unwrap();
        let mut block2 = repository.blocks(page2, 0, 1).unwrap().remove(0);
        block2.kind = BlockKind::Text;
        block2.content = format!("📎 shared.txt — {}", legacy_file.display());
        repository
            .save(&SaveBatch {
                pages: Vec::new(),
                blocks: vec![block2],
            })
            .unwrap();
        drop(repository);

        let reopened = Repository::open(&db_path).unwrap();
        assert!(!legacy_dir.exists());
        let migrated = reopened.blocks(page2, 0, 1).unwrap().remove(0).content;
        let (_, repointed_path) = migrated.rsplit_once(" — ").unwrap();
        assert_eq!(
            std::fs::canonicalize(repointed_path).unwrap(),
            std::fs::canonicalize(normal_path).unwrap()
        );
        assert_eq!(collect_files(&root.path().join("attachments")).len(), 1);
    }

    #[test]
    fn case_d_restoring_legacy_backup_after_migration_repoints_to_normal_file() {
        let root = tempfile::tempdir().unwrap();
        let db_path = root.path().join(crate::config::DATABASE_FILE);
        let backup = root.path().join("legacy-backup.sqlite");
        let mut repository = Repository::open(&db_path).unwrap();
        let page = repository.create_page(None, "Cover Page").unwrap();

        let legacy_dir = root.path().join("attachments").join(".noteon-sync");
        std::fs::create_dir_all(&legacy_dir).unwrap();
        let temp_file = root.path().join("cover.png");
        std::fs::write(&temp_file, b"legacy-cover").unwrap();
        let (asset, _, _, _) = crate::sync::assets::hash_file(&temp_file).unwrap();
        let legacy_file = legacy_dir.join(asset.as_str());
        std::fs::copy(&temp_file, &legacy_file).unwrap();

        let mut edit = PageEdit::from(&repository.page(page).unwrap());
        edit.cover_image = Some(legacy_file.to_string_lossy().into_owned());
        repository
            .save(&SaveBatch {
                pages: vec![edit],
                blocks: Vec::new(),
            })
            .unwrap();
        repository.backup(&backup).unwrap();
        drop(repository);

        // First open migrates the file out of .noteon-sync and deletes .noteon-sync.
        let mut repository = Repository::open(&db_path).unwrap();
        assert!(!legacy_dir.exists());
        let migrated_cover = repository.page(page).unwrap().cover_image.unwrap();
        assert!(!migrated_cover.contains(".noteon-sync"));

        // Restoring the pre-migration backup should repoint the legacy cover_image path.
        repository
            .restore_workspace_backup(&backup, root.path())
            .unwrap();
        let restored_cover = repository.page(page).unwrap().cover_image.unwrap();
        assert!(!restored_cover.contains(".noteon-sync"));
        assert_eq!(std::fs::read(&restored_cover).unwrap(), b"legacy-cover");
        assert_eq!(collect_files(&root.path().join("attachments")).len(), 1);
    }
}
