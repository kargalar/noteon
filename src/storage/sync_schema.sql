CREATE TABLE IF NOT EXISTS sync_ids (
    kind INTEGER NOT NULL,
    local_id INTEGER NOT NULL,
    key TEXT NOT NULL DEFAULT (lower(hex(randomblob(16)))),
    PRIMARY KEY(kind, local_id),
    UNIQUE(kind, key)
);
CREATE TABLE IF NOT EXISTS sync_revisions (
    page INTEGER PRIMARY KEY,
    revision INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE IF NOT EXISTS sync_generation (
    id INTEGER PRIMARY KEY CHECK(id=1),
    generation TEXT NOT NULL DEFAULT (lower(hex(randomblob(16))))
);
INSERT OR IGNORE INTO sync_generation(id) VALUES(1);
CREATE TABLE IF NOT EXISTS sync_roots(page INTEGER PRIMARY KEY);
CREATE TABLE IF NOT EXISTS sync_seen(page INTEGER PRIMARY KEY);
CREATE TABLE IF NOT EXISTS sync_unresolved (
    page INTEGER NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
    field TEXT NOT NULL,
    target INTEGER NOT NULL,
    PRIMARY KEY(page,field)
);
CREATE TABLE IF NOT EXISTS sync_clock (
    hub TEXT NOT NULL,
    key TEXT NOT NULL,
    local TEXT,
    remote TEXT,
    PRIMARY KEY(hub,key)
);
CREATE TABLE IF NOT EXISTS sync_receipts (
    peer TEXT NOT NULL,
    page INTEGER NOT NULL,
    generation TEXT NOT NULL,
    revision INTEGER NOT NULL,
    PRIMARY KEY(peer,page)
);
CREATE TABLE IF NOT EXISTS sync_conflicts (
    hub TEXT NOT NULL,
    key TEXT NOT NULL,
    title TEXT NOT NULL,
    local TEXT,
    remote TEXT,
    choice INTEGER,
    PRIMARY KEY(hub,key)
);
CREATE TABLE IF NOT EXISTS sync_mobile_roots(page INTEGER PRIMARY KEY);
CREATE TABLE IF NOT EXISTS sync_mobile_scope (
    hub TEXT NOT NULL,
    key TEXT NOT NULL,
    PRIMARY KEY(hub,key)
);
CREATE TABLE IF NOT EXISTS sync_pending_values (
    page_id INTEGER NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
    property_id INTEGER NOT NULL,
    value TEXT NOT NULL,
    PRIMARY KEY(page_id,property_id)
);
CREATE TRIGGER IF NOT EXISTS sync_clear_pending_property
AFTER DELETE ON database_properties BEGIN
    DELETE FROM sync_pending_values WHERE property_id=old.id;
END;
CREATE TABLE IF NOT EXISTS sync_assets (
    relative_path TEXT PRIMARY KEY,
    asset TEXT NOT NULL,
    size INTEGER NOT NULL,
    modified_secs INTEGER NOT NULL,
    modified_nanos INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sync_assets_asset ON sync_assets(asset);
CREATE TABLE IF NOT EXISTS sync_digests (
    page INTEGER PRIMARY KEY REFERENCES pages(id) ON DELETE CASCADE,
    generation TEXT NOT NULL,
    revision INTEGER NOT NULL,
    digest TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS sync_peer_state (
    hub TEXT PRIMARY KEY,
    state_hash TEXT NOT NULL,
    scope_hash TEXT NOT NULL,
    local_generation TEXT NOT NULL
);
