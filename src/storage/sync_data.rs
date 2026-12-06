use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::types::{Value, ValueRef};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params, params_from_iter};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::Repository;
use crate::domain::model::PageId;
use crate::error::Result;
use crate::sync::{Key, assets, invalid};

#[derive(Clone, Copy)]
enum Entity {
    Page = 0,
    Block = 1,
    DatabaseProperty = 2,
    PageProperty = 3,
    PageComment = 4,
}

impl Entity {
    fn table(self) -> &'static str {
        match self {
            Self::Page => "pages",
            Self::Block => "blocks",
            Self::DatabaseProperty => "database_properties",
            Self::PageProperty => "custom_page_properties",
            Self::PageComment => "page_comments",
        }
    }
}

const ENTITIES: [Entity; 5] = [
    Entity::Page,
    Entity::Block,
    Entity::DatabaseProperty,
    Entity::PageProperty,
    Entity::PageComment,
];

struct Table {
    name: &'static str,
    owner: &'static str,
    columns: &'static str,
    order: &'static str,
    references: &'static [(usize, Entity)],
}

const TABLES: [Table; 8] = [
    Table {
        name: "pages",
        owner: "id",
        columns: "id,parent_id,title,icon,favorite,trashed_by,cover,cover_image,cover_x,cover_y,sort_order,priority,created_at,updated_at,full_width",
        order: "id",
        references: &[(0, Entity::Page), (1, Entity::Page), (5, Entity::Page)],
    },
    Table {
        name: "blocks",
        owner: "page_id",
        columns: "id,page_id,position,kind,content,checked,column_group,layout_column,column_width,media_width,text_styles",
        order: "position,id",
        references: &[(0, Entity::Block), (1, Entity::Page), (6, Entity::Block)],
    },
    Table {
        name: "databases",
        owner: "page_id",
        columns: "page_id,view_mode,sort_key,sort_descending,gallery_columns,view_settings",
        order: "page_id",
        references: &[(0, Entity::Page)],
    },
    Table {
        name: "database_properties",
        owner: "database_page_id",
        columns: "id,database_page_id,name,kind,options,position",
        order: "position,id",
        references: &[(0, Entity::DatabaseProperty), (1, Entity::Page)],
    },
    Table {
        name: "page_property_values",
        owner: "page_id",
        columns: "page_id,property_id,value",
        order: "property_id",
        references: &[(0, Entity::Page), (1, Entity::DatabaseProperty)],
    },
    Table {
        name: "custom_page_properties",
        owner: "page_id",
        columns: "id,page_id,name,kind,options,position",
        order: "position,id",
        references: &[(0, Entity::PageProperty), (1, Entity::Page)],
    },
    Table {
        name: "custom_page_property_values",
        owner: "page_id",
        columns: "page_id,property_id,value",
        order: "property_id",
        references: &[(0, Entity::Page), (1, Entity::PageProperty)],
    },
    Table {
        name: "page_comments",
        owner: "page_id",
        columns: "id,page_id,body,created_at,edited_at",
        order: "created_at,id",
        references: &[(0, Entity::PageComment), (1, Entity::Page)],
    },
];

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
enum Cell {
    Null,
    Int(i64),
    Real(f64),
    Text(String),
}

impl Cell {
    fn text(&self) -> Option<&str> {
        match self {
            Self::Text(value) => Some(value),
            _ => None,
        }
    }

    fn int(&self) -> Option<i64> {
        match self {
            Self::Int(value) => Some(*value),
            _ => None,
        }
    }

    fn sql(&self) -> Value {
        match self {
            Self::Null => Value::Null,
            Self::Int(value) => Value::Integer(*value),
            Self::Real(value) => Value::Real(*value),
            Self::Text(value) => Value::Text(value.clone()),
        }
    }
}

type Row = Vec<Cell>;

#[derive(Clone, Debug, Serialize, Deserialize)]
enum BlockEntry {
    Keep(Key),
    Full(Row),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct SnapshotPatch {
    pages: Vec<Row>,
    blocks: Vec<BlockEntry>,
    databases: Vec<Row>,
    database_properties: Vec<Row>,
    page_property_values: Vec<Row>,
    custom_page_properties: Vec<Row>,
    custom_page_property_values: Vec<Row>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    comments: Vec<Row>,
}

impl SnapshotPatch {
    #[cfg(test)]
    pub(crate) fn kept_and_full_counts(&self) -> (usize, usize) {
        let kept = self
            .blocks
            .iter()
            .filter(|entry| matches!(entry, BlockEntry::Keep(_)))
            .count();
        (kept, self.blocks.len() - kept)
    }

