use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Result as SqlResult, ToSql};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

/// SQLite store. Wraps the connection in a `Mutex` so the whole `Db` is `Sync`
/// and can live in Tauri's shared `State` and be cloned (via `Arc`) into tasks.
pub struct Db {
    conn: Mutex<Connection>,
}

pub fn data_dir() -> PathBuf {
    dirs_next::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".hamhawk")
}

pub fn models_dir() -> PathBuf {
    data_dir().join("models")
}

impl Db {
    pub fn open() -> SqlResult<Self> {
        let dir = data_dir();
        let _ = fs::create_dir_all(&dir);
        let _ = fs::create_dir_all(models_dir());
        let conn = Connection::open(dir.join("db.sqlite"))?;
        // WAL: readers don't block the writer; also the real cure for any future
        // contention on the single shared connection.
        let _ = conn.query_row("PRAGMA journal_mode = WAL", [], |_r| Ok(()));
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        conn.execute_batch(include_str!("schema.sql"))?;
        Self::migrate(&conn)?;
        Self::retention(&conn);
        Ok(Self { conn: Mutex::new(conn) })
    }

    /// Startup retention. Without this all three time-series tables grow forever:
    /// telemetry gets a row per active receiver every ~5s (write-only — nothing
    /// reads it back), transcripts+FTS and alert hits append unbounded. Errors are
    /// logged, never fatal — retention must not block launch.
    fn retention(conn: &Connection) {
        let now = jiff::Timestamp::now().as_millisecond();
        let day = 86_400_000i64;
        // Telemetry: 30 days is generous for a table nothing reads.
        if let Err(e) = conn.execute("DELETE FROM telemetry WHERE ts < ?1", params![now - 30 * day]) {
            log::warn!("telemetry retention failed: {e}");
        }
        // Transcripts + FTS mirror: 90 days.
        match conn.execute("DELETE FROM transcript WHERE ts_start < ?1", params![now - 90 * day]) {
            Ok(n) if n > 0 => {
                // External-content FTS5 can't see row deletes — rebuild the index.
                if let Err(e) = conn.execute(
                    "INSERT INTO transcript_fts(transcript_fts) VALUES('rebuild')",
                    [],
                ) {
                    log::warn!("transcript_fts rebuild failed: {e}");
                }
                log::info!("retention: pruned {n} old transcripts");
            }
            Ok(_) => {}
            Err(e) => log::warn!("transcript retention failed: {e}"),
        }
        if let Err(e) = conn.execute("DELETE FROM alert_hit WHERE ts_ms < ?1", params![now - 90 * day]) {
            log::warn!("alert_hit retention failed: {e}");
        }
        // Reclaim space + refresh stats after bulk deletes (cheap when no-op).
        let _ = conn.execute_batch("PRAGMA optimize;");
    }

