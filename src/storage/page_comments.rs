use rusqlite::{Connection, OptionalExtension, params};

use crate::domain::model::{MAX_PAGE_COMMENT_CHARS, PageComment, PageId};
use crate::error::{Error, Result};

use super::Repository;

fn read_comments(connection: &Connection, page: PageId) -> Result<Vec<PageComment>> {
    let mut query = connection.prepare_cached(
        "SELECT id,body,created_at,edited_at FROM page_comments
         WHERE page_id=?1 ORDER BY created_at DESC,id DESC",
    )?;
    Ok(query
        .query_map([page], |row| {
            Ok(PageComment {
                id: row.get(0)?,
                body: row.get(1)?,
                created_at: row.get(2)?,
                edited_at: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

impl Repository {
    pub fn page_comments(&self, page: PageId) -> Result<Vec<PageComment>> {
        read_comments(&self.connection, page)
    }
    pub fn save_page_comment(
        &mut self,
        page: PageId,
        comment: Option<i64>,
        body: &str,
    ) -> Result<Vec<PageComment>> {
        let body = body.trim();
        if body.is_empty() || body.contains('\0') || body.chars().count() > MAX_PAGE_COMMENT_CHARS {
            return Err(Error::Invalid(
                "Yorum 1 ile 10.000 karakter arasında olmalı.".into(),
            ));
        }
        let transaction = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let active: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM pages WHERE id=?1 AND trashed_by IS NULL)",
            [page],
            |row| row.get(0),
        )?;
        if !active {
            return Err(Error::Invalid(
                "Yorumun ait olduğu sayfa artık açık değil.".into(),
            ));
        }
        let now = chrono::Utc::now().timestamp_millis();
        if let Some(id) = comment {
            let current: Option<String> = transaction
                .query_row(
                    "SELECT body FROM page_comments WHERE id=?1 AND page_id=?2",
                    params![id, page],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(current) = current else {
                return Err(Error::Invalid(
                    "Düzenlenen yorum artık bu sayfada yok.".into(),
                ));
            };
            if body != current {
                transaction.execute(
                    "UPDATE page_comments
                     SET body=?1,edited_at=max(?2,coalesce(edited_at,created_at)+1)
                     WHERE id=?3 AND page_id=?4",
                    params![body, now, id, page],
                )?;
            }
        } else {
            transaction.execute(
                "INSERT INTO page_comments(page_id,body,created_at) VALUES(?1,?2,?3)",
                params![page, body, now],
            )?;
        }
        let comments = read_comments(&transaction, page)?;
        transaction.commit()?;
        Ok(comments)
    }
}