    pub(crate) fn into_snapshot(self, base: &Snapshot) -> Result<Snapshot> {
        let mut base_blocks = HashMap::with_capacity(base.sections[1].len());
        for row in &base.sections[1] {
            if let Some(key) = row.first().and_then(Cell::text).and_then(Key::parse) {
                base_blocks.insert(key, row);
            }
        }
        let mut blocks = Vec::with_capacity(self.blocks.len());
        for entry in self.blocks {
            match entry {
                BlockEntry::Keep(key) => {
                    let row = base_blocks
                        .get(&key)
                        .ok_or_else(|| invalid("Base block missing for delta patch."))?;
                    blocks.push((*row).clone());
                }
                BlockEntry::Full(row) => blocks.push(row),
            }
        }
        Ok(Snapshot {
            comments: self.comments,
            sections: [
                self.pages,
                blocks,
                self.databases,
                self.database_properties,
                self.page_property_values,
                self.custom_page_properties,
                self.custom_page_property_values,
            ],
        })
    }
}

fn row_fingerprint(row: &Row) -> Result<u64> {
    let mut hasher = Sha256::new();
    serde_json::to_writer(&mut hasher, row).map_err(|error| invalid(error.to_string()))?;
    let digest = hasher.finalize();
    Ok(u64::from_be_bytes(
        digest[..8].try_into().expect("sha256 has 32 bytes"),
    ))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Snapshot {
    sections: [Vec<Row>; 7],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    comments: Vec<Row>,
}

impl Snapshot {
    pub(crate) fn block_count(&self) -> usize {
        self.sections[1].len()
    }

    pub(crate) fn block_fingerprints(&self) -> Result<Vec<(Key, u64)>> {
        let mut out = Vec::with_capacity(self.sections[1].len());
        for row in &self.sections[1] {
            let key = row
                .first()
                .and_then(Cell::text)
                .and_then(Key::parse)
                .ok_or_else(|| invalid("Invalid synced block identifier."))?;
            out.push((key, row_fingerprint(row)?));
        }
        Ok(out)
    }

    pub(crate) fn to_patch(&self, known_blocks: &HashMap<Key, u64>) -> Result<SnapshotPatch> {
        let mut blocks = Vec::with_capacity(self.sections[1].len());
        for row in &self.sections[1] {
            let key = row
                .first()
                .and_then(Cell::text)
                .and_then(Key::parse)
                .ok_or_else(|| invalid("Invalid synced block identifier."))?;
            let fingerprint = row_fingerprint(row)?;
            if known_blocks.get(&key) == Some(&fingerprint) {
                blocks.push(BlockEntry::Keep(key));
            } else {
                blocks.push(BlockEntry::Full(row.clone()));
            }
        }
        Ok(SnapshotPatch {
            pages: self.sections[0].clone(),
            blocks,
            databases: self.sections[2].clone(),
            database_properties: self.sections[3].clone(),
            page_property_values: self.sections[4].clone(),
            custom_page_properties: self.sections[5].clone(),
            custom_page_property_values: self.sections[6].clone(),
            comments: self.comments.clone(),
        })
    }

    pub(crate) fn key(&self) -> Result<Key> {
        self.sections[0]
            .first()
            .and_then(|row| row.first())
            .and_then(Cell::text)
            .and_then(Key::parse)
            .filter(|_| self.sections[0].len() == 1)
            .ok_or_else(|| invalid("Invalid synced page identifier."))
    }

    pub(crate) fn parent(&self) -> Option<Key> {
        self.sections[0]
            .first()?
            .get(1)?
            .text()
            .and_then(Key::parse)
    }

    pub(crate) fn title(&self) -> &str {
        self.sections[0]
            .first()
            .and_then(|row| row.get(2))
            .and_then(Cell::text)
            .unwrap_or("Untitled")
    }

    pub(crate) fn digest(&self) -> Result<String> {
        let page = self.sections[0]
            .first()
            .filter(|row| row.len() == 15)
            .ok_or_else(|| invalid("Invalid synced page data."))?;
        // Modification time is metadata and does not make a no-op edit a change.
        let mut hasher = Sha256::new();
        serde_json::to_writer(
            &mut hasher,
            &(&page[..13], &page[14..], &self.sections[1..]),
        )
        .map_err(|error| invalid(error.to_string()))?;
        if !self.comments.is_empty() {
            serde_json::to_writer(&mut hasher, &self.comments)
                .map_err(|error| invalid(error.to_string()))?;
        }
        Ok(hex::encode(hasher.finalize()))
    }

    pub(crate) fn assets(&self) -> BTreeSet<assets::Asset> {
        let cover = self.sections[0]
            .first()
            .and_then(|row| row.get(7))
            .and_then(Cell::text);
        let blocks = self.sections[1]
            .iter()
            .filter_map(|row| row.get(4).and_then(Cell::text));
        cover
            .into_iter()
            .chain(blocks)
            .filter_map(assets::Asset::from_content)
            .collect()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Version {
    pub key: Key,
    pub parent: Option<Key>,
    pub digest: Option<String>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_at: Option<i64>,
}

pub(crate) struct DeltaManifest {
    pub state_hash: String,
    pub scope_hash: String,
    pub generation: String,
    pub versions: Vec<Version>,
    pub scope_keys: Option<Vec<Key>>,
    pub offered: HashMap<Key, i64>,
}

#[derive(Default)]
pub(crate) struct SyncCache {
    generation: String,
    pages: HashMap<i64, (i64, String)>,
}

impl SyncCache {
    fn check_generation(&mut self, connection: &Connection) -> Result<()> {
        let generation: String = connection.query_row(
            "SELECT generation FROM sync_generation WHERE id=1",
            [],
            |row| row.get(0),
        )?;
        if generation != self.generation {
            self.generation = generation;
            self.pages.clear();
        }
        Ok(())
    }
}

pub(crate) struct SyncStore {
    connection: Connection,
    directory: PathBuf,
    cache: SyncCache,
    local_write_seq: u64,
    unchanged_delta: Option<((i64, u64), String, String)>,
}

impl SyncStore {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let connection = Connection::open(path)?;
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        connection.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;")?;
        Ok(Self {
            connection,
            directory: path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf(),
            cache: SyncCache::default(),
            local_write_seq: 0,
            unchanged_delta: None,
        })
    }

    pub(crate) fn change_stamp(&self) -> Result<(i64, u64)> {
        let data_version: i64 =
            self.connection
                .pragma_query_value(None, "data_version", |row| row.get(0))?;
        Ok((data_version, self.local_write_seq))
    }

    pub(crate) fn directory(&self) -> &Path {
        &self.directory
    }

    pub(crate) fn locate_asset(&self, asset: &assets::Asset) -> Result<Option<PathBuf>> {
        assets::locate_asset(&self.connection, &self.directory, asset)
    }

    pub(crate) fn record_assets(&self, records: &[assets::AssetRecord]) -> Result<()> {
        persist_discovered(&self.connection, records)
    }

    pub(crate) fn block_count_by_key(&self, key: &Key) -> Result<usize> {
        let count: Option<i64> = self
            .connection
            .query_row(
                "SELECT p.block_count FROM sync_ids i JOIN pages p ON p.id=i.local_id WHERE i.kind=0 AND i.key=?1",
                [key.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        Ok(count.unwrap_or(0).max(0) as usize)
    }

    pub(crate) fn snapshot(&self, key: &Key) -> Result<Option<Snapshot>> {
        let transaction = self.connection.unchecked_transaction()?;
        let mut discovered = Vec::new();
        let snapshot = read_by_key(&transaction, &self.directory, key, &mut discovered)?;
        transaction.commit()?;
        persist_discovered(&self.connection, &discovered)?;
        Ok(snapshot)
    }

    fn ensure_sync_seen(&mut self) -> Result<()> {
        let needs_update: bool = self.connection.query_row(
            "WITH RECURSIVE scope(id) AS (
                 SELECT page FROM sync_roots
                 UNION SELECT pages.id FROM pages JOIN scope ON pages.parent_id=scope.id
             )
             SELECT EXISTS(SELECT 1 FROM scope WHERE id NOT IN (SELECT page FROM sync_seen))
                 OR EXISTS(SELECT 1 FROM sync_seen s JOIN pages p ON p.id=s.page WHERE s.page NOT IN (SELECT id FROM scope))
                 OR EXISTS(SELECT 1 FROM sync_receipts r JOIN pages p ON p.id=r.page WHERE r.page NOT IN (SELECT id FROM scope))",
            [],
            |row| row.get(0),
        )?;
        if !needs_update {
            return Ok(());
        }
        let tx = self.connection.transaction()?;
        tx.execute(
            "DELETE FROM sync_seen WHERE page IN (SELECT id FROM pages) AND page NOT IN (
                WITH RECURSIVE scope(id) AS (
                    SELECT page FROM sync_roots
                    UNION SELECT pages.id FROM pages JOIN scope ON pages.parent_id=scope.id
                ) SELECT id FROM scope
             )",
            [],
        )?;
        tx.execute(
            "DELETE FROM sync_receipts WHERE page IN (SELECT id FROM pages) AND page NOT IN (
                WITH RECURSIVE scope(id) AS (
                    SELECT page FROM sync_roots
                    UNION SELECT pages.id FROM pages JOIN scope ON pages.parent_id=scope.id
                ) SELECT id FROM scope
             )",
            [],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO sync_seen(page)
             WITH RECURSIVE scope(id) AS (
                 SELECT page FROM sync_roots
                 UNION SELECT pages.id FROM pages JOIN scope ON pages.parent_id=scope.id
             ) SELECT id FROM scope",
            [],
        )?;
        tx.commit()?;
        self.local_write_seq = self.local_write_seq.wrapping_add(1);
        Ok(())
    }

    pub(crate) fn manifest(&mut self) -> Result<Vec<Version>> {
        self.ensure_sync_seen()?;
        // Hashing a first-time attachment can take time. Keep its read snapshot
        // separate from the short write transaction so the editor can keep saving.
        let tx = self.connection.transaction()?;
        self.cache.check_generation(&tx)?;
        let rows = {
            let mut query = tx.prepare_cached(
                "WITH RECURSIVE scope(id) AS (
                     SELECT page FROM sync_roots
                     UNION SELECT pages.id FROM pages JOIN scope ON pages.parent_id=scope.id
                 )
                 SELECT ids.local_id,ids.key,rev.revision,rev.modified_at,p.id,p.title,COALESCE(parent.key,shadow.key),d.digest
                 FROM sync_ids ids
                 JOIN sync_revisions rev ON rev.page=ids.local_id
                 LEFT JOIN pages p ON p.id=ids.local_id
                 LEFT JOIN sync_ids parent ON parent.kind=0 AND parent.local_id=p.parent_id
                 LEFT JOIN sync_unresolved missing ON missing.page=p.id AND missing.field='parent_id'
                 LEFT JOIN sync_ids shadow ON shadow.kind=0 AND shadow.local_id=missing.target
                 JOIN sync_generation g ON g.id=1
                 LEFT JOIN sync_digests d ON d.page=ids.local_id AND d.generation=g.generation AND d.revision=rev.revision
                 WHERE ids.kind=0 AND (
                   ids.local_id IN (SELECT id FROM scope) OR
                   (p.id IS NULL AND ids.local_id IN (SELECT page FROM sync_seen))
                 )",
            )?;
            query
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        Key::parse(&row.get::<_, String>(1)?),
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, Option<i64>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, Option<String>>(6)?,
                        row.get::<_, Option<String>>(7)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut versions = Vec::with_capacity(rows.len());
        let mut discovered = Vec::new();
        let mut new_digests = Vec::new();
        for (id, key, revision, modified_at, page, title, parent, db_digest) in rows {
            let key = key.ok_or_else(|| invalid("Invalid saved sync identifier."))?;
            let digest = if page.is_none() {
                None
            } else if let Some((_, cached)) = self
                .cache
                .pages
                .get(&id)
                .filter(|(known, _)| *known == revision)
            {
                Some(cached.clone())
            } else if let Some(cached) = db_digest {
                self.cache.pages.insert(id, (revision, cached.clone()));
                Some(cached)
            } else {
                let digest = read_snapshot(&tx, &self.directory, id, &mut discovered)?
                    .ok_or_else(|| invalid("Shared page disappeared."))?
                    .digest()?;
                self.cache.pages.insert(id, (revision, digest.clone()));
                new_digests.push((id, revision, digest.clone()));
                Some(digest)
            };
            versions.push(Version {
                key,
                parent: parent.as_deref().and_then(Key::parse),
                digest,
                title: title.unwrap_or_else(|| "Deleted page".into()),
                revision: Some(revision),
                modified_at: Some(modified_at),
            });
        }
        tx.commit()?;
        persist_cached(
            &self.connection,
            &self.cache.generation,
            &discovered,
            &new_digests,
        )?;
        Ok(versions)
    }

    pub(crate) fn scope_hashes(&mut self) -> Result<(String, String)> {
        self.ensure_sync_seen()?;
        let tx = self.connection.transaction()?;
        self.cache.check_generation(&tx)?;
        let entries = {
            let mut query = tx.prepare_cached(
                "WITH RECURSIVE scope(id) AS (
                     SELECT page FROM sync_roots
                     UNION SELECT pages.id FROM pages JOIN scope ON pages.parent_id=scope.id
                 )
                 SELECT ids.key,rev.revision,p.id IS NOT NULL
                 FROM sync_ids ids
                 JOIN sync_revisions rev ON rev.page=ids.local_id
                 LEFT JOIN pages p ON p.id=ids.local_id
                 WHERE ids.kind=0 AND (
                   ids.local_id IN (SELECT id FROM scope) OR
                   (p.id IS NULL AND ids.local_id IN (SELECT page FROM sync_seen))
                 )
                 ORDER BY ids.key",
            )?;
            query
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, bool>(2)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        tx.commit()?;
        Ok(compute_scope_hashes(&self.cache.generation, &entries))
    }

    pub(crate) fn sync_delta(
        &mut self,
        peer: &Key,
        known_state_hash: Option<&str>,
        known_scope_hash: Option<&str>,
    ) -> Result<DeltaManifest> {
        let stamp = self.change_stamp()?;
        if let Some((previous, state, scope)) = &self.unchanged_delta
            && *previous == stamp
            && known_state_hash == Some(state)
            && known_scope_hash == Some(scope)
        {
            return Ok(DeltaManifest {
                state_hash: state.clone(),
                scope_hash: scope.clone(),
                generation: self.cache.generation.clone(),
                versions: Vec::new(),
                scope_keys: None,
                offered: HashMap::new(),
            });
        }
        self.ensure_sync_seen()?;
        let tx = self.connection.transaction()?;
        self.cache.check_generation(&tx)?;
        let rows = {
            let mut query = tx.prepare_cached(
                "WITH RECURSIVE scope(id) AS (
                     SELECT page FROM sync_roots
                     UNION SELECT pages.id FROM pages JOIN scope ON pages.parent_id=scope.id
                 )
                 SELECT ids.local_id,ids.key,rev.revision,rev.modified_at,p.id,p.title,COALESCE(parent.key,shadow.key),d.digest
                 FROM sync_ids ids
                 JOIN sync_revisions rev ON rev.page=ids.local_id
                 LEFT JOIN pages p ON p.id=ids.local_id
                 LEFT JOIN sync_ids parent ON parent.kind=0 AND parent.local_id=p.parent_id
                 LEFT JOIN sync_unresolved missing ON missing.page=p.id AND missing.field='parent_id'
                 LEFT JOIN sync_ids shadow ON shadow.kind=0 AND shadow.local_id=missing.target
                 JOIN sync_generation g ON g.id=1
                 LEFT JOIN sync_digests d ON d.page=ids.local_id AND d.generation=g.generation AND d.revision=rev.revision
                 WHERE ids.kind=0 AND (
                   ids.local_id IN (SELECT id FROM scope) OR
                   (p.id IS NULL AND ids.local_id IN (SELECT page FROM sync_seen))
                 )
                 ORDER BY ids.key",
            )?;
            query
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, Option<i64>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, Option<String>>(6)?,
                        row.get::<_, Option<String>>(7)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut hash_entries = Vec::with_capacity(rows.len());
        let mut active_keys = Vec::new();
        for (_, raw_key, revision, _, page, _, _, _) in &rows {
            let key =
                Key::parse(raw_key).ok_or_else(|| invalid("Invalid saved sync identifier."))?;
            let exists = page.is_some();
            if exists {
                active_keys.push(key);
            }
            hash_entries.push((raw_key.as_str(), *revision, exists));
        }
        let (state_hash, scope_hash) = compute_scope_hashes(&self.cache.generation, &hash_entries);
        self.unchanged_delta = Some((stamp, state_hash.clone(), scope_hash.clone()));
        let generation = self.cache.generation.clone();
        if known_state_hash == Some(state_hash.as_str()) {
            let scope_keys = (known_scope_hash != Some(scope_hash.as_str())).then_some(active_keys);
            tx.commit()?;
            return Ok(DeltaManifest {
                state_hash,
                scope_hash,
                generation,
                versions: Vec::new(),
                scope_keys,
                offered: HashMap::new(),
            });
        }
        let receipts = receipts_in_tx(&tx, peer, &generation)?;
        let full = known_state_hash.is_none();
        let mut versions = Vec::new();
        let mut offered = HashMap::new();
        let mut discovered = Vec::new();
        let mut new_digests = Vec::new();
        for (id, raw_key, revision, modified_at, page, title, parent, db_digest) in rows {
            let key =
                Key::parse(&raw_key).ok_or_else(|| invalid("Invalid saved sync identifier."))?;
            let confirmed_same = receipts.get(&key) == Some(&revision);
            if !full && confirmed_same {
                continue;
            }
            let digest = if page.is_none() {
                None
            } else if let Some((_, cached)) = self
                .cache
                .pages
                .get(&id)
                .filter(|(known, _)| *known == revision)
            {
                Some(cached.clone())
            } else if let Some(cached) = db_digest {
                self.cache.pages.insert(id, (revision, cached.clone()));
                Some(cached)
            } else {
                let digest = read_snapshot(&tx, &self.directory, id, &mut discovered)?
                    .ok_or_else(|| invalid("Shared page disappeared."))?
                    .digest()?;
                self.cache.pages.insert(id, (revision, digest.clone()));
                new_digests.push((id, revision, digest.clone()));
                Some(digest)
            };
            if !confirmed_same {
                offered.insert(key.clone(), revision);
            }
            versions.push(Version {
                key,
                parent: parent.as_deref().and_then(Key::parse),
                digest,
                title: title.unwrap_or_else(|| "Deleted page".into()),
                revision: (!confirmed_same).then_some(revision),
                modified_at: Some(modified_at),
            });
        }
        let scope_keys = (known_scope_hash != Some(scope_hash.as_str())).then_some(active_keys);
        tx.commit()?;
        persist_cached(&self.connection, &generation, &discovered, &new_digests)?;
        Ok(DeltaManifest {
            state_hash,
            scope_hash,
            generation,
            versions,
            scope_keys,
            offered,
        })
    }

    pub(crate) fn manifest_generation(&self) -> &str {
        &self.cache.generation
    }

    pub(crate) fn receipts(&self, peer: &Key) -> Result<HashMap<Key, i64>> {
        receipts_in_tx(&self.connection, peer, self.manifest_generation())
    }

    pub(crate) fn confirm(
        &mut self,
        peer: &Key,
        generation: &str,
        versions: impl IntoIterator<Item = (Key, i64)>,
    ) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut update = tx.prepare_cached(
            "INSERT INTO sync_receipts(peer,page,generation,revision)
             SELECT ?1,i.local_id,g.generation,?4 FROM sync_ids i JOIN sync_generation g ON g.id=1
             WHERE i.kind=0 AND i.key=?2 AND g.generation=?3
             ON CONFLICT(peer,page) DO UPDATE SET generation=excluded.generation,
                 revision=CASE WHEN sync_receipts.generation=excluded.generation
                    THEN MAX(sync_receipts.revision,excluded.revision) ELSE excluded.revision END",
        )?;
        let mut count = 0usize;
        for (key, revision) in versions {
            count += update.execute(params![peer.as_str(), key.as_str(), generation, revision])?;
        }
        drop(update);
        tx.commit()?;
        if count > 0 {
            self.local_write_seq = self.local_write_seq.wrapping_add(1);
        }
        Ok(())
    }

    pub(crate) fn confirm_if_digest(
        &mut self,
        peer: &Key,
        key: &Key,
        expected_digest: Option<&str>,
    ) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.cache.check_generation(&tx)?;
        let mut discovered = Vec::new();
        let mut new_digests = Vec::new();
        let matches = if expected_digest.is_some() {
            local_digest(
                &tx,
                &self.directory,
                &mut self.cache,
                key,
                &mut discovered,
                &mut new_digests,
            )?
            .as_deref()
                == expected_digest
        } else {
            tx.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM sync_ids i JOIN pages p ON p.id=i.local_id WHERE i.kind=0 AND i.key=?1)",
                [key.as_str()],
                |row| row.get(0),
            )?
        };
        if matches {
            tx.execute(
                "INSERT INTO sync_receipts(peer,page,generation,revision)
                 SELECT ?1,i.local_id,g.generation,r.revision
                 FROM sync_ids i
                 JOIN sync_revisions r ON r.page=i.local_id
                 JOIN sync_generation g ON g.id=1
                 WHERE i.kind=0 AND i.key=?2
                 ON CONFLICT(peer,page) DO UPDATE SET
                     generation=excluded.generation,
                     revision=CASE WHEN sync_receipts.generation=excluded.generation
                         THEN MAX(sync_receipts.revision,excluded.revision) ELSE excluded.revision END",
                params![peer.as_str(), key.as_str()],
            )?;
        }
        assets::record_assets(&tx, &discovered)?;
        record_digests(&tx, &self.cache.generation, &new_digests)?;
        tx.commit()?;
        if matches {
            self.local_write_seq = self.local_write_seq.wrapping_add(1);
        }
        Ok(())
    }

    pub(crate) fn prune_tombstones(&mut self, peers: &[&str]) -> Result<usize> {
        if peers.is_empty() {
            return Ok(0);
        }
        let peers_json =
            serde_json::to_string(peers).map_err(|error| invalid(error.to_string()))?;
        let prunable: Vec<i64> = {
            let mut query = self.connection.prepare_cached(
                "SELECT s.page FROM sync_seen s
                 WHERE NOT EXISTS (SELECT 1 FROM pages p WHERE p.id=s.page)
                   AND NOT EXISTS (
                       SELECT 1 FROM json_each(?1) peer WHERE NOT EXISTS (
                           SELECT 1 FROM sync_receipts r
                           JOIN sync_revisions v ON v.page=s.page
                           JOIN sync_generation g ON g.id=1
                           WHERE r.peer=peer.value AND r.page=s.page
                             AND r.generation=g.generation AND r.revision=v.revision
                       )
                   )",
            )?;
            query
                .query_map([&peers_json], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        if prunable.is_empty() {
            return Ok(0);
        }
        let ids_json =
            serde_json::to_string(&prunable).map_err(|error| invalid(error.to_string()))?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM sync_seen WHERE page IN (SELECT value FROM json_each(?1))",
            [&ids_json],
        )?;
        tx.execute(
            "DELETE FROM sync_receipts WHERE page IN (SELECT value FROM json_each(?1))",
            [&ids_json],
        )?;
        tx.commit()?;
        self.local_write_seq = self.local_write_seq.wrapping_add(1);
        Ok(prunable.len())
    }

    pub(crate) fn forget_peer(&mut self, peer: &Key) -> Result<()> {
        self.connection
            .execute("DELETE FROM sync_receipts WHERE peer=?1", [peer.as_str()])?;
        self.local_write_seq = self.local_write_seq.wrapping_add(1);
        Ok(())
    }

    pub(crate) fn pending(&self, mobile: bool, peers: &[&str]) -> Result<HashSet<PageId>> {
        let peers = serde_json::to_string(peers).map_err(|error| invalid(error.to_string()))?;
        let roots = if mobile {
            "SELECT page FROM sync_mobile_roots UNION SELECT i.local_id FROM sync_mobile_scope c
               JOIN sync_ids i ON i.kind=0 AND i.key=c.key WHERE c.hub IN (SELECT value FROM json_each(?1))"
        } else {
            "SELECT page FROM sync_roots"
        };
        let mut query = self.connection.prepare_cached(&format!(
            "WITH RECURSIVE scope(page) AS ({roots}
                 UNION SELECT p.id FROM pages p JOIN scope s ON p.parent_id=s.page)
             SELECT s.page FROM scope s JOIN pages p ON p.id=s.page
             JOIN sync_revisions v ON v.page=s.page JOIN sync_generation g ON g.id=1
             WHERE json_array_length(?1)=0 OR EXISTS (
                 SELECT 1 FROM json_each(?1) peer WHERE NOT EXISTS (
                    SELECT 1 FROM sync_receipts r WHERE r.peer=peer.value AND r.page=s.page
                    AND r.generation=g.generation AND r.revision=v.revision))"
        ))?;
        Ok(query
            .query_map([peers], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn remember_mobile_scope(&mut self, hub: &Key, keys: &[Key]) -> Result<()> {
        let keys = serde_json::to_string(keys).map_err(|error| invalid(error.to_string()))?;
        let tx = self.connection.transaction()?;
        tx.execute(
            "DELETE FROM sync_mobile_scope WHERE hub=?1 AND key NOT IN (SELECT value FROM json_each(?2))",
            params![hub.as_str(), keys],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO sync_mobile_scope(hub,key) SELECT ?1,value FROM json_each(?2)",
            params![hub.as_str(), keys],
        )?;
        tx.commit()?;
        self.local_write_seq = self.local_write_seq.wrapping_add(1);
        Ok(())
    }

    pub(crate) fn mobile_scope(&self, hub: &Key) -> Result<Vec<Key>> {
        let mut query = self
            .connection
            .prepare_cached("SELECT key FROM sync_mobile_scope WHERE hub=?1")?;
        let rows = query.query_map([hub.as_str()], |row| row.get::<_, String>(0))?;
        rows.map(|row| Key::parse(&row?).ok_or_else(|| invalid("Invalid sync identifier.")))
            .collect()
    }

    pub(crate) fn peer_state(&mut self, hub: &Key) -> Result<Option<(String, String)>> {
        self.cache.check_generation(&self.connection)?;
        Ok(self
            .connection
            .query_row(
                "SELECT state_hash,scope_hash FROM sync_peer_state WHERE hub=?1 AND local_generation=?2",
                params![hub.as_str(), self.cache.generation.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    pub(crate) fn save_peer_state(
        &mut self,
        hub: &Key,
        state_hash: &str,
        scope_hash: &str,
    ) -> Result<()> {
        self.cache.check_generation(&self.connection)?;
        self.connection.execute(
            "INSERT INTO sync_peer_state(hub,state_hash,scope_hash,local_generation)
             VALUES(?1,?2,?3,?4)
             ON CONFLICT(hub) DO UPDATE SET
                 state_hash=excluded.state_hash,
                 scope_hash=excluded.scope_hash,
                 local_generation=excluded.local_generation",
            params![
                hub.as_str(),
                state_hash,
                scope_hash,
                self.cache.generation.as_str()
            ],
        )?;
        self.local_write_seq = self.local_write_seq.wrapping_add(1);
        Ok(())
    }

    pub(crate) fn clear_peer_state(&mut self, hub: &Key) -> Result<()> {
        self.connection
            .execute("DELETE FROM sync_peer_state WHERE hub=?1", [hub.as_str()])?;
        self.local_write_seq = self.local_write_seq.wrapping_add(1);
        Ok(())
    }

    pub(crate) fn dirty_synced_keys(&self, hub: &Key, scope_keys: &[Key]) -> Result<Vec<Key>> {
        if scope_keys.is_empty() {
            return Ok(Vec::new());
        }
        let keys_json =
            serde_json::to_string(scope_keys).map_err(|error| invalid(error.to_string()))?;
        let mut query = self.connection.prepare_cached(
            "SELECT j.value
             FROM json_each(?2) j
             LEFT JOIN sync_ids i ON i.kind=0 AND i.key=j.value
             LEFT JOIN pages p ON p.id=i.local_id
             LEFT JOIN sync_revisions v ON v.page=p.id
             JOIN sync_generation g ON g.id=1
             LEFT JOIN sync_receipts r ON r.peer=?1 AND r.page=p.id AND r.generation=g.generation
             LEFT JOIN sync_clock c ON c.hub=?1 AND c.key=j.value
             WHERE (p.id IS NOT NULL AND (r.revision IS NULL OR r.revision != v.revision))
                OR (p.id IS NULL AND c.local IS NOT NULL)",
        )?;
        let rows = query.query_map(params![hub.as_str(), keys_json], |row| {
            row.get::<_, String>(0)
        })?;
        rows.map(|row| Key::parse(&row?).ok_or_else(|| invalid("Invalid sync identifier.")))
            .collect()
    }

    pub(crate) fn local_modified_at(&self, key: &Key) -> Result<Option<i64>> {
        Ok(self
            .connection
            .query_row(
                "SELECT r.modified_at
                 FROM sync_ids i
                 JOIN sync_revisions r ON r.page=i.local_id
                 WHERE i.kind=0 AND i.key=?1",
                [key.as_str()],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub(crate) fn has_local_sync_work(&self, hub: &Key) -> Result<bool> {
        Ok(self.connection.query_row(
            "WITH RECURSIVE scope(page) AS (
                 SELECT page FROM sync_mobile_roots
                 UNION SELECT i.local_id FROM sync_mobile_scope c
                   JOIN sync_ids i ON i.kind=0 AND i.key=c.key WHERE c.hub=?1
                 UNION SELECT p.id FROM pages p JOIN scope s ON p.parent_id=s.page
             )
             SELECT EXISTS(
                 SELECT 1 FROM scope s JOIN pages p ON p.id=s.page
                 JOIN sync_revisions v ON v.page=s.page
                 JOIN sync_generation g ON g.id=1
                 WHERE NOT EXISTS (
                     SELECT 1 FROM sync_receipts r
                     WHERE r.peer=?1 AND r.page=s.page AND r.generation=g.generation AND r.revision=v.revision
                 )
             )
             OR EXISTS(
                 SELECT 1 FROM sync_mobile_scope c
                 JOIN sync_clock k ON k.hub=c.hub AND k.key=c.key
                 WHERE c.hub=?1 AND k.local IS NOT NULL
                   AND NOT EXISTS(SELECT 1 FROM sync_ids i JOIN pages p ON p.id=i.local_id WHERE i.kind=0 AND i.key=c.key)
             )",
            [hub.as_str()],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn local_version(&mut self, key: &Key) -> Result<Option<String>> {
        let tx = self.connection.unchecked_transaction()?;
        self.cache.check_generation(&tx)?;
        let mut discovered = Vec::new();
        let mut new_digests = Vec::new();
        let digest = local_digest(
            &tx,
            &self.directory,
            &mut self.cache,
            key,
            &mut discovered,
            &mut new_digests,
        )?;
        tx.commit()?;
        persist_cached(
            &self.connection,
            &self.cache.generation,
            &discovered,
            &new_digests,
        )?;
        Ok(digest)
    }

    pub(crate) fn local_roots(&self, hub: &Key) -> Result<Vec<Key>> {
        let mut query = self.connection.prepare_cached(
            "SELECT i.key FROM sync_ids i JOIN sync_mobile_roots r ON r.page=i.local_id
             WHERE i.kind=0 AND NOT EXISTS(SELECT 1 FROM sync_clock c WHERE c.hub=?1 AND c.key=i.key)",
        )?;
        let keys = query.query_map([hub.as_str()], |row| row.get::<_, String>(0))?;
        keys.map(|key| Key::parse(&key?).ok_or_else(|| invalid("Invalid sync identifier.")))
            .collect()
    }

    pub(crate) fn local_pages(&self, keys: &[Key]) -> Result<Vec<PageId>> {
        let keys = serde_json::to_string(keys).map_err(|error| invalid(error.to_string()))?;
        let mut query = self.connection.prepare_cached(
            "SELECT p.id FROM json_each(?1) j JOIN sync_ids i ON i.kind=0 AND i.key=j.value
             JOIN pages p ON p.id=i.local_id",
        )?;
        Ok(query
            .query_map([keys], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn known_pages(&self, hub: &Key) -> Result<Vec<PageId>> {
        let mut query = self.connection.prepare_cached(
            "SELECT i.local_id FROM sync_clock c JOIN sync_ids i ON i.kind=0 AND i.key=c.key
             JOIN pages p ON p.id=i.local_id WHERE c.hub=?1",
        )?;
        Ok(query
            .query_map([hub.as_str()], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn clear_phone_mark(&mut self, key: &Key) -> Result<()> {
        self.connection.execute(
            "DELETE FROM sync_mobile_roots WHERE page=(SELECT local_id FROM sync_ids WHERE kind=0 AND key=?1)",
            [key.as_str()],
        )?;
        self.local_write_seq = self.local_write_seq.wrapping_add(1);
        Ok(())
    }

    pub(crate) fn children_to_share(&self, shared_parents: &[Key], hub: &Key) -> Result<Vec<Key>> {
        let mut query = self.connection.prepare_cached(
            "WITH RECURSIVE children(id) AS (
                 SELECT i.local_id FROM sync_ids i JOIN json_each(?1) j ON j.value=i.key WHERE i.kind=0
                 UNION SELECT p.id FROM pages p JOIN children c ON p.parent_id=c.id
             )
             SELECT i.key FROM children c JOIN pages p ON p.id=c.id
             JOIN sync_ids i ON i.kind=0 AND i.local_id=c.id
             WHERE NOT EXISTS(SELECT 1 FROM sync_clock b WHERE b.hub=?2 AND b.key=i.key)",
        )?;
        let parents =
            serde_json::to_string(shared_parents).map_err(|error| invalid(error.to_string()))?;
        let keys = query.query_map(params![parents, hub.as_str()], |row| {
            row.get::<_, String>(0)
        })?;
        keys.map(|key| Key::parse(&key?).ok_or_else(|| invalid("Invalid sync identifier.")))
            .collect()
    }

    pub(crate) fn baseline(
        &self,
        hub: &Key,
        key: &Key,
    ) -> Result<Option<(Option<String>, Option<String>)>> {
        Ok(self
            .connection
            .query_row(
                "SELECT local,remote FROM sync_clock WHERE hub=?1 AND key=?2",
                params![hub.as_str(), key.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    pub(crate) fn remember(
        &mut self,
        hub: &Key,
        key: &Key,
        local: Option<&str>,
        remote: Option<&str>,
    ) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.cache.check_generation(&tx)?;
        let mut discovered = Vec::new();
        let mut new_digests = Vec::new();
        if local_digest(
            &tx,
            &self.directory,
            &mut self.cache,
            key,
            &mut discovered,
            &mut new_digests,
        )?
        .as_deref()
            == local
        {
            tx.execute(
                "INSERT OR REPLACE INTO sync_receipts(peer,page,generation,revision)
                 SELECT ?1,i.local_id,g.generation,r.revision FROM sync_ids i
                 JOIN sync_revisions r ON r.page=i.local_id JOIN sync_generation g ON g.id=1
                 WHERE i.kind=0 AND i.key=?2",
                params![hub.as_str(), key.as_str()],
            )?;
        }
        assets::record_assets(&tx, &discovered)?;
        record_digests(&tx, &self.cache.generation, &new_digests)?;
        tx.execute(
            "INSERT INTO sync_clock(hub,key,local,remote) VALUES(?1,?2,?3,?4)
             ON CONFLICT(hub,key) DO UPDATE SET local=excluded.local,remote=excluded.remote",
            params![hub.as_str(), key.as_str(), local, remote],
        )?;
        tx.commit()?;
        self.local_write_seq = self.local_write_seq.wrapping_add(1);
        Ok(())
    }

    pub(crate) fn needs_receipt(&self, hub: &Key, key: &Key) -> Result<bool> {
        Ok(self.connection.query_row(
            "SELECT NOT EXISTS (
                 SELECT 1 FROM sync_ids i JOIN sync_revisions v ON v.page=i.local_id
                 JOIN sync_generation g ON g.id=1 JOIN sync_receipts r ON r.page=i.local_id
                 WHERE i.kind=0 AND i.key=?2 AND r.peer=?1
                   AND r.generation=g.generation AND r.revision=v.revision)",
            params![hub.as_str(), key.as_str()],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn allowed(&self, key: &Key) -> Result<bool> {
        allowed(&self.connection, key)
    }

    pub(crate) fn marks(&self, mobile: bool) -> Result<Vec<PageId>> {
        let table = if mobile {
            "sync_mobile_roots"
        } else {
            "sync_roots"
        };
        let mut statement = self
            .connection
            .prepare(&format!("SELECT page FROM {table}"))?;
        Ok(statement
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn mark(&mut self, mobile: bool, page: PageId, use_sync: bool) -> Result<()> {
        let table = if mobile {
            "sync_mobile_roots"
        } else {
            "sync_roots"
        };
        if use_sync {
            self.connection.execute(
                &format!("INSERT OR IGNORE INTO {table}(page) SELECT id FROM pages WHERE id=?1"),
                [page],
            )?;
        } else {
            let tx = self.connection.transaction()?;
            tx.execute(&format!("DELETE FROM {table} WHERE page=?1"), [page])?;
            if !mobile {
                tx.execute(
                    "WITH RECURSIVE scope(id) AS (
                        SELECT page FROM sync_roots
                        UNION SELECT pages.id FROM pages JOIN scope ON pages.parent_id=scope.id
                    ) DELETE FROM sync_seen WHERE page IN (SELECT id FROM pages)
                      AND page NOT IN (SELECT id FROM scope)",
                    [],
                )?;
                tx.execute(
                    "WITH RECURSIVE scope(id) AS (
                        SELECT page FROM sync_roots
                        UNION SELECT pages.id FROM pages JOIN scope ON pages.parent_id=scope.id
                    ) DELETE FROM sync_receipts WHERE page IN (SELECT id FROM pages)
                      AND page NOT IN (SELECT id FROM scope)",
                    [],
                )?;
            }
            tx.commit()?;
        }
        self.local_write_seq = self.local_write_seq.wrapping_add(1);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn connection_for_test_count_orphaned_seen(&self) -> i64 {
        self.connection
            .query_row(
                "SELECT count(*) FROM sync_seen s WHERE NOT EXISTS(SELECT 1 FROM pages p WHERE p.id=s.page)",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }
}

fn receipts_in_tx(
    connection: &Connection,
    peer: &Key,
    generation: &str,
) -> Result<HashMap<Key, i64>> {
    let mut query = connection.prepare_cached(
        "SELECT i.key,r.revision FROM sync_receipts r JOIN sync_ids i ON i.kind=0 AND i.local_id=r.page
         WHERE r.peer=?1 AND r.generation=?2",
    )?;
    let rows = query.query_map(params![peer.as_str(), generation], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
    })?;
    rows.map(|row| {
        let (key, revision) = row?;
        Ok((
            Key::parse(&key).ok_or_else(|| invalid("Invalid saved sync identifier."))?,
            revision,
        ))
    })
    .collect()
}

fn compute_scope_hashes<S: AsRef<str>>(
    generation: &str,
    entries: &[(S, i64, bool)],
) -> (String, String) {
    let mut state_hasher = Sha256::new();
    let mut scope_hasher = Sha256::new();
    state_hasher.update(generation.as_bytes());
    state_hasher.update(b"\0");
    for (key, revision, exists) in entries {
        let key = key.as_ref();
        state_hasher.update(key.as_bytes());
        state_hasher.update(b":");
        state_hasher.update(revision.to_be_bytes());
        state_hasher.update([u8::from(*exists)]);
        state_hasher.update(b";");
        if *exists {
            scope_hasher.update(key.as_bytes());
            scope_hasher.update(b";");
        }
    }
    (
        hex::encode(state_hasher.finalize()),
        hex::encode(scope_hasher.finalize()),
    )
}

fn allowed(connection: &Connection, key: &Key) -> Result<bool> {
    Ok(connection.query_row(
        "WITH RECURSIVE parents(id) AS (
            SELECT local_id FROM sync_ids WHERE kind=0 AND key=?1
            UNION SELECT p.parent_id FROM pages p JOIN parents c ON p.id=c.id WHERE p.parent_id IS NOT NULL
         ) SELECT EXISTS(SELECT 1 FROM parents JOIN sync_roots ON sync_roots.page=parents.id)
           OR EXISTS(SELECT 1 FROM sync_ids i JOIN sync_seen s ON s.page=i.local_id
              WHERE i.kind=0 AND i.key=?1 AND NOT EXISTS(SELECT 1 FROM pages WHERE id=i.local_id))",
        [key.as_str()], |row| row.get(0),
    )?)
}

pub(super) fn initialize(connection: &Connection) -> Result<()> {
    let initialized = connection
        .query_row(
            "SELECT value FROM settings WHERE key='sync_init_version'",
            [],
            |row| row.get::<_, String>(0),
        )
        .ok()
        .is_some_and(|value| value == "4");
    if initialized {
        return Ok(());
    }
    // Triggers live alongside the app schema so all editing paths, including undo and imports,
    // invalidate the same per-page revision within the editing transaction.
    let tx = connection.unchecked_transaction()?;
    tx.execute_batch(include_str!("sync_schema.sql"))?;
    let has_modified_at = {
        let mut columns = tx.prepare("PRAGMA table_info(sync_revisions)")?;
        let names = columns
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        names.iter().any(|name| name == "modified_at")
    };
    if !has_modified_at {
        tx.execute(
            "ALTER TABLE sync_revisions ADD COLUMN modified_at INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    for entity in ENTITIES {
        let table = entity.table();
        let kind = entity as i32;
        tx.execute_batch(&format!(
            "INSERT OR IGNORE INTO sync_ids(kind,local_id) SELECT {kind},id FROM {table} WHERE id NOT IN
                (SELECT local_id FROM sync_ids WHERE kind={kind});
             CREATE TRIGGER IF NOT EXISTS sync_identity_{table} AFTER INSERT ON {table} BEGIN
                INSERT OR IGNORE INTO sync_ids(kind,local_id) VALUES({kind},new.id);
             END;"
        ))?;
    }
    tx.execute_batch(
        "INSERT OR IGNORE INTO sync_revisions(page,modified_at)
         SELECT id,updated_at*1000 FROM pages WHERE id NOT IN (SELECT page FROM sync_revisions);
         UPDATE sync_revisions
         SET modified_at=COALESCE((SELECT updated_at*1000 FROM pages WHERE pages.id=sync_revisions.page),0)
         WHERE modified_at=0;
         DROP TABLE IF EXISTS sync_conflicts;
         CREATE TRIGGER IF NOT EXISTS sync_parent_edit AFTER UPDATE OF parent_id ON pages
         WHEN new.parent_id IS NOT old.parent_id BEGIN
             DELETE FROM sync_unresolved WHERE page=new.id AND field='parent_id';
         END;
         CREATE TRIGGER IF NOT EXISTS sync_trash_edit AFTER UPDATE OF trashed_by ON pages
         WHEN new.trashed_by IS NOT old.trashed_by BEGIN
             DELETE FROM sync_unresolved WHERE page=new.id AND field='trashed_by';
         END;",
    )?;
    for table in &TABLES {
        for (operation, timing) in [("INSERT", "new"), ("DELETE", "old"), ("UPDATE", "new")] {
            let table_name = table.name;
            let owner = table.owner;
            let touch = |row: &str| {
                format!(
                    "INSERT INTO sync_revisions(page,modified_at) VALUES({row}.{owner},CAST(ROUND(unixepoch('subsec')*1000) AS INTEGER))
                 ON CONFLICT(page) DO UPDATE SET revision=revision+1,modified_at=excluded.modified_at;"
                )
            };
            let extra = if operation == "UPDATE" && table_name != "pages" {
                touch("old")
            } else {
                String::new()
            };
            tx.execute_batch(&format!(
                "DROP TRIGGER IF EXISTS sync_dirty_{table_name}_{operation};
                 CREATE TRIGGER sync_dirty_{table_name}_{operation}
                 AFTER {operation} ON {table_name} BEGIN {} {extra} END;",
                touch(timing),
            ))?;
        }
    }
    let _ = tx.execute(
        "INSERT OR REPLACE INTO settings(key,value) VALUES('sync_init_version','4')",
        [],
    );
    tx.commit()?;
    Ok(())
}

fn identity(connection: &Connection, entity: Entity, id: i64) -> Result<Cell> {
    Ok(connection
        .query_row(
            "SELECT key FROM sync_ids WHERE kind=?1 AND local_id=?2",
            params![entity as i32, id],
            |row| row.get::<_, String>(0).map(Cell::Text),
        )
        .optional()?
        .unwrap_or(Cell::Null))
}

fn local_id(connection: &Connection, entity: Entity, key: &str) -> Result<Option<i64>> {
    Ok(connection
        .query_row(
            "SELECT local_id FROM sync_ids WHERE kind=?1 AND key=?2",
            params![entity as i32, key],
            |row| row.get(0),
        )
        .optional()?)
}

fn reserve_id(connection: &Connection, entity: Entity, key: &str) -> Result<i64> {
    if Key::parse(key).is_none() {
        return Err(invalid("Invalid synced reference."));
    }
    if let Some(id) = local_id(connection, entity, key)? {
        return Ok(id);
    }
    let table = entity.table();
    connection.execute(
        "INSERT INTO sqlite_sequence(name,seq) SELECT ?1,0 WHERE NOT EXISTS(SELECT 1 FROM sqlite_sequence WHERE name=?1)",
        [table],
    )?;
    let id: i64 = connection.query_row(
        "UPDATE sqlite_sequence SET seq=seq+1 WHERE name=?1 RETURNING seq",
        [table],
        |row| row.get(0),
    )?;
    connection.execute(
        "INSERT INTO sync_ids(kind,local_id,key) VALUES(?1,?2,?3)",
        params![entity as i32, id, key],
    )?;
    Ok(id)
}

fn persist_discovered(connection: &Connection, records: &[assets::AssetRecord]) -> Result<()> {
    if records.is_empty() {
        return Ok(());
    }
    let tx = connection.unchecked_transaction()?;
    assets::record_assets(&tx, records)?;
    tx.commit()?;
    Ok(())
}

fn record_digests(
    connection: &Connection,
    generation: &str,
    digests: &[(i64, i64, String)],
) -> Result<()> {
    if digests.is_empty() {
        return Ok(());
    }
    let mut statement = connection.prepare_cached(
        "INSERT INTO sync_digests(page,generation,revision,digest)
         SELECT ?1,?2,?3,?4 WHERE EXISTS(SELECT 1 FROM pages WHERE id=?1)
         ON CONFLICT(page) DO UPDATE SET
             generation=excluded.generation,
             revision=excluded.revision,
             digest=excluded.digest",
    )?;
    for (page, revision, digest) in digests {
        statement.execute(params![page, generation, revision, digest])?;
    }
    Ok(())
}

fn persist_cached(
    connection: &Connection,
    generation: &str,
    records: &[assets::AssetRecord],
    digests: &[(i64, i64, String)],
) -> Result<()> {
    if records.is_empty() && digests.is_empty() {
        return Ok(());
    }
    let tx = connection.unchecked_transaction()?;
    assets::record_assets(&tx, records)?;
    record_digests(&tx, generation, digests)?;
    tx.commit()?;
    Ok(())
}

fn read_by_key(
    connection: &Connection,
    directory: &Path,
    key: &Key,
    discovered: &mut Vec<assets::AssetRecord>,
) -> Result<Option<Snapshot>> {
    if let Some(id) = local_id(connection, Entity::Page, key.as_str())? {
        read_snapshot(connection, directory, id, discovered)
    } else {
        Ok(None)
    }
}

fn local_digest(
    connection: &Connection,
    directory: &Path,
    cache: &mut SyncCache,
    key: &Key,
    discovered: &mut Vec<assets::AssetRecord>,
    new_digests: &mut Vec<(i64, i64, String)>,
) -> Result<Option<String>> {
    let row: Option<(i64, i64, Option<String>)> = connection
        .query_row(
            "SELECT p.id,r.revision,d.digest
             FROM sync_ids i
             JOIN pages p ON p.id=i.local_id
             JOIN sync_revisions r ON r.page=p.id
             LEFT JOIN sync_digests d ON d.page=p.id AND d.generation=?2 AND d.revision=r.revision
             WHERE i.kind=0 AND i.key=?1",
            params![key.as_str(), cache.generation.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((id, revision, db_digest)) = row else {
        return Ok(None);
    };
    if let Some((_, digest)) = cache.pages.get(&id).filter(|(old, _)| *old == revision) {
        return Ok(Some(digest.clone()));
    }
    if let Some(digest) = db_digest {
        cache.pages.insert(id, (revision, digest.clone()));
        return Ok(Some(digest));
    }
    let digest = read_snapshot(connection, directory, id, discovered)?
        .ok_or_else(|| invalid("Synced page disappeared."))?
        .digest()?;
    cache.pages.insert(id, (revision, digest.clone()));
    new_digests.push((id, revision, digest.clone()));
    Ok(Some(digest))
}

fn read_snapshot(
    connection: &Connection,
    data: &Path,
    id: i64,
    discovered: &mut Vec<assets::AssetRecord>,
) -> Result<Option<Snapshot>> {
    let mut sections: [Vec<Row>; 7] = std::array::from_fn(|_| Vec::new());
    let mut comments = Vec::new();
    let rows = sections.iter_mut().chain(std::iter::once(&mut comments));
    for (index, (table, section)) in TABLES.iter().zip(rows).enumerate() {
        let sql = if index == 4 {
            "SELECT page_id,property_id,value FROM page_property_values WHERE page_id=?1
             UNION ALL SELECT page_id,property_id,value FROM sync_pending_values WHERE page_id=?1
             ORDER BY property_id"
                .to_owned()
        } else {
            format!(
                "SELECT {} FROM {} WHERE {}=?1 ORDER BY {}",
                table.columns, table.name, table.owner, table.order
            )
        };
        let mut statement = connection.prepare_cached(&sql)?;
        let count = statement.column_count();
        let mut cursor = statement.query([id])?;
        while let Some(result) = cursor.next()? {
            let mut row = Vec::with_capacity(count);
            for column in 0..count {
                row.push(match result.get_ref(column)? {
                    ValueRef::Null => Cell::Null,
                    ValueRef::Integer(value) => Cell::Int(value),
                    ValueRef::Real(value) => Cell::Real(value),
                    ValueRef::Text(_) => Cell::Text(result.get(column)?),
                    ValueRef::Blob(_) => {
                        return Err(invalid("Unsupported SQLite value in synced page."));
                    }
                });
            }
            if index == 0 {
                for (column, field) in [(1, "parent_id"), (5, "trashed_by")] {
                    if let Some(target) = connection
                        .query_row(
                            "SELECT target FROM sync_unresolved WHERE page=?1 AND field=?2",
                            params![id, field],
                            |row| row.get::<_, i64>(0),
                        )
                        .optional()?
                    {
                        row[column] = Cell::Int(target);
                    }
                }
            }
            for &(column, entity) in table.references {
                if let Some(local) = row[column].int() {
                    row[column] = identity(connection, entity, local)?;
                }
            }
            transform_special(connection, data, index, &mut row, true, Some(discovered))?;
            section.push(row);
        }
        if index == 0 && section.is_empty() {
            return Ok(None);
        }
        // Local numeric IDs can be allocated in a different order on each device.
        match index {
            1 | 3 | 5 => section.sort_by(|a, b| {
                let position = if index == 1 { 2 } else { 5 };
                a[position]
                    .int()
                    .cmp(&b[position].int())
                    .then(a[0].text().cmp(&b[0].text()))
            }),
            4 | 6 => section.sort_by(|a, b| a[1].text().cmp(&b[1].text())),
            7 => section.sort_by(|a, b| {
                a[3].int()
                    .cmp(&b[3].int())
                    .then(a[0].text().cmp(&b[0].text()))
            }),
            _ => {}
        }
    }
    Ok(Some(Snapshot { sections, comments }))
}

fn transform_special(
    connection: &Connection,
    data: &Path,
    index: usize,
    row: &mut Row,
    sending: bool,
    mut discovered: Option<&mut Vec<assets::AssetRecord>>,
) -> Result<()> {
    let remap = |text: &str, entity| -> Result<Option<String>> {
        if sending {
            Ok(match text.parse().ok() {
                Some(id) => identity(connection, entity, id)?.text().map(str::to_owned),
                None => None,
            })
        } else {
            Ok(Key::parse(text)
                .map(|key| reserve_id(connection, entity, key.as_str()))
                .transpose()?
                .map(|id| id.to_string()))
        }
    };
    let mut media = |text: &str, direct| {
        if sending {
            let mut local = Vec::new();
            let target = discovered.as_deref_mut().unwrap_or(&mut local);
            assets::encode_content(connection, data, text, direct, target)
        } else {
            assets::decode_content(connection, data, text, direct)
        }
    };
    match index {
        0 => {
            if let Some(path) = row[7].text() {
                row[7] = Cell::Text(media(path, true)?);
            }
        }
        1 => {
            let kind = row[3]
                .text()
                .ok_or_else(|| invalid("Invalid block type."))?;
            let content = row[4]
                .text()
                .ok_or_else(|| invalid("Invalid block content."))?;
            row[4] = Cell::Text(match kind {
                "database" | "page_link" => {
                    remap(content, Entity::Page)?.unwrap_or_else(|| content.to_owned())
                }
                "image" | "video" | "text" => media(content, kind != "text")?,
                _ => content.to_owned(),
            });
        }
        2 => {
            if let Some(sort_key) = row[2].text()
                && let Some(mapped) = remap(sort_key, Entity::DatabaseProperty)?
            {
                row[2] = Cell::Text(mapped);
            }
            let raw = row[5]
                .text()
                .ok_or_else(|| invalid("Invalid database view settings."))?;
            let mut settings: serde_json::Value =
                serde_json::from_str(raw).map_err(|error| invalid(error.to_string()))?;
            for field in [
                "gallery_visible_properties",
                "table_visible_properties",
                "table_column_order",
                "board_visible_properties",
            ] {
                if let Some(values) = settings
                    .get_mut(field)
                    .and_then(serde_json::Value::as_array_mut)
                {
                    for value in values.iter_mut() {
                        let id = value
                            .as_i64()
                            .map(|id| id.to_string())
                            .or_else(|| value.as_str().map(str::to_owned));
                        if let Some(id) = id
                            && let Some(mapped) = remap(&id, Entity::DatabaseProperty)?
                        {
                            *value = if sending {
                                mapped.into()
                            } else {
                                mapped
                                    .parse::<i64>()
                                    .map_err(|error| invalid(error.to_string()))?
                                    .into()
                            };
                        }
                    }
                }
            }
            for field in ["table_column_widths", "table_column_calculations"] {
                if let Some(map) = settings
                    .get_mut(field)
                    .and_then(serde_json::Value::as_object_mut)
                {
                    for (id, value) in std::mem::take(map) {
                        map.insert(remap(&id, Entity::DatabaseProperty)?.unwrap_or(id), value);
                    }
                }
            }
            row[5] = Cell::Text(
                serde_json::to_string(&settings).map_err(|error| invalid(error.to_string()))?,
            );
        }
        _ => {}
    }
    Ok(())
}

pub(crate) struct Update {
    pub key: Key,
    pub expected: Option<String>,
    pub snapshot: Option<Snapshot>,
    pub modified_at: Option<i64>,
    pub host: bool,
    pub new_root: bool,
}

pub(crate) struct Applied {
    pub digest: Option<String>,
    pub changed: Option<PageId>,
    pub stale: bool,
    pub error: Option<String>,
}

pub(crate) struct AppliedBatch {
    pub results: Vec<Applied>,
    pub pages: Option<Vec<crate::domain::model::Page>>,
}

enum ApplyOutcome {
    Done(Applied),
    Written { id: i64, key: Key },
}

fn apply_one_in_tx(
    sp: &rusqlite::Savepoint<'_>,
    data: &Path,
    generation: &str,
    update: Update,
) -> Result<ApplyOutcome> {
    let info: Option<(i64, bool, Option<i64>, Option<String>)> = sp
        .query_row(
            "SELECT i.local_id, p.id IS NOT NULL, r.revision, d.digest
             FROM sync_ids i
             LEFT JOIN pages p ON p.id=i.local_id
             LEFT JOIN sync_revisions r ON r.page=p.id
             LEFT JOIN sync_digests d ON d.page=p.id AND d.generation=?2 AND d.revision=r.revision
             WHERE i.kind=0 AND i.key=?1",
            params![update.key.as_str(), generation],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let before_exists = info.as_ref().is_some_and(|(_, exists, _, _)| *exists);
    let current = if !before_exists {
        None
    } else if let Some((_, _, _, Some(cached))) = &info {
        Some(cached.clone())
    } else {
        let mut before_discovered = Vec::new();
        let before = read_by_key(sp, data, &update.key, &mut before_discovered)?;
        assets::record_assets(sp, &before_discovered)?;
        let digest = before.as_ref().map(Snapshot::digest).transpose()?;
        if let (Some((id, _, Some(rev), _)), Some(d)) = (&info, &digest) {
            record_digests(sp, generation, &[(*id, *rev, d.clone())])?;
        }
        digest
    };
    if update.host && !allowed(sp, &update.key)? {
        let is_new = info.is_none() || !before_exists && current == update.expected;
        let allowed_parent =
            if let Some(parent) = update.snapshot.as_ref().and_then(Snapshot::parent) {
                allowed(sp, &parent)?
                    && local_id(sp, Entity::Page, parent.as_str())?.is_some_and(|parent| {
                        sp.query_row(
                            "SELECT EXISTS(SELECT 1 FROM pages WHERE id=?1)",
                            [parent],
                            |r| r.get(0),
                        )
                        .unwrap_or(false)
                    })
            } else {
                false
            };
        if !is_new || update.snapshot.is_none() || !(update.new_root || allowed_parent) {
            return Err(invalid("This page is outside the computer's sync scope."));
        }
    }
    if current != update.expected {
        return Ok(ApplyOutcome::Done(Applied {
            digest: current,
            changed: None,
            stale: true,
            error: None,
        }));
    }
    if current == update.snapshot.as_ref().map(Snapshot::digest).transpose()? {
        return Ok(ApplyOutcome::Done(Applied {
            digest: current,
            changed: None,
            stale: false,
            error: None,
        }));
    }
    let id = reserve_id(sp, Entity::Page, update.key.as_str())?;
    if let Some(snapshot) = update.snapshot {
        if snapshot.key()? != update.key {
            return Err(invalid("Sync page identifier mismatch."));
        }
        let rev_before: Option<i64> = sp
            .query_row(
                "SELECT revision FROM sync_revisions WHERE page=?1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        write_snapshot(sp, data, id, snapshot, update.host)?;
        let rev_after: Option<i64> = sp
            .query_row(
                "SELECT revision FROM sync_revisions WHERE page=?1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        if rev_after == rev_before {
            sp.execute(
                "INSERT INTO sync_revisions(page,modified_at)
                 VALUES(?1,CAST(ROUND(unixepoch('subsec')*1000) AS INTEGER))
                 ON CONFLICT(page) DO UPDATE SET revision=revision+1,modified_at=excluded.modified_at",
                [id],
            )?;
        }
        if update.host && update.new_root {
            sp.execute("INSERT OR IGNORE INTO sync_roots(page) VALUES(?1)", [id])?;
        }
        if update.host && allowed(sp, &update.key)? {
            sp.execute("INSERT OR IGNORE INTO sync_seen(page) VALUES(?1)", [id])?;
        }
        Ok(ApplyOutcome::Written {
            id,
            key: update.key,
        })
    } else {
        sp.execute("DELETE FROM pages WHERE id=?1", [id])?;
        if let Some(modified_at) = update.modified_at {
            sp.execute(
                "INSERT INTO sync_revisions(page,modified_at) VALUES(?1,?2)
                 ON CONFLICT(page) DO UPDATE SET modified_at=excluded.modified_at",
                params![id, modified_at],
            )?;
        }
        Ok(ApplyOutcome::Done(Applied {
            digest: None,
            changed: Some(id),
            stale: false,
            error: None,
        }))
    }
}

impl Repository {
    #[cfg(test)]
    pub(crate) fn apply_sync(&mut self, data: &Path, update: Update) -> Result<Applied> {
        let batch = self.apply_sync_batch(data, vec![update])?;
        let applied = batch
            .results
            .into_iter()
            .next()
            .ok_or_else(|| invalid("Missing sync apply result."))?;
        if let Some(error) = applied.error {
            return Err(invalid(error));
        }
        Ok(applied)
    }

    pub(crate) fn apply_sync_batch(
        &mut self,
        data: &Path,
        updates: Vec<Update>,
    ) -> Result<AppliedBatch> {
        let mut tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let generation: String = tx.query_row(
            "SELECT generation FROM sync_generation WHERE id=1",
            [],
            |row| row.get(0),
        )?;
        let mut results = Vec::with_capacity(updates.len());
        let mut written_pages = Vec::new();
        for update in updates {
            let modified_at = update.modified_at;
            let sp = tx.savepoint()?;
            match apply_one_in_tx(&sp, data, &generation, update) {
                Ok(ApplyOutcome::Done(applied)) => {
                    sp.commit()?;
                    results.push(applied);
                }
                Ok(ApplyOutcome::Written { id, key }) => {
                    sp.commit()?;
                    written_pages.push((results.len(), id, key, modified_at));
                    results.push(Applied {
                        digest: None,
                        changed: Some(id),
                        stale: false,
                        error: None,
                    });
                }
                Err(error) => {
                    drop(sp);
                    results.push(Applied {
                        digest: None,
                        changed: None,
                        stale: false,
                        error: Some(error.to_string()),
                    });
                }
            }
        }
        let moved = if written_pages.is_empty() {
            Vec::new()
        } else {
            let moved = super::organize_database_attachments_in_tx(&tx, data)?;
            let mut saved_discovered = Vec::new();
            let mut new_digests = Vec::new();
            for (result_index, id, key, modified_at) in written_pages {
                if let Some(modified_at) = modified_at {
                    tx.execute(
                        "UPDATE sync_revisions SET modified_at=?1 WHERE page=?2",
                        params![modified_at, id],
                    )?;
                }
                let digest = read_by_key(&tx, data, &key, &mut saved_discovered)?
                    .map(|saved| saved.digest())
                    .transpose()?;
                if let Some(digest) = &digest {
                    let rev: i64 = tx.query_row(
                        "SELECT revision FROM sync_revisions WHERE page=?1",
                        [id],
                        |row| row.get(0),
                    )?;
                    new_digests.push((id, rev, digest.clone()));
                }
                results[result_index].digest = digest;
            }
            assets::record_assets(&tx, &saved_discovered)?;
            record_digests(&tx, &generation, &new_digests)?;
            moved
        };
        tx.commit()?;
        if !moved.is_empty() {
            super::cleanup_moved_attachments(&self.connection, data, &moved)?;
        }
        let pages = if results.iter().any(|result| result.changed.is_some()) {
            Some(self.list_pages()?)
        } else {
            None
        };
        Ok(AppliedBatch { results, pages })
    }
}

fn write_snapshot(
    connection: &Connection,
    data: &Path,
    id: i64,
    snapshot: Snapshot,
    host: bool,
) -> Result<()> {
    let sections = snapshot
        .sections
        .into_iter()
        .chain(std::iter::once(snapshot.comments));
    for (index, (spec, records)) in TABLES.iter().zip(sections).enumerate() {
        let columns: Vec<_> = spec.columns.split(',').collect();
        let owner = columns
            .iter()
            .position(|column| *column == spec.owner)
            .expect("sync table must include its owner field");
        let key_columns = if matches!(index, 4 | 6) {
            &columns[..2]
        } else {
            &columns[..1]
        };
        let mut rows = Vec::with_capacity(records.len());
        let mut unresolved = Vec::new();
        for mut row in records {
            if row.len() != columns.len() {
                return Err(invalid("Invalid synced row."));
            }
            for &(column, entity) in spec.references {
                row[column] = match &row[column] {
                    Cell::Text(key) => Cell::Int(reserve_id(connection, entity, key)?),
                    Cell::Null => Cell::Null,
                    _ => return Err(invalid("Invalid synced row reference.")),
                };
            }
            if row[owner].int() != Some(id) {
                return Err(invalid("The synced row belongs to another page."));
            }
            if index == 0 {
                for (column, field) in [(1, "parent_id"), (5, "trashed_by")] {
                    if let Some(target) = row[column].int()
                        && target != id
                        && !connection.query_row(
                            "SELECT EXISTS(SELECT 1 FROM pages WHERE id=?1)",
                            [target],
                            |row| row.get(0),
                        )?
                    {
                        unresolved.push((field, target));
                        row[column] = if field == "trashed_by" {
                            Cell::Int(id)
                        } else {
                            Cell::Null
                        };
                    }
                }
                if let Some(parent) = row[1].int()
                    && would_cycle(connection, id, parent)?
                {
                    return Err(invalid("A synced page move would create a folder cycle."));
                }
            }
            if matches!(index, 1 | 3 | 5 | 7) {
                let row_id = row[0]
                    .int()
                    .ok_or_else(|| invalid("Missing synced row identifier."))?;
                let actual_owner: Option<i64> = connection
                    .query_row(
                        &format!("SELECT {} FROM {} WHERE id=?1", spec.owner, spec.name),
                        [row_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if let Some(actual) = actual_owner.filter(|owner| *owner != id) {
                    if index != 1 {
                        return Err(invalid("The synced entry belongs to another page."));
                    }
                    if host
                        && let Some(key) = identity(connection, Entity::Page, actual)?
                            .text()
                            .and_then(Key::parse)
                        && !allowed(connection, &key)?
                    {
                        return Err(invalid("The synced block belongs to an unshared page."));
                    }
                }
                // Blocks can be moved between pages. The source's next snapshot removes its
                // old reference, and a block keeps its identity wherever it moves.
            }
            transform_special(connection, data, index, &mut row, false, None)?;
            rows.push(row);
        }

        let key_index = if matches!(index, 4 | 6) { 1 } else { 0 };
        let keys = rows
            .iter()
            .map(|row| {
                row[key_index]
                    .int()
                    .ok_or_else(|| invalid("Invalid synced key."))
            })
            .collect::<Result<Vec<_>>>()?;
        // Comment updates never delete comments. This also protects comments when receiving
        // snapshots from a peer that does not include the comments field.
        if index != 0 && index != 7 {
            let keep = serde_json::to_string(&keys).map_err(|error| invalid(error.to_string()))?;
            connection.execute(
                &format!(
                    "DELETE FROM {} WHERE {}=?1 AND {} NOT IN (SELECT value FROM json_each(?2))",
                    spec.name, spec.owner, columns[key_index]
                ),
                params![id, keep],
            )?;
        }
        if index == 4 {
            connection.execute("DELETE FROM sync_pending_values WHERE page_id=?1", [id])?;
        }
        if matches!(index, 3 | 5) {
            // Hold existing property IDs and record values through name swaps,
            // skipping the temporary rename when names are unchanged and non-colliding.
            let existing_names: HashMap<i64, String> = {
                let mut query = connection.prepare_cached(&format!(
                    "SELECT id,name FROM {} WHERE {}=?1",
                    spec.name, spec.owner
                ))?;
                query
                    .query_map([id], |row| {
                        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                    })?
                    .collect::<rusqlite::Result<_>>()?
            };
            let needs_scramble = rows.iter().any(|row| {
                let Some(row_id) = row[0].int() else {
                    return true;
                };
                let Some(name) = row[2].text() else {
                    return true;
                };
                match existing_names.get(&row_id) {
                    Some(existing) => existing != name,
                    None => existing_names.values().any(|existing| existing == name),
                }
            });
            if needs_scramble {
                connection.execute(
                    &format!(
                        "UPDATE {} SET name=char(0)||hex(randomblob(16)) WHERE {}=?1",
                        spec.name, spec.owner
                    ),
                    [id],
                )?;
            }
        }
        let placeholders = vec!["?"; columns.len()].join(",");
        let assignments = columns
            .iter()
            .filter(|column| !key_columns.contains(column))
            .map(|column| format!("{column}=excluded.{column}"))
            .collect::<Vec<_>>()
            .join(",");
        let diff_predicate = columns
            .iter()
            .filter(|column| !key_columns.contains(column))
            .map(|column| format!("{}.{column} IS NOT excluded.{column}", spec.name))
            .collect::<Vec<_>>()
            .join(" OR ");
        let sql = if index == 7 {
            // Independent comments are unioned. For the same comment, keep the latest edit.
            "INSERT INTO page_comments(id,page_id,body,created_at,edited_at) VALUES (?,?,?,?,?)
             ON CONFLICT(id) DO UPDATE SET body=excluded.body,edited_at=excluded.edited_at
             WHERE (coalesce(excluded.edited_at,excluded.created_at),excluded.body) >
                   (coalesce(page_comments.edited_at,page_comments.created_at),page_comments.body)"
                .to_owned()
        } else if diff_predicate.is_empty() {
            format!(
                "INSERT INTO {} ({}) VALUES ({placeholders}) ON CONFLICT({}) DO NOTHING",
                spec.name,
                spec.columns,
                key_columns.join(","),
            )
        } else {
            format!(
                "INSERT INTO {} ({}) VALUES ({placeholders}) ON CONFLICT({}) DO UPDATE SET {assignments} WHERE {diff_predicate}",
                spec.name,
                spec.columns,
                key_columns.join(","),
            )
        };
        let mut insert = connection.prepare_cached(&sql)?;
        for row in rows {
            if index == 1 {
                // Moving a block changes both its FTS owner and the derived page block counts.
                connection.execute(
                    "DELETE FROM blocks WHERE id=?1 AND page_id<>?2",
                    params![row[0].int(), id],
                )?;
            }
            if index == 4
                && !connection.query_row(
                    "SELECT EXISTS(SELECT 1 FROM database_properties WHERE id=?1)",
                    [row[1].int()],
                    |entry| entry.get(0),
                )?
            {
                // A record can be selected before its database. Retain its values until
                // the owner's field definitions arrive, without creating an invalid FK.
                connection.execute(
                    "INSERT INTO sync_pending_values(page_id,property_id,value) VALUES(?1,?2,?3)",
                    params_from_iter(row.iter().map(Cell::sql)),
                )?;
            } else {
                insert.execute(params_from_iter(row.iter().map(Cell::sql)))?;
            }
        }
        if index == 0 {
            connection.execute("DELETE FROM sync_unresolved WHERE page=?1", [id])?;
            for (field, target) in unresolved {
                connection.execute(
                    "INSERT INTO sync_unresolved(page,field,target) VALUES(?1,?2,?3)",
                    params![id, field, target],
                )?;
            }
        }
    }
    connection.execute(
        "INSERT INTO page_property_values(page_id,property_id,value)
         SELECT pending.page_id,pending.property_id,pending.value FROM sync_pending_values pending
         JOIN database_properties property ON property.id=pending.property_id WHERE property.database_page_id=?1
         ON CONFLICT(page_id,property_id) DO NOTHING",
        [id],
    )?;
    connection.execute(
        "DELETE FROM sync_pending_values WHERE property_id IN (
            SELECT id FROM database_properties WHERE database_page_id=?1
        )",
        [id],
    )?;
    let edges = {
        let mut query =
            connection.prepare_cached("SELECT page,field FROM sync_unresolved WHERE target=?1")?;
        query
            .query_map([id], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (child, field) in edges {
        if field == "parent_id" && !would_cycle(connection, child, id)? {
            connection.execute(
                "UPDATE pages SET parent_id=?1 WHERE id=?2",
                params![id, child],
            )?;
        } else if field == "trashed_by" {
            connection.execute(
                "UPDATE pages SET trashed_by=?1 WHERE id=?2",
                params![id, child],
            )?;
        }
    }
    Ok(())
}

fn would_cycle(connection: &Connection, page: i64, parent: i64) -> Result<bool> {
    Ok(connection.query_row(
        "WITH RECURSIVE ancestors(id) AS (
            SELECT ?1
            UNION SELECT p.parent_id FROM pages p JOIN ancestors a ON a.id=p.id WHERE p.parent_id IS NOT NULL
         ) SELECT EXISTS(SELECT 1 FROM ancestors WHERE id=?2)",
        params![parent,page], |row| row.get(0),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marked_record_keeps_its_values_until_the_database_is_shared() {
        let source_dir = tempfile::tempdir().unwrap();
        let target_dir = tempfile::tempdir().unwrap();
        let source_path = source_dir.path().join("workspace.sqlite");
        let target_path = target_dir.path().join("workspace.sqlite");
        let mut source = Repository::open(&source_path).unwrap();
        let mut target = Repository::open(&target_path).unwrap();
        let db = source.create_database(None).unwrap();
        let record = source.create_database_record(db).unwrap();
        source
            .add_database_property(db, "Reference", "number", &[])
            .unwrap();
        let property = source
            .database(db)
            .unwrap()
            .properties
            .into_iter()
            .find(|property| property.name == "Reference")
            .unwrap();
        source
            .set_database_property(record, property.id, "71")
            .unwrap();

        let mut host = SyncStore::open(&source_path).unwrap();
        host.mark(false, record, true).unwrap();
        let mut scope = host.manifest().unwrap();
        assert_eq!(scope.len(), 1);
        let shared = scope.pop().unwrap();
        let record_update = Update {
            key: shared.key.clone(),
            expected: None,
            snapshot: host.snapshot(&shared.key).unwrap(),
            modified_at: shared.modified_at,
            host: false,
            new_root: false,
        };
        let applied = target.apply_sync(target_dir.path(), record_update).unwrap();
        let copied_record = applied.changed.unwrap();
        assert_eq!(target.page(copied_record).unwrap().parent_id, None);

        let mut phone = SyncStore::open(&target_path).unwrap();
        assert_eq!(phone.local_version(&shared.key).unwrap(), shared.digest);
        let parked: String = target
            .connection
            .query_row("SELECT value FROM sync_pending_values", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(parked, "71");

        host.mark(false, db, true).unwrap();
        let database = host
            .manifest()
            .unwrap()
            .into_iter()
            .find(|version| version.key != shared.key)
            .unwrap();
        let database_update = Update {
            key: database.key.clone(),
            expected: None,
            snapshot: host.snapshot(&database.key).unwrap(),
            modified_at: database.modified_at,
            host: false,
            new_root: false,
        };
        let copied_database = target
            .apply_sync(target_dir.path(), database_update)
            .unwrap()
            .changed
            .unwrap();
        let content = target.database(copied_database).unwrap();
        let reference = content
            .properties
            .iter()
            .find(|property| property.name == "Reference")
            .unwrap();
        assert_eq!(
            content.rows[0]
                .values
                .get(&reference.id)
                .map(String::as_str),
            Some("71")
        );
        assert_eq!(
            target.page(copied_record).unwrap().parent_id,
            Some(copied_database)
        );
        assert_eq!(phone.local_version(&shared.key).unwrap(), shared.digest);
        assert_eq!(
            target
                .connection
                .query_row("SELECT count(*) FROM sync_pending_values", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn persistent_digest_cache_survives_restart_and_invalidates_on_restore() {
        use crate::domain::model::{PageEdit, SaveBatch};

        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("workspace.sqlite");
        let backup_path = dir.path().join("backup.sqlite");
        let mut repo = Repository::open(&db_path).unwrap();
        let page = repo.create_page(None, "Cached").unwrap();
        repo.backup(&backup_path).unwrap();

        let mut store = SyncStore::open(&db_path).unwrap();
        store.mark(false, page, true).unwrap();
        let first_manifest = store.manifest().unwrap();
        assert_eq!(first_manifest.len(), 1);
        let first_digest = first_manifest[0].digest.clone().unwrap();
        let cached_count: i64 = store
            .connection
            .query_row("SELECT count(*) FROM sync_digests", [], |row| row.get(0))
            .unwrap();
        assert_eq!(cached_count, 1);
        drop(store);

        let mut reopened = SyncStore::open(&db_path).unwrap();
        let second_manifest = reopened.manifest().unwrap();
        assert_eq!(second_manifest[0].digest.as_ref(), Some(&first_digest));
        // Confirm reopened RAM cache was populated from sync_digests without snapshot fallback.
        assert_eq!(reopened.cache.pages.len(), 1);

        let mut edit = PageEdit::from(&repo.page(page).unwrap());
        edit.title = "Modified".into();
        repo.save(&SaveBatch {
            pages: vec![edit],
            blocks: Vec::new(),
        })
        .unwrap();
        let edited_digest = reopened.manifest().unwrap()[0].digest.clone().unwrap();
        assert_ne!(edited_digest, first_digest);

        repo.restore_from(&backup_path).unwrap();
        let restored_manifest = reopened.manifest().unwrap();
        assert!(restored_manifest.is_empty()); // backup predates mark()
        reopened.mark(false, page, true).unwrap();
        let restored_digest = reopened.manifest().unwrap()[0].digest.clone().unwrap();
        assert_eq!(restored_digest, first_digest);
    }

    #[test]
    fn has_local_sync_work_ignores_unmarked_local_pages() {
        use crate::domain::model::{PageEdit, SaveBatch};

        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("workspace.sqlite");
        let mut repo = Repository::open(&db_path).unwrap();
        let synced = repo.create_page(None, "Synced").unwrap();
        let local_only = repo.create_page(None, "Local").unwrap();
        let hub = Key::new().unwrap();

        let mut store = SyncStore::open(&db_path).unwrap();
        let synced_key = {
            let raw: String = store
                .connection
                .query_row(
                    "SELECT key FROM sync_ids WHERE kind=0 AND local_id=?1",
                    [synced],
                    |r| r.get(0),
                )
                .unwrap();
            Key::parse(&raw).unwrap()
        };
        store
            .remember_mobile_scope(&hub, std::slice::from_ref(&synced_key))
            .unwrap();
        let digest = store.local_version(&synced_key).unwrap();
        store
            .remember(&hub, &synced_key, digest.as_deref(), digest.as_deref())
            .unwrap();
        assert!(!store.has_local_sync_work(&hub).unwrap());

        let mut local_edit = PageEdit::from(&repo.page(local_only).unwrap());
        local_edit.title = "Local Edited".into();
        repo.save(&SaveBatch {
            pages: vec![local_edit],
            blocks: Vec::new(),
        })
        .unwrap();
        assert!(!store.has_local_sync_work(&hub).unwrap());

        let mut synced_edit = PageEdit::from(&repo.page(synced).unwrap());
        synced_edit.title = "Synced Edited".into();
        repo.save(&SaveBatch {
            pages: vec![synced_edit],
            blocks: Vec::new(),
        })
        .unwrap();
        assert!(store.has_local_sync_work(&hub).unwrap());
    }

    #[test]
    fn diff_before_write_skips_unchanged_blocks_and_revisions() {
        use crate::domain::model::{BlockKind, SaveBatch};

        let src_dir = tempfile::tempdir().unwrap();
        let dst_dir = tempfile::tempdir().unwrap();
        let src_path = src_dir.path().join("workspace.sqlite");
        let dst_path = dst_dir.path().join("workspace.sqlite");
        let mut src = Repository::open(&src_path).unwrap();
        let mut dst = Repository::open(&dst_path).unwrap();

        let page = src.create_page(None, "Large").unwrap();
        for i in 1..20 {
            src.insert_block(page, i, BlockKind::Text).unwrap();
        }
        let mut initial_blocks = src.blocks(page, 0, 20).unwrap();
        for (i, block) in initial_blocks.iter_mut().enumerate() {
            block.content = format!("Block {i}");
        }
        src.save(&SaveBatch {
            pages: Vec::new(),
            blocks: initial_blocks,
        })
        .unwrap();
        let mut src_store = SyncStore::open(&src_path).unwrap();
        src_store.mark(false, page, true).unwrap();
        let version = src_store.manifest().unwrap().pop().unwrap();
        let snap1 = src_store.snapshot(&version.key).unwrap().unwrap();
        let applied1 = dst
            .apply_sync_batch(
                dst_dir.path(),
                vec![Update {
                    key: version.key.clone(),
                    expected: None,
                    snapshot: Some(snap1),
                    modified_at: None,
                    host: false,
                    new_root: false,
                }],
            )
            .unwrap();
        let dst_page = applied1.results[0].changed.unwrap();
        let rev_before: i64 = dst
            .connection
            .query_row(
                "SELECT revision FROM sync_revisions WHERE page=?1",
                [dst_page],
                |r| r.get(0),
            )
            .unwrap();

        let mut block = src.blocks(page, 0, 20).unwrap().remove(5);
        block.content = "Changed block 5".into();
        src.save(&SaveBatch {
            pages: Vec::new(),
            blocks: vec![block],
        })
        .unwrap();
        let snap2 = src_store.snapshot(&version.key).unwrap().unwrap();
        dst.apply_sync_batch(
            dst_dir.path(),
            vec![Update {
                key: version.key,
                expected: version.digest,
                snapshot: Some(snap2),
                modified_at: None,
                host: false,
                new_root: false,
            }],
        )
        .unwrap();
        let rev_after: i64 = dst
            .connection
            .query_row(
                "SELECT revision FROM sync_revisions WHERE page=?1",
                [dst_page],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            rev_after - rev_before <= 4,
            "expected diff-before-write to skip 19 unchanged blocks, got revision delta {}",
            rev_after - rev_before
        );
    }

    #[test]
    fn upgrades_legacy_sync_metadata_with_modified_at_and_triggers() {
        use crate::domain::model::{PageEdit, SaveBatch};

        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("workspace.sqlite");
        let mut repo = Repository::open(&db_path).unwrap();
        let page = repo.create_page(None, "Legacy").unwrap();
        drop(repo);

        // Simulate a v2 database without modified_at column, with v2 triggers and sync_conflicts.
        let conn = Connection::open(&db_path).unwrap();
        for table in &TABLES {
            for operation in ["INSERT", "DELETE", "UPDATE"] {
                let table_name = table.name;
                conn.execute_batch(&format!(
                    "DROP TRIGGER IF EXISTS sync_dirty_{table_name}_{operation};"
                ))
                .unwrap();
            }
        }
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS sync_conflicts (
                 hub TEXT NOT NULL,
                 key TEXT NOT NULL,
                 title TEXT NOT NULL,
                 local TEXT,
                 remote TEXT,
                 choice INTEGER,
                 PRIMARY KEY(hub,key)
             );
             CREATE TABLE sync_revisions_v2 (
                 page INTEGER PRIMARY KEY,
                 revision INTEGER NOT NULL DEFAULT 1
             );
             INSERT INTO sync_revisions_v2(page,revision) SELECT page,revision FROM sync_revisions;
             DROP TABLE sync_revisions;
             ALTER TABLE sync_revisions_v2 RENAME TO sync_revisions;
             INSERT OR REPLACE INTO settings(key,value) VALUES('sync_init_version','2');",
        )
        .unwrap();
        conn.execute("UPDATE pages SET updated_at=123456 WHERE id=?1", [page])
            .unwrap();
        for table in &TABLES {
            for (operation, timing) in [("INSERT", "new"), ("DELETE", "old"), ("UPDATE", "new")] {
                let table_name = table.name;
                let owner = table.owner;
                conn.execute_batch(&format!(
                    "CREATE TRIGGER sync_dirty_{table_name}_{operation}
                     AFTER {operation} ON {table_name} BEGIN
                         INSERT INTO sync_revisions(page) VALUES({timing}.{owner})
                         ON CONFLICT(page) DO UPDATE SET revision=revision+1;
                     END;"
                ))
                .unwrap();
            }
        }
        drop(conn);

        let mut repo = Repository::open(&db_path).unwrap();
        let version: String = repo
            .connection
            .query_row(
                "SELECT value FROM settings WHERE key='sync_init_version'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(version, "4");

        let conflicts_exists: bool = repo
            .connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='sync_conflicts')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!conflicts_exists);

        let backfilled: i64 = repo
            .connection
            .query_row(
                "SELECT modified_at FROM sync_revisions WHERE page=?1",
                [page],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(backfilled, 123_456_000);

        let mut edit = PageEdit::from(&repo.page(page).unwrap());
        edit.title = "Updated".into();
        repo.save(&SaveBatch {
            pages: vec![edit],
            blocks: Vec::new(),
        })
        .unwrap();
        let after_edit: i64 = repo
            .connection
            .query_row(
                "SELECT modified_at FROM sync_revisions WHERE page=?1",
                [page],
                |r| r.get(0),
            )
            .unwrap();
        assert!(after_edit > 1_700_000_000_000);
    }
}
