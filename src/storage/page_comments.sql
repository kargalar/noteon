CREATE TABLE IF NOT EXISTS page_comments (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    page_id INTEGER NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
    body TEXT NOT NULL CHECK(length(body) BETWEEN 1 AND 10000 AND instr(body,char(0))=0),
    created_at INTEGER NOT NULL CHECK(typeof(created_at)='integer'),
    edited_at INTEGER CHECK(edited_at IS NULL OR typeof(edited_at)='integer' AND edited_at>created_at)
);
CREATE INDEX IF NOT EXISTS page_comments_order ON page_comments(page_id, created_at, id);