    /// Additive, idempotent column migrations (the base schema runs every boot via
    /// `CREATE TABLE IF NOT EXISTS`; new columns on existing tables need ALTERs that
    /// only fire when the column is absent, so re-running is a no-op).
    fn migrate(conn: &Connection) -> SqlResult<()> {
        let have: Vec<String> = {
            let mut stmt = conn.prepare("PRAGMA table_info(receiver)")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
            rows.collect::<SqlResult<Vec<_>>>()?
        };
        if !have.iter().any(|c| c == "favorite") {
            conn.execute("ALTER TABLE receiver ADD COLUMN favorite INTEGER NOT NULL DEFAULT 0", [])?;
        }
        if !have.iter().any(|c| c == "antenna") {
            conn.execute("ALTER TABLE receiver ADD COLUMN antenna TEXT", [])?;
        }
        if !have.iter().any(|c| c == "region") {
            conn.execute("ALTER TABLE receiver ADD COLUMN region TEXT", [])?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_receiver(
        &self,
        id: &str,
        kind: &str,
        url: &str,
        label: Option<&str>,
        freq_hz: u64,
        mode: &str,
        lane: &str,
        antenna: Option<&str>,
        region: Option<&str>,
    ) -> SqlResult<()> {
        let conn = self.conn.lock().unwrap();
        // Upsert that does NOT touch `favorite` or `created_at`, so editing a
        // receiver (selectBand / fine-tune both re-add) preserves its star and age.
        conn.execute(
            "INSERT INTO receiver (id,kind,url,label,freq_hz,mode,lane,antenna,region,enabled,created_at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,1,?10) \
             ON CONFLICT(id) DO UPDATE SET \
               kind=excluded.kind, url=excluded.url, label=excluded.label, freq_hz=excluded.freq_hz, \
               mode=excluded.mode, lane=excluded.lane, antenna=excluded.antenna, region=excluded.region, \
               enabled=excluded.enabled",
            params![id, kind, url, label, freq_hz, mode, lane, antenna, region, jiff::Timestamp::now().as_millisecond()],
        )?;
        Ok(())
    }

    pub fn set_favorite(&self, id: &str, favorite: bool) -> SqlResult<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("UPDATE receiver SET favorite=?1 WHERE id=?2", params![favorite as i64, id])?;
        Ok(())
    }

    #[allow(clippy::type_complexity)]
    pub fn list_receivers(
        &self,
    ) -> SqlResult<
        Vec<(
            String,
            String,
            String,
            Option<String>,
            u64,
            String,
            String,
            bool,
            bool,
            Option<String>,
            Option<String>,
        )>,
    > {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id,kind,url,label,freq_hz,mode,lane,enabled,favorite,antenna,region FROM receiver",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get::<_, i64>(7)? != 0,
                    row.get::<_, i64>(8)? != 0,
                    row.get(9)?,
                    row.get(10)?,
                ))
            })?
            .collect::<SqlResult<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn remove_receiver(&self, id: &str) -> SqlResult<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM receiver WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn update_receiver_freq(&self, id: &str, freq_hz: u64) -> SqlResult<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("UPDATE receiver SET freq_hz = ?1 WHERE id = ?2", params![freq_hz, id])?;
        Ok(())
    }

    pub fn get_receiver_freq(&self, id: &str) -> Option<u64> {
        let conn = self.conn.lock().unwrap();
        conn.query_row("SELECT freq_hz FROM receiver WHERE id=?1", params![id], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_transcript(
        &self,
        rid: &str,
        ts_s: i64,
        ts_e: i64,
        lane: &str,
        mode: &str,
        lang: Option<&str>,
        en: &str,
        native: Option<&str>,
        conf: Option<f32>,
        snr: Option<f32>,
    ) -> SqlResult<i64> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO transcript (receiver_id,ts_start,ts_end,lane,mode,src_lang,text_en,text_native,confidence,snr_db) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![rid, ts_s, ts_e, lane, mode, lang, en, native, conf, snr],
        )?;
        // Capture the id AFTER the insert, then mirror into the FTS index.
        let id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO transcript_fts (rowid,text_en,text_native) VALUES (?1,?2,?3)",
            params![id, en, native],
        )?;
        tx.commit()?;
        Ok(id)
    }

    #[allow(clippy::type_complexity)]
    pub fn query_transcripts(
        &self,
        rid: Option<&str>,
        tr: Option<(i64, i64)>,
        txt: Option<&str>,
    ) -> SqlResult<
        Vec<(
            i64,
            String,
            i64,
            i64,
            String,
            String,
            Option<String>,
            String,
            Option<String>,
            Option<f32>,
            Option<f32>,
        )>,
    > {
        let conn = self.conn.lock().unwrap();
        let mut conds: Vec<String> = Vec::new();
        let mut pv: Vec<Box<dyn ToSql>> = Vec::new();

        if let Some(r) = rid {
            conds.push(format!("receiver_id = ?{}", pv.len() + 1));
            pv.push(Box::new(r.to_string()));
        }
        if let Some((s, e)) = tr {
            conds.push(format!("ts_start >= ?{}", pv.len() + 1));
            pv.push(Box::new(s));
            conds.push(format!("ts_end <= ?{}", pv.len() + 1));
            pv.push(Box::new(e));
        }
        if let Some(q) = txt {
            if let Some(match_expr) = build_fts_query(q) {
                conds.push(format!(
                    "id IN (SELECT rowid FROM transcript_fts WHERE transcript_fts MATCH ?{})",
                    pv.len() + 1
                ));
                pv.push(Box::new(match_expr));
            }
        }

        let where_clause = if conds.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conds.join(" AND "))
        };
        let sql = format!(
            "SELECT id,receiver_id,ts_start,ts_end,lane,mode,src_lang,text_en,text_native,confidence,snr_db \
             FROM transcript {where_clause} ORDER BY ts_start DESC LIMIT 1000"
        );

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(params_from_iter(pv.iter()), |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                ))
            })?
            .collect::<SqlResult<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn insert_telemetry(
        &self,
        rid: &str,
        ts: i64,
        sdbm: Option<f32>,
        snr: Option<f32>,
    ) -> SqlResult<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO telemetry (receiver_id,ts,s_meter_dbm,snr_db) VALUES (?1,?2,?3,?4)",
            params![rid, ts, sdbm, snr],
        )?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> SqlResult<Option<String>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row("SELECT value FROM setting WHERE key=?1", params![key], |r| {
            r.get(0)
        })
        .optional()
    }

    pub fn set_setting(&self, key: &str, val: &str) -> SqlResult<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO setting (key,value) VALUES (?1,?2)",
            params![key, val],
        )?;
        Ok(())
    }

    // ---- bookmarks ----

    #[allow(clippy::too_many_arguments)]
    pub fn add_bookmark(
        &self,
        id: &str,
        label: &str,
        kind: &str,
        url: &str,
        freq_hz: u64,
        mode: &str,
        lane: &str,
    ) -> SqlResult<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO bookmark (id,label,kind,url,freq_hz,mode,lane,created_at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![id, label, kind, url, freq_hz, mode, lane, jiff::Timestamp::now().as_millisecond()],
        )?;
        Ok(())
    }

    #[allow(clippy::type_complexity)]
    pub fn list_bookmarks(
        &self,
    ) -> SqlResult<Vec<(String, String, String, String, u64, String, String)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id,label,kind,url,freq_hz,mode,lane FROM bookmark ORDER BY label",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            })?
            .collect::<SqlResult<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn remove_bookmark(&self, id: &str) -> SqlResult<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM bookmark WHERE id=?1", params![id])?;
        Ok(())
    }

    // ---- alert rules + hits ----

    pub fn add_alert_rule(&self, id: &str, name: &str, pattern: &str, enabled: bool) -> SqlResult<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO alert_rule (id,name,pattern,enabled) VALUES (?1,?2,?3,?4)",
            params![id, name, pattern, enabled as i64],
        )?;
        Ok(())
    }

    pub fn list_alert_rules(&self) -> SqlResult<Vec<(String, String, String, bool)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT id,name,pattern,enabled FROM alert_rule ORDER BY name")?;
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, i64>(3)? != 0))
            })?
            .collect::<SqlResult<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn remove_alert_rule(&self, id: &str) -> SqlResult<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM alert_rule WHERE id=?1", params![id])?;
        Ok(())
    }

    pub fn insert_alert_hit(
        &self,
        rule_id: &str,
        rule_name: &str,
        receiver_id: &str,
        ts_ms: i64,
        text: &str,
    ) -> SqlResult<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO alert_hit (rule_id,rule_name,receiver_id,ts_ms,text) VALUES (?1,?2,?3,?4,?5)",
            params![rule_id, rule_name, receiver_id, ts_ms, text],
        )?;
        Ok(())
    }

    #[allow(clippy::type_complexity)]
    pub fn list_alert_hits(&self, limit: i64) -> SqlResult<Vec<(String, String, String, i64, String)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT rule_id,rule_name,receiver_id,ts_ms,text FROM alert_hit ORDER BY ts_ms DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map([limit], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<SqlResult<Vec<_>>>()?;
        Ok(rows)
    }
}

/// Turn a free-text query into a safe FTS5 MATCH expression: each whitespace
/// token becomes a quoted prefix term. Returns None for an empty query.
fn build_fts_query(q: &str) -> Option<String> {
    let terms: Vec<String> = q
        .split_whitespace()
        .map(|t| format!("\"{}\"*", t.replace('"', "\"\"")))
        .collect();
    if terms.is_empty() {
        None
    } else {
        Some(terms.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn migrate_adds_columns_and_is_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("schema.sql")).unwrap();
        // Running twice must not error (ALTER guarded by column presence).
        Db::migrate(&conn).unwrap();
        Db::migrate(&conn).unwrap();
        let cols: Vec<String> = {
            let mut st = conn.prepare("PRAGMA table_info(receiver)").unwrap();
            let r = st.query_map([], |row| row.get::<_, String>(1)).unwrap();
            r.collect::<rusqlite::Result<Vec<_>>>().unwrap()
        };
        for c in ["favorite", "antenna", "region"] {
            assert!(cols.contains(&c.to_string()), "missing column {c}");
        }
    }
}
