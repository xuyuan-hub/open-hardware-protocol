use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{path::Path, sync::Mutex, time::Duration};

pub struct Journal(Mutex<Connection>);
impl Journal {
    pub fn open(path: Option<&Path>) -> Result<Self> {
        let c = if let Some(path) = path {
            Connection::open(path)?
        } else {
            Connection::open_in_memory()?
        };
        c.busy_timeout(Duration::from_secs(5))?;
        c.execute_batch("PRAGMA synchronous=FULL;
            CREATE TABLE IF NOT EXISTS jobs(id TEXT PRIMARY KEY, target TEXT NOT NULL, digest BLOB NOT NULL, receipt TEXT NOT NULL, held INTEGER NOT NULL);
            CREATE INDEX IF NOT EXISTS jobs_by_uuid ON jobs(id COLLATE NOCASE);
            CREATE UNIQUE INDEX IF NOT EXISTS one_claim ON jobs(target) WHERE held=1;
            CREATE TABLE IF NOT EXISTS counters(target TEXT PRIMARY KEY, n INTEGER NOT NULL);")?;
        Ok(Self(Mutex::new(c)))
    }
    /// New UUIDs always have the same spelling, even for simultaneous callers.
    /// Preserve pre-existing spelling because it was included in the request digest.
    pub fn request_key(&self, id: &str) -> Result<String> {
        let db = self.0.lock().unwrap();
        let mut stmt = db.prepare("SELECT id FROM jobs WHERE id=?1 COLLATE NOCASE LIMIT 2")?;
        let mut keys = stmt.query([id])?;
        let Some(row) = keys.next()? else {
            return Ok(id.to_ascii_lowercase());
        };
        let key = row.get(0)?;
        // Never choose between two receipts from an older installation.
        ensure!(keys.next()?.is_none(), "REQUEST_CONFLICT");
        Ok(key)
    }
    pub fn get(&self, id: &str) -> Result<Value> {
        let row: String = self
            .0
            .lock()
            .unwrap()
            .query_row("SELECT receipt FROM jobs WHERE id=?1", [id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| anyhow::anyhow!("JOB_NOT_FOUND"))?;
        Ok(serde_json::from_str(&row)?)
    }
    /// Commit a claim before any external I/O. Only unassigned tickets can be retried.
    pub fn claim(
        &self,
        id: &str,
        name: &str,
        args: &Value,
        receipt: &Value,
    ) -> Result<Option<Value>> {
        let digest = Sha256::digest(serde_json::to_vec(&(name, args))?).to_vec();
        let mut db = self.0.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let saved: Option<(Vec<u8>, String, bool)> = tx
            .query_row(
                "SELECT digest,receipt,held FROM jobs WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((hash, raw, held)) = saved {
            ensure!(digest == hash, "REQUEST_CONFLICT");
            let last: Value = serde_json::from_str(&raw)?;
            if held || last["state"] != "queued" || last["actual_device_id"] != Value::Null {
                return Ok(Some(last));
            }
        }
        let target = args["target_id"].as_str().unwrap();
        let held: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM jobs WHERE target=?1 AND held=1)",
            [target],
            |r| r.get(0),
        )?;
        ensure!(!held, "DEVICE_HELD");
        tx.execute("INSERT INTO jobs VALUES (?1,?2,?3,?4,1) ON CONFLICT(id) DO UPDATE SET receipt=excluded.receipt,held=1",params![id,target,digest,receipt.to_string()])?;
        tx.commit()?;
        Ok(None)
    }
    pub fn finish(&self, id: &str, out: &Value) -> Result<()> {
        let changed = self.0.lock().unwrap().execute(
            "UPDATE jobs SET receipt=?2,held=?3 WHERE id=?1 AND held=1",
            params![id, out.to_string(), out["state"] == "review"],
        )?;
        ensure!(changed == 1, "LOST_CLAIM");
        Ok(())
    }
    pub fn next_header(&self, id: &str) -> Result<u32> {
        Ok(self.0.lock().unwrap().query_row("INSERT INTO counters VALUES(?1,0) ON CONFLICT(target) DO UPDATE SET n=(n+1)%4294967296 RETURNING n",[id],|r|r.get(0))?)
    }
    pub fn release(&self, id: &str) -> Result<()> {
        let mut v = self.get(id)?;
        v["state"] = "review".into();
        v["evidence"] = "operator_released_after_inspection".into();
        let changed = self.0.lock().unwrap().execute(
            "UPDATE jobs SET held=0,receipt=?2 WHERE id=?1 AND held=1",
            params![id, v.to_string()],
        )?;
        ensure!(changed == 1, "NOT_HELD");
        Ok(())
    }
}

#[test]
fn legacy_uppercase_receipt_is_found_after_restart_and_ambiguity_is_reported() {
    use serde_json::json;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("simulated.sqlite3");
    let mut args =
        json!({"request_id":"d34b3589-1293-44cf-a271-c2f15d7a2f00","target_id":"shared-labels"});
    let key = args["request_id"].as_str().unwrap().to_owned();
    let upper = key.to_ascii_uppercase();
    args["request_id"] = upper.clone().into();
    let digest = Sha256::digest(serde_json::to_vec(&("label_print_v2", &args)).unwrap()).to_vec();
    let old = json!({"request_id":upper,"state":"submitted","evidence":"previous_install"});
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE jobs(id TEXT PRIMARY KEY,target TEXT,digest BLOB,receipt TEXT,held INTEGER)",
    )
    .unwrap();
    db.execute(
        "INSERT INTO jobs VALUES (?1,'shared-labels',?2,?3,0)",
        rusqlite::params![upper, digest, old.to_string()],
    )
    .unwrap();
    drop(db);
    let journal = Journal::open(Some(&path)).unwrap();
    let resolved = journal.request_key(&key).unwrap();
    assert_eq!(resolved, upper);
    assert_eq!(
        journal
            .claim(&resolved, "label_print_v2", &args, &json!({}))
            .unwrap(),
        Some(old)
    );
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute(
        "INSERT INTO jobs SELECT ?1,target,digest,receipt,held FROM jobs",
        [&key],
    )
    .unwrap();
    assert_eq!(
        journal.request_key(&key).unwrap_err().to_string(),
        "REQUEST_CONFLICT"
    );
}
impl Journal {
    pub fn sim_cancel(&self, id: &str, out: &Value) -> Result<()> {
        self.0.lock().unwrap().execute(
            "UPDATE jobs SET receipt=?2 WHERE id=?1",
            params![id, out.to_string()],
        )?;
        Ok(())
    }
}
