use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::Result;
use crate::sync::{invalid, random};

const TOKEN: &str = "noteon-asset-v1:";
const EXTERNAL: &str = "noteon-external-v1:";
pub(crate) const MAX_ASSET_BYTES: u64 = 8 * 1024 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Asset(String);

#[derive(Clone, Debug)]
pub(crate) struct AssetRecord {
    pub relative_path: String,
    pub asset: Asset,
    pub size: i64,
    pub modified_secs: i64,
    pub modified_nanos: i64,
}

impl Asset {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        let (digest, extension) = value.split_once('.')?;
        (digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            && !extension.is_empty()
            && extension.len() <= 12
            && extension
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit()))
        .then(|| Self(value.to_owned()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn short_filename(&self) -> String {
        let (digest, extension) = self.0.split_once('.').unwrap_or((&self.0, "bin"));
        let prefix: String = digest.chars().take(16).collect();
        format!("{prefix}.{extension}")
    }

    pub(crate) fn from_content(content: &str) -> Option<Self> {
        let value = content.rsplit_once(" — ").map_or(content, |(_, path)| path);
        Self::parse(value.strip_prefix(TOKEN)?)
    }

    pub(crate) fn store(&self, data: &Path, input: impl Read, length: u64) -> Result<AssetRecord> {
        Self::parse(&self.0).ok_or_else(|| invalid("Invalid attachment identifier."))?;
        if length > MAX_ASSET_BYTES {
            return Err(invalid("This attachment exceeds the sync size limit."));
        }
        let attachments = data.join("attachments");
        fs::create_dir_all(&attachments)?;
        let staging = attachments.join(format!(
            ".noteon-part-{}.part",
            hex::encode(random::<12>()?)
        ));
        let result = (|| -> Result<PathBuf> {
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&staging)?;
            let mut hasher = Sha256::new();
            let mut input = BufReader::new(input.take(length));
            let mut buffer = [0_u8; 32768];
            let mut received = 0_u64;
            loop {
                let count = input.read(&mut buffer)?;
                if count == 0 {
                    break;
                }
                received += count as u64;
                hasher.update(&buffer[..count]);
                file.write_all(&buffer[..count])?;
            }
            if received != length
                || self.0.split_once('.').map(|(digest, _)| digest)
                    != Some(&hex::encode(hasher.finalize()))
            {
                return Err(invalid(
                    "Attachment transfer failed integrity verification.",
                ));
            }
            file.sync_all()?;
            drop(file);

            let extension = self.0.split_once('.').map(|(_, ext)| ext).unwrap_or("bin");
            let candidates = [
                attachments.join(self.short_filename()),
                attachments.join(&self.0),
                attachments.join(format!(
                    "sync-{}.{}",
                    hex::encode(random::<8>()?),
                    extension
                )),
            ];
            for target in candidates {
                match fs::rename(&staging, &target) {
                    Ok(()) => return Ok(target),
                    Err(_) if target.is_file() => {
                        if hash_file(&target).is_ok_and(|(found, _, _, _)| &found == self) {
                            return Ok(target);
                        }
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            Err(invalid("Could not store synced attachment."))
        })();
        let _ = fs::remove_file(&staging);
        let target = result?;
        let attachments_canon = fs::canonicalize(&attachments)?;
        let target_canon = fs::canonicalize(&target)?;
        let relative_path = relative_key(&attachments_canon, &target_canon)
            .ok_or_else(|| invalid("Invalid synced attachment location."))?;
        let (size, modified_secs, modified_nanos) = file_stamp(&fs::metadata(&target)?);
        Ok(AssetRecord {
            relative_path,
            asset: self.clone(),
            size,
            modified_secs,
            modified_nanos,
        })
    }
}

pub(crate) fn store_local_file(
    data: &Path,
    asset: &Asset,
    source: &Path,
) -> Result<(PathBuf, AssetRecord)> {
    let file = File::open(source)?;
    let length = file.metadata()?.len();
    let record = asset.store(data, file, length)?;
    let path = resolve_relative(&data.join("attachments"), &record.relative_path)
        .ok_or_else(|| invalid("Invalid synced attachment location."))?;
    Ok((path, record))
}

pub(crate) fn file_stamp(metadata: &fs::Metadata) -> (i64, i64, i64) {
    let size = i64::try_from(metadata.len()).unwrap_or(i64::MAX);
    let (secs, nanos) = metadata
        .modified()
        .ok()
        .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
        .map_or((0, 0), |duration| {
            (
                i64::try_from(duration.as_secs()).unwrap_or(i64::MAX),
                i64::from(duration.subsec_nanos()),
            )
        });
    (size, secs, nanos)
}

pub(crate) fn relative_key(attachments_canonical: &Path, file_canonical: &Path) -> Option<String> {
    let relative = file_canonical.strip_prefix(attachments_canonical).ok()?;
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_str()?),
            _ => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

pub(crate) fn resolve_relative(attachments: &Path, relative: &str) -> Option<PathBuf> {
    if relative.is_empty() {
        return None;
    }
    let mut path = attachments.to_path_buf();
    for segment in relative.split('/') {
        if segment.is_empty()
            || segment == "."
            || segment == ".."
            || segment.contains('\\')
            || segment.contains('\0')
        {
            return None;
        }
        path.push(segment);
    }
    Some(path)
}

pub(crate) fn hash_file(source: &Path) -> Result<(Asset, i64, i64, i64)> {
    let mut file = File::open(source)?;
    let metadata = file.metadata()?;
    let length = metadata.len();
    if length > MAX_ASSET_BYTES {
        return Err(invalid("This attachment exceeds the sync size limit."));
    }
    let (size, modified_secs, modified_nanos) = file_stamp(&metadata);
    let mut hasher = Sha256::new();
    io::copy(&mut file, &mut hasher)?;
    let extension = source
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("bin")
        .to_ascii_lowercase();
    let extension = if extension.is_empty()
        || extension.len() > 12
        || !extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
    {
        "bin"
    } else {
        &extension
    };
    Ok((
        Asset(format!("{}.{extension}", hex::encode(hasher.finalize()))),
        size,
        modified_secs,
        modified_nanos,
    ))
}

fn lookup_by_path(
    connection: &Connection,
    relative_path: &str,
    size: i64,
    modified_secs: i64,
    modified_nanos: i64,
) -> Result<Option<Asset>> {
    let value: Option<String> = connection
        .query_row(
            "SELECT asset FROM sync_assets
             WHERE relative_path=?1 AND size=?2 AND modified_secs=?3 AND modified_nanos=?4",
            params![relative_path, size, modified_secs, modified_nanos],
            |row| row.get(0),
        )
        .optional()?;
    Ok(value.as_deref().and_then(Asset::parse))
}

pub(crate) fn record_assets(connection: &Connection, records: &[AssetRecord]) -> Result<()> {
    if records.is_empty() {
        return Ok(());
    }
    let mut statement = connection.prepare_cached(
        "INSERT INTO sync_assets(relative_path, asset, size, modified_secs, modified_nanos)
         VALUES(?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(relative_path) DO UPDATE SET
             asset=excluded.asset,
             size=excluded.size,
             modified_secs=excluded.modified_secs,
             modified_nanos=excluded.modified_nanos",
    )?;
    for record in records {
        statement.execute(params![
            record.relative_path,
            record.asset.as_str(),
            record.size,
            record.modified_secs,
            record.modified_nanos
        ])?;
    }
    Ok(())
}

pub(crate) fn remove_asset_path(connection: &Connection, relative_path: &str) -> Result<()> {
    connection.execute(
        "DELETE FROM sync_assets WHERE relative_path=?1",
        [relative_path],
    )?;
    Ok(())
}

pub(crate) fn copy_asset_mapping(
    connection: &Connection,
    data: &Path,
    old_path: &Path,
    new_path: &Path,
) -> Result<()> {
    let attachments = data.join("attachments");
    let Ok(attachments_canon) = fs::canonicalize(&attachments) else {
        return Ok(());
    };
    let old_relative = fs::canonicalize(old_path)
        .ok()
        .and_then(|canon| relative_key(&attachments_canon, &canon))
        .or_else(|| {
            old_path
                .strip_prefix(&attachments)
                .ok()
                .and_then(|rel| relative_key(Path::new(""), rel))
        });
    let Some(old_relative) = old_relative else {
        return Ok(());
    };
    let Ok(new_canon) = fs::canonicalize(new_path) else {
        return Ok(());
    };
    let Some(new_relative) = relative_key(&attachments_canon, &new_canon) else {
        return Ok(());
    };
    let existing: Option<(String, i64, i64, i64)> = connection
        .query_row(
            "SELECT asset, size, modified_secs, modified_nanos FROM sync_assets WHERE relative_path=?1",
            [&old_relative],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((asset_str, old_size, old_secs, old_nanos)) = existing else {
        return Ok(());
    };
    let Some(asset) = Asset::parse(&asset_str) else {
        return Ok(());
    };
    let (size, modified_secs, modified_nanos) = fs::metadata(new_path)
        .map(|meta| file_stamp(&meta))
        .unwrap_or((old_size, old_secs, old_nanos));
    record_assets(
        connection,
        &[AssetRecord {
            relative_path: new_relative,
            asset,
            size,
            modified_secs,
            modified_nanos,
        }],
    )
}

pub(crate) fn locate_asset(
    connection: &Connection,
    data: &Path,
    asset: &Asset,
) -> Result<Option<PathBuf>> {
    if Asset::parse(&asset.0).is_none() {
        return Err(invalid("Invalid attachment identifier."));
    }
    let attachments = data.join("attachments");
    if !attachments.is_dir() {
        return Ok(None);
    }
    let Ok(attachments_canon) = fs::canonicalize(&attachments) else {
        return Ok(None);
    };
    let mut statement = connection.prepare_cached(
        "SELECT relative_path, size, modified_secs, modified_nanos
         FROM sync_assets WHERE asset=?1 ORDER BY relative_path",
    )?;
    let rows = statement
        .query_map([asset.as_str()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (relative_path, size, modified_secs, modified_nanos) in rows {
        if relative_path == ".noteon-sync" || relative_path.starts_with(".noteon-sync/") {
            continue;
        }
        let Some(candidate) = resolve_relative(&attachments, &relative_path) else {
            continue;
        };
        let Ok(canon) = fs::canonicalize(&candidate) else {
            continue;
        };
        if !canon.starts_with(&attachments_canon) || !canon.is_file() {
            continue;
        }
        let Ok(meta) = fs::metadata(&candidate) else {
            continue;
        };
        if file_stamp(&meta) == (size, modified_secs, modified_nanos)
            || hash_file(&candidate).is_ok_and(|(found, _, _, _)| &found == asset)
        {
            return Ok(Some(candidate));
        }
    }
    for name in [asset.short_filename(), asset.0.clone()] {
        let candidate = attachments.join(name);
        if fs::canonicalize(&candidate)
            .is_ok_and(|canon| canon.starts_with(&attachments_canon) && canon.is_file())
            && hash_file(&candidate).is_ok_and(|(found, _, _, _)| &found == asset)
        {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

pub(crate) fn encode_content(
    connection: &Connection,
    data: &Path,
    content: &str,
    direct: bool,
    discovered: &mut Vec<AssetRecord>,
) -> Result<String> {
    let linked = (!direct).then(|| content.rsplit_once(" — ")).flatten();
    let path = if direct {
        content
    } else if let Some((_, path)) = linked {
        path
    } else {
        return Ok(content.to_owned());
    };
    if direct
        && let Some(encoded) = content.strip_prefix(EXTERNAL)
        && let Ok(bytes) = hex::decode(encoded)
        && let Ok(original) = String::from_utf8(bytes)
    {
        return Ok(original);
    }
    let destination = data.join("attachments");
    if !Path::new(path).starts_with(&destination) {
        return Ok(content.to_owned());
    }
    let Ok(source) = fs::canonicalize(path) else {
        return Ok(content.to_owned());
    };
    let Ok(attachments) = fs::canonicalize(&destination) else {
        return Ok(content.to_owned());
    };
    if !source.starts_with(&attachments) || !source.is_file() {
        return Ok(content.to_owned());
    }
    let Some(relative_path) = relative_key(&attachments, &source) else {
        return Ok(content.to_owned());
    };
    let (size, modified_secs, modified_nanos) = file_stamp(&fs::metadata(&source)?);
    let asset = if let Some(cached) = discovered.iter().find(|record| {
        record.relative_path == relative_path
            && record.size == size
            && record.modified_secs == modified_secs
            && record.modified_nanos == modified_nanos
    }) {
        cached.asset.clone()
    } else if let Some(cached) = lookup_by_path(
        connection,
        &relative_path,
        size,
        modified_secs,
        modified_nanos,
    )? {
        cached
    } else {
        let (asset, size, modified_secs, modified_nanos) = hash_file(&source)?;
        discovered.push(AssetRecord {
            relative_path,
            asset: asset.clone(),
            size,
            modified_secs,
            modified_nanos,
        });
        asset
    };
    let token = format!("{TOKEN}{}", asset.0);
    Ok(linked.map_or_else(|| token.clone(), |(label, _)| format!("{label} — {token}")))
}

pub(crate) fn decode_content(
    connection: &Connection,
    data: &Path,
    content: &str,
    direct: bool,
) -> Result<String> {
    let Some(asset) = Asset::from_content(content) else {
        if direct && !content.is_empty() {
            // Preserve external media references across devices without opening
            // an arbitrary path on the receiving device.
            return Ok(format!("{EXTERNAL}{}", hex::encode(content)));
        }
        if let Some((_, path)) = content.rsplit_once(" — ")
            && Path::new(path.trim()).starts_with(data.join("attachments"))
        {
            return Err(invalid(
                "A synced attachment needs a portable file reference.",
            ));
        }
        return Ok(content.to_owned());
    };
    let path = locate_asset(connection, data, &asset)?
        .ok_or_else(|| invalid("A synced attachment is missing."))?;
    let path = path.to_string_lossy();
    Ok(content.rsplit_once(" — ").map_or_else(
        || path.to_string(),
        |(label, _)| format!("{label} — {path}"),
    ))
}
