//! Local OCR checkpoints. No source path, pixels or thumbnail is stored.
use crate::ocr::Reading;
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::{path::Path, sync::Mutex};

pub struct Cache {
    db: Mutex<Connection>,
    version: [u8; 32],
}

impl Cache {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(2))?;
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
            CREATE TABLE IF NOT EXISTS scans (hash BLOB PRIMARY KEY, version BLOB NOT NULL, result TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS corrections (hash BLOB PRIMARY KEY, value TEXT NOT NULL);")?;
        let mut h = Sha256::new();
        h.update(include_bytes!("../models/watermark.onnx"));
        h.update(include_bytes!("../models/candidate.onnx"));
        h.update(include_bytes!("../models/review.onnx"));
        h.update(include_bytes!("ocr.rs"));
        h.update(include_bytes!("locate.rs"));
        h.update(include_bytes!("photo.rs"));
        Ok(Self {
            db: Mutex::new(db),
            version: h.finalize().into(),
        })
    }
    pub fn get(&self, hash: &[u8; 32]) -> Option<Reading> {
        let db = self.db.lock().ok()?;
        let s: String = db
            .query_row(
                "SELECT result FROM scans WHERE hash=? AND version=?",
                params![hash, self.version],
                |row| row.get(0),
            )
            .ok()?;
        serde_json::from_str(&s).ok()
    }
    pub fn put(&self, hash: &[u8; 32], result: &Reading) -> Result<()> {
        self.db.lock().unwrap().execute(
            "INSERT OR REPLACE INTO scans VALUES(?,?,?)",
            params![hash, self.version, serde_json::to_string(result)?],
        )?;
        Ok(())
    }
    pub fn manual(&self, hash: &[u8; 32]) -> Result<Option<String>> {
        Ok(self
            .db
            .lock()
            .unwrap()
            .query_row(
                "SELECT value FROM corrections WHERE hash=?",
                [hash],
                |row| row.get(0),
            )
            .optional()?)
    }
    pub fn edit(&self, hash: &[u8; 32], value: &str) -> Result<()> {
        let db = self.db.lock().unwrap();
        if value.is_empty() {
            db.execute("DELETE FROM corrections WHERE hash=?", [hash])?;
        } else {
            db.execute(
                "INSERT OR REPLACE INTO corrections VALUES(?,?)",
                params![hash, value],
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn model_change_invalidates_only_auto() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let key = [5; 32];
        {
            let c = Cache::open(&path).unwrap();
            c.put(&key, &Reading::default()).unwrap();
            c.edit(&key, "2026-11-03 14:25").unwrap();
        }
        let mut c = Cache::open(&path).unwrap();
        assert!(c.get(&key).is_some());
        assert!(c.get(&[6; 32]).is_none());
        c.version[0] ^= 1;
        assert!(c.get(&key).is_none());
        assert_eq!(c.manual(&key).unwrap().unwrap(), "2026-11-03 14:25");
        c.edit(&key, "").unwrap();
        assert!(c.manual(&key).unwrap().is_none());
    }
}
