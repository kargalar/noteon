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
}

impl Entity {
    fn table(self) -> &'static str {
        match self {
            Self::Page => "pages",
            Self::Block => "blocks",
            Self::DatabaseProperty => "database_properties",
            Self::PageProperty => "custom_page_properties",
        }
    }
}

const ENTITIES: [Entity; 4] = [
    Entity::Page,
    Entity::Block,
    Entity::DatabaseProperty,
    Entity::PageProperty,
];

struct Table {
    name: &'static str,
    owner: &'static str,
    columns: &'static str,
    order: &'static str,
    references: &'static [(usize, Entity)],
}

const TABLES: [Table; 7] = [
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
pub(crate) struct Snapshot {
    sections: [Vec<Row>; 7],
}

impl Snapshot {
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

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Version {
    pub key: Key,
    pub parent: Option<Key>,
    pub digest: Option<String>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<i64>,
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
        })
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

    pub(crate) fn snapshot(&self, key: &Key) -> Result<Option<Snapshot>> {
        let transaction = self.connection.unchecked_transaction()?;
        let mut discovered = Vec::new();
        let snapshot = read_by_key(&transaction, &self.directory, key, &mut discovered)?;
        transaction.commit()?;
        persist_discovered(&self.connection, &discovered)?;
        Ok(snapshot)
    }

    pub(crate) fn manifest(&mut self) -> Result<Vec<Version>> {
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
            "INSERT OR IGNORE INTO sync_seen(page)
             WITH RECURSIVE scope(id) AS (
                 SELECT page FROM sync_roots
                 UNION SELECT pages.id FROM pages JOIN scope ON pages.parent_id=scope.id
             ) SELECT id FROM scope",
            [],
        )?;
        tx.commit()?;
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
                 SELECT ids.local_id,ids.key,rev.revision,p.id,p.title,COALESCE(parent.key,shadow.key)
                 FROM sync_ids ids
                 JOIN sync_revisions rev ON rev.page=ids.local_id
                 LEFT JOIN pages p ON p.id=ids.local_id
                 LEFT JOIN sync_ids parent ON parent.kind=0 AND parent.local_id=p.parent_id
                 LEFT JOIN sync_unresolved missing ON missing.page=p.id AND missing.field='parent_id'
                 LEFT JOIN sync_ids shadow ON shadow.kind=0 AND shadow.local_id=missing.target
                 WHERE ids.kind=0 AND (
                   ids.local_id IN (SELECT id FROM scope) OR
                   (p.id IS NULL AND ids.local_id IN (SELECT page FROM sync_seen))
                 )"
            )?;
            query
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        Key::parse(&row.get::<_, String>(1)?),
                        row.get::<_, i64>(2)?,
                        row.get::<_, Option<i64>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut versions = Vec::with_capacity(rows.len());
        let mut discovered = Vec::new();
        for (id, key, revision, page, title, parent) in rows {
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
            } else {
                let digest = read_snapshot(&tx, &self.directory, id, &mut discovered)?
                    .ok_or_else(|| invalid("Shared page disappeared."))?
                    .digest()?;
                self.cache.pages.insert(id, (revision, digest.clone()));
                Some(digest)
            };
            versions.push(Version {
                key,
                parent: parent.as_deref().and_then(Key::parse),
                digest,
                title: title.unwrap_or_else(|| "Deleted page".into()),
                revision: Some(revision),
            });
        }
        tx.commit()?;
        persist_discovered(&self.connection, &discovered)?;
        Ok(versions)
    }

    pub(crate) fn manifest_generation(&self) -> &str {
        &self.cache.generation
    }

    pub(crate) fn receipts(&self, peer: &Key) -> Result<HashMap<Key, i64>> {
        let mut query = self.connection.prepare_cached(
            "SELECT i.key,r.revision FROM sync_receipts r JOIN sync_ids i ON i.kind=0 AND i.local_id=r.page
             WHERE r.peer=?1 AND r.generation=?2",
        )?;
        let rows = query.query_map(params![peer.as_str(), self.manifest_generation()], |row| {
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
        for (key, revision) in versions {
            update.execute(params![peer.as_str(), key.as_str(), generation, revision])?;
        }
        drop(update);
        tx.commit()?;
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
        Ok(())
    }

    pub(crate) fn local_version(&mut self, key: &Key) -> Result<Option<String>> {
        let tx = self.connection.unchecked_transaction()?;
        self.cache.check_generation(&tx)?;
        let mut discovered = Vec::new();
        let digest = local_digest(&tx, &self.directory, &mut self.cache, key, &mut discovered)?;
        tx.commit()?;
        persist_discovered(&self.connection, &discovered)?;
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

    pub(crate) fn clear_phone_mark(&self, key: &Key) -> Result<()> {
        self.connection.execute(
            "DELETE FROM sync_mobile_roots WHERE page=(SELECT local_id FROM sync_ids WHERE kind=0 AND key=?1)",
            [key.as_str()],
        )?;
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
        if local_digest(&tx, &self.directory, &mut self.cache, key, &mut discovered)?.as_deref()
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
        tx.execute(
            "INSERT INTO sync_clock(hub,key,local,remote) VALUES(?1,?2,?3,?4)
             ON CONFLICT(hub,key) DO UPDATE SET local=excluded.local,remote=excluded.remote",
            params![hub.as_str(), key.as_str(), local, remote],
        )?;
        tx.execute(
            "DELETE FROM sync_conflicts WHERE hub=?1 AND key=?2",
            params![hub.as_str(), key.as_str()],
        )?;
        tx.commit()?;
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

    pub(crate) fn conflict(
        &self,
        hub: &Key,
        key: &Key,
        title: &str,
        local: Option<&str>,
        remote: Option<&str>,
    ) -> Result<Option<bool>> {
        self.connection.execute(
            "INSERT INTO sync_conflicts(hub,key,title,local,remote) VALUES(?1,?2,?3,?4,?5)
             ON CONFLICT(hub,key) DO UPDATE SET title=excluded.title,local=excluded.local,remote=excluded.remote,
                choice=CASE WHEN local IS excluded.local AND remote IS excluded.remote THEN choice ELSE NULL END",
            params![hub.as_str(), key.as_str(), title, local, remote],
        )?;
        Ok(self.connection.query_row(
            "SELECT choice FROM sync_conflicts WHERE hub=?1 AND key=?2",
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
            }
            tx.commit()?;
        }
        Ok(())
    }

    pub(crate) fn conflicts(&self, hub: &Key) -> Result<Vec<(Key, String)>> {
        let mut statement = self.connection.prepare(
            "SELECT key,title FROM sync_conflicts WHERE hub=?1 AND choice IS NULL ORDER BY title",
        )?;
        let rows = statement.query_map([hub.as_str()], |row| {
            Ok((row.get::<_, String>(0)?, row.get(1)?))
        })?;
        rows.map(|row| {
            let (key, title) = row?;
            Ok((
                Key::parse(&key).ok_or_else(|| invalid("Invalid sync identifier."))?,
                title,
            ))
        })
        .collect()
    }

    pub(crate) fn choose(&self, hub: &Key, key: &Key, use_local: bool) -> Result<()> {
        self.connection.execute(
            "UPDATE sync_conflicts SET choice=?3 WHERE hub=?1 AND key=?2",
            params![hub.as_str(), key.as_str(), use_local],
        )?;
        Ok(())
    }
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
        .is_some_and(|value| value == "1");
    if initialized {
        return Ok(());
    }
    // Triggers live alongside the app schema so all editing paths, including undo and imports,
    // invalidate the same per-page revision within the editing transaction.
    let tx = connection.unchecked_transaction()?;
    tx.execute_batch(include_str!("sync_schema.sql"))?;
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
        "INSERT OR IGNORE INTO sync_revisions(page)
         SELECT id FROM pages WHERE id NOT IN (SELECT page FROM sync_revisions);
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
                    "INSERT INTO sync_revisions(page) VALUES({row}.{owner})
                 ON CONFLICT(page) DO UPDATE SET revision=revision+1;"
                )
            };
            let extra = if operation == "UPDATE" && table_name != "pages" {
                touch("old")
            } else {
                String::new()
            };
            tx.execute_batch(&format!(
                "CREATE TRIGGER IF NOT EXISTS sync_dirty_{table_name}_{operation}
                 AFTER {operation} ON {table_name} BEGIN {} {extra} END;",
                touch(timing),
            ))?;
        }
    }
    let _ = tx.execute(
        "INSERT OR REPLACE INTO settings(key,value) VALUES('sync_init_version','1')",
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
) -> Result<Option<String>> {
    let revision: Option<(i64, i64)> = connection
        .query_row(
            "SELECT p.id,r.revision FROM sync_ids i JOIN pages p ON p.id=i.local_id
         JOIN sync_revisions r ON r.page=p.id WHERE i.kind=0 AND i.key=?1",
            [key.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((id, revision)) = revision else {
        return Ok(None);
    };
    if let Some((_, digest)) = cache.pages.get(&id).filter(|(old, _)| *old == revision) {
        return Ok(Some(digest.clone()));
    }
    let digest = read_snapshot(connection, directory, id, discovered)?
        .ok_or_else(|| invalid("Synced page disappeared."))?
        .digest()?;
    cache.pages.insert(id, (revision, digest.clone()));
    Ok(Some(digest))
}

fn read_snapshot(
    connection: &Connection,
    data: &Path,
    id: i64,
    discovered: &mut Vec<assets::AssetRecord>,
) -> Result<Option<Snapshot>> {
    let mut sections = std::array::from_fn(|_| Vec::new());
    for (index, table) in TABLES.iter().enumerate() {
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
            sections[index].push(row);
        }
        if index == 0 && sections[0].is_empty() {
            return Ok(None);
        }
        // Local numeric IDs can be allocated in a different order on each device.
        match index {
            1 | 3 | 5 => sections[index].sort_by(|a, b| {
                let position = if index == 1 { 2 } else { 5 };
                a[position]
                    .int()
                    .cmp(&b[position].int())
                    .then(a[0].text().cmp(&b[0].text()))
            }),
            4 | 6 => sections[index].sort_by(|a, b| a[1].text().cmp(&b[1].text())),
            _ => {}
        }
    }
    Ok(Some(Snapshot { sections }))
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
    pub host: bool,
    pub new_root: bool,
}

pub(crate) struct Applied {
    pub digest: Option<String>,
    pub changed: Option<PageId>,
    pub pages: Option<Vec<crate::domain::model::Page>>,
    pub stale: bool,
}

impl Repository {
    pub(crate) fn apply_sync(&mut self, data: &Path, update: Update) -> Result<Applied> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut before_discovered = Vec::new();
        let before = read_by_key(&tx, data, &update.key, &mut before_discovered)?;
        assets::record_assets(&tx, &before_discovered)?;
        let current = before.as_ref().map(Snapshot::digest).transpose()?;
        if update.host && !allowed(&tx, &update.key)? {
            let is_new = local_id(&tx, Entity::Page, update.key.as_str())?.is_none()
                || before.is_none() && current == update.expected;
            let allowed_parent =
                if let Some(parent) = update.snapshot.as_ref().and_then(Snapshot::parent) {
                    allowed(&tx, &parent)?
                        && local_id(&tx, Entity::Page, parent.as_str())?.is_some_and(|parent| {
                            tx.query_row(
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
            return Ok(Applied {
                digest: current,
                changed: None,
                pages: None,
                stale: true,
            });
        }
        if current == update.snapshot.as_ref().map(Snapshot::digest).transpose()? {
            return Ok(Applied {
                digest: current,
                changed: None,
                pages: None,
                stale: false,
            });
        }
        let id = reserve_id(&tx, Entity::Page, update.key.as_str())?;
        let (digest, moved) = if let Some(snapshot) = update.snapshot {
            if snapshot.key()? != update.key {
                return Err(invalid("Sync page identifier mismatch."));
            }
            write_snapshot(&tx, data, id, snapshot, update.host)?;
            let moved = super::organize_database_attachments_in_tx(&tx, data)?;
            if update.host && update.new_root {
                tx.execute("INSERT OR IGNORE INTO sync_roots(page) VALUES(?1)", [id])?;
            }
            if update.host && allowed(&tx, &update.key)? {
                tx.execute("INSERT OR IGNORE INTO sync_seen(page) VALUES(?1)", [id])?;
            }
            let mut saved_discovered = Vec::new();
            let digest = read_by_key(&tx, data, &update.key, &mut saved_discovered)?
                .map(|saved| saved.digest())
                .transpose()?;
            assets::record_assets(&tx, &saved_discovered)?;
            (digest, moved)
        } else {
            tx.execute("DELETE FROM pages WHERE id=?1", [id])?;
            (None, Vec::new())
        };
        tx.commit()?;
        super::cleanup_moved_attachments(&self.connection, data, &moved)?;
        Ok(Applied {
            digest,
            changed: Some(id),
            pages: Some(self.list_pages()?),
            stale: false,
        })
    }
}

fn write_snapshot(
    connection: &Connection,
    data: &Path,
    id: i64,
    snapshot: Snapshot,
    host: bool,
) -> Result<()> {
    for (index, (spec, records)) in TABLES.iter().zip(snapshot.sections).enumerate() {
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
            if matches!(index, 1 | 3 | 5) {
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
                        return Err(invalid("The synced property belongs to another page."));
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
        if index != 0 {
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
            // Hold existing property IDs and record values through name swaps.
            connection.execute(
                &format!(
                    "UPDATE {} SET name=char(0)||hex(randomblob(16)) WHERE {}=?1",
                    spec.name, spec.owner
                ),
                [id],
            )?;
        }
        let placeholders = vec!["?"; columns.len()].join(",");
        let assignments = columns
            .iter()
            .filter(|column| !key_columns.contains(column))
            .map(|column| format!("{column}=excluded.{column}"))
            .collect::<Vec<_>>()
            .join(",");
        let mut insert = connection.prepare_cached(&format!(
            "INSERT INTO {} ({}) VALUES ({placeholders}) ON CONFLICT({}) DO UPDATE SET {assignments}",
            spec.name, spec.columns, key_columns.join(","),
        ))?;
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
}
