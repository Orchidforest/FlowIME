//! FlowSpatial 的端侧档案，复用本地学习日志的事务与清除流程。

use std::collections::VecDeque;
use std::path::Path;
use std::time::Duration;

use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};
use sha2::{Digest, Sha256};

use crate::error::Result;
use crate::user_dictionary::journal::{ensure_schema, open_database};

use super::{BUCKET_SIZE, BUCKETS, Bucket, KeyRect, PersonalSpatial, Stats};

const MAX_PROFILES: u32 = 8;
const STAT_BYTES: usize = 4 + 8 + 8;
const BUCKET_BYTES: usize = 4 + 26 * STAT_BYTES;
const MAX_BYTES: usize = BUCKETS * BUCKET_BYTES;

fn key(rects: &[KeyRect; 26]) -> [u8; 32] {
    // 平台的短期 geometry ID 与 DefaultHasher 都不能当成存储协议。
    let mut digest = Sha256::new();
    digest.update(b"FlowSpatial profile v1\0");
    for &value in rects.iter().flatten() {
        let bits = if value == 0.0 { 0 } else { value.to_bits() };
        digest.update(bits.to_le_bytes());
    }
    digest.finalize().into()
}

fn encode(buckets: &VecDeque<Bucket>) -> Vec<u8> {
    let mut data = Vec::with_capacity(buckets.len() * BUCKET_BYTES);
    for bucket in buckets {
        data.extend_from_slice(&bucket.count.to_le_bytes());
        for stat in bucket.keys {
            data.extend_from_slice(&stat.n.to_le_bytes());
            data.extend_from_slice(&stat.sx.to_le_bytes());
            data.extend_from_slice(&stat.sy.to_le_bytes());
        }
    }
    data
}

fn decode(data: &[u8]) -> Option<VecDeque<Bucket>> {
    if data.len() > MAX_BYTES || !data.len().is_multiple_of(BUCKET_BYTES) {
        return None;
    }
    let mut buckets = VecDeque::new();
    for bytes in data.chunks_exact(BUCKET_BYTES) {
        let count = u32::from_le_bytes(bytes[..4].try_into().ok()?);
        if count == 0
            || count > BUCKET_SIZE
            || buckets
                .back()
                .is_some_and(|b: &Bucket| b.count != BUCKET_SIZE)
        {
            return None;
        }
        let mut keys = [Stats::default(); 26];
        for (stat, raw) in keys.iter_mut().zip(bytes[4..].chunks_exact(STAT_BYTES)) {
            let n = u32::from_le_bytes(raw[..4].try_into().ok()?);
            let sx = f64::from_le_bytes(raw[4..12].try_into().ok()?);
            let sy = f64::from_le_bytes(raw[12..].try_into().ok()?);
            if n > BUCKET_SIZE
                || !sx.is_finite()
                || sx.abs() > f64::from(n)
                || !sy.is_finite()
                || sy.abs() > f64::from(n)
            {
                return None;
            }
            *stat = Stats { n, sx, sy };
        }
        if keys.iter().map(|stat| stat.n).sum::<u32>() != count {
            return None;
        }
        buckets.push_back(Bucket { count, keys });
    }
    Some(buckets)
}

fn read(db: &Connection, profile: &[u8]) -> Result<VecDeque<Bucket>> {
    let payload: Option<Vec<u8>> = db
        .query_row(
            "SELECT payload FROM flow_spatial_profiles WHERE profile=?1 AND length(payload)<=?2",
            params![profile, MAX_BYTES as u32],
            |row| row.get(0),
        )
        .optional()?;
    Ok(payload.as_deref().and_then(decode).unwrap_or_default())
}

pub(super) fn load(path: &Path, rects: &[KeyRect; 26]) -> Result<VecDeque<Bucket>> {
    let journal = open_database(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    // 候选查询不等词库维护锁；日志不可用时按通用模型继续。
    journal.busy_timeout(Duration::ZERO)?;
    read(&journal, &key(rects))
}

pub(super) fn record(
    path: &Path,
    rects: &[KeyRect; 26],
    model: &mut PersonalSpatial,
    observations: &[(usize, f64, f64)],
) -> Result<()> {
    let journal = open_database(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    )?;
    journal.busy_timeout(Duration::ZERO)?;
    let mode: String = journal.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
    if mode.eq_ignore_ascii_case("wal") {
        journal.pragma_update(None, "synchronous", "NORMAL")?;
    }
    let tx = Transaction::new_unchecked(&journal, TransactionBehavior::Immediate)?;
    if !tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='flow_spatial_profiles')",
        [],
        |row| row.get::<_, bool>(0),
    )? {
        ensure_schema(&tx)?;
    }
    let profile = key(rects);
    let buckets = read(&tx, &profile)?;
    let mut next = PersonalSpatial {
        rects: Some(*rects),
        ..PersonalSpatial::default()
    };
    if buckets == model.buckets {
        next.buckets = buckets;
        next.offsets = model.offsets;
        next.since_fit = model.since_fit;
    } else {
        next.restore(buckets);
    }
    next.apply(observations);
    let payload = encode(&next.buckets);
    tx.execute(
        "INSERT INTO flow_spatial_profiles(profile,payload,touched)
         VALUES(?1,?2,(SELECT coalesce(max(touched),0)+1 FROM flow_spatial_profiles))
         ON CONFLICT(profile) DO UPDATE SET payload=excluded.payload,touched=excluded.touched",
        params![&profile[..], payload],
    )?;
    // 只保留最近学习过的布局，避免反复调整键盘尺寸让档案无界增长。
    tx.execute(
        "DELETE FROM flow_spatial_profiles WHERE profile IN (
            SELECT profile FROM flow_spatial_profiles ORDER BY touched DESC,profile
            LIMIT -1 OFFSET ?1
         )",
        [MAX_PROFILES],
    )?;
    tx.commit()?;
    model.buckets = next.buckets;
    model.offsets = next.offsets;
    model.since_fit = next.since_fit;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flow_spatial_rejects_corrupt_and_oversized_profiles() {
        let mut model = PersonalSpatial::default();
        model.add(0, 0.25, -0.5);
        let payload = encode(&model.buckets);
        assert_eq!(decode(&payload).unwrap(), model.buckets);
        assert!(decode(&payload[..payload.len() - 1]).is_none());
        let mut bad = payload;
        bad[8..16].copy_from_slice(&f64::NAN.to_le_bytes());
        assert!(decode(&bad).is_none());
        assert!(decode(&vec![0; MAX_BYTES + BUCKET_BYTES]).is_none());
    }

    #[test]
    fn flow_spatial_keeps_eight_most_recently_learned_layouts() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("user.db");
        for i in 0..=MAX_PROFILES {
            let mut model = PersonalSpatial::new(Some(journal.clone()));
            let mut rects = [[0.0, 0.0, 1.0, 1.0]; 26];
            rects[0][2] += i as f32;
            model.bind(&rects);
            record(&journal, &rects, &mut model, &[(0, 0.1, 0.0)]).unwrap();
        }
        let first = [[0.0, 0.0, 1.0, 1.0]; 26];
        let mut second = first;
        second[0][2] = 2.0;
        assert!(load(&journal, &first).unwrap().is_empty());
        assert_eq!(load(&journal, &second).unwrap().len(), 1);
        let db = open_database(&journal, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let count: u32 = db
            .query_row("SELECT count(*) FROM flow_spatial_profiles", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(count, MAX_PROFILES);
    }
}
