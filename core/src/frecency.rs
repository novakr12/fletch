use crate::config::data_dir;
use crate::{now_unix_secs, write_file_atomic};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const HALF_LIFE_SECS: f64 = 14.0 * 24.0 * 3600.0;
const DAY_SECS: f64 = 24.0 * 3600.0;
const RECENCY_BONUS: f64 = 2.0;
const MAX_ENTRIES: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrecencyEntry {
    pub count: u64,
    pub last_used: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrecencyStore {
    pub entries: HashMap<String, FrecencyEntry>,
}

pub fn frecency_path() -> PathBuf {
    data_dir().join("frecency.json")
}

impl FrecencyStore {
    pub fn load() -> Self {
        Self::load_from(&frecency_path())
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        match serde_json::from_str(&raw) {
            Ok(store) => store,
            Err(_) => {
                crate::backup_corrupt_file(path);
                Self::default()
            }
        }
    }

    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        let json = serde_json::to_vec(self).map_err(io::Error::other)?;
        write_file_atomic(path, &json)
    }

    pub fn record(&mut self, id: &str) {
        self.record_at(id, now_unix_secs());
    }

    pub fn record_at(&mut self, id: &str, now_secs: u64) {
        let entry = self.entries.entry(id.to_string()).or_insert(FrecencyEntry {
            count: 0,
            last_used: now_secs,
        });
        entry.count = entry.count.saturating_add(1);
        entry.last_used = entry.last_used.max(now_secs);

        if self.entries.len() > MAX_ENTRIES + 200 {
            self.trim_at(now_secs, MAX_ENTRIES);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn score(&self, id: &str) -> f64 {
        self.score_at(id, now_unix_secs())
    }

    pub fn score_at(&self, id: &str, now_secs: u64) -> f64 {
        let Some(entry) = self.entries.get(id) else {
            return 0.0;
        };
        Self::entry_score(*entry, now_secs)
    }

    // 14-day half-life on total usage plus a linear 24-hour boost so recent picks surface quickly.
    fn entry_score(entry: FrecencyEntry, now_secs: u64) -> f64 {
        let age = now_secs.saturating_sub(entry.last_used) as f64;
        let decay = 0.5_f64.powf(age / HALF_LIFE_SECS);
        let recency_bonus = if age < DAY_SECS {
            RECENCY_BONUS * (1.0 - age / DAY_SECS)
        } else {
            0.0
        };
        (entry.count as f64) * decay + recency_bonus
    }

    // Partition in linear time to keep the top entries without sorting the full map.
    fn trim_at(&mut self, now_secs: u64, keep: usize) {
        if self.entries.len() <= keep {
            return;
        }
        let mut ranked: Vec<(String, f64)> = self
            .entries
            .iter()
            .map(|(k, v)| (k.clone(), Self::entry_score(*v, now_secs)))
            .collect();
        ranked.select_nth_unstable_by(keep, |a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        for (key, _) in ranked.into_iter().skip(keep) {
            self.entries.remove(&key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_life_decay_and_recency_bonus() {
        let mut store = FrecencyStore::default();
        let t0 = 1_700_000_000;
        for _ in 0..4 {
            store.record_at("app:a", t0);
        }
        let score_now = store.score_at("app:a", t0);
        // count=4 * 1.0 + 2.0 bonus = 6.0
        assert!((score_now - 6.0).abs() < 1e-6, "got {score_now}");

        let half_life = (14 * 24 * 3600) as u64;
        let score_14d = store.score_at("app:a", t0 + half_life);
        // count=4 * 0.5 + 0.0 bonus = 2.0
        assert!((score_14d - 2.0).abs() < 1e-6, "got {score_14d}");

        let score_12h = store.score_at("app:a", t0 + 12 * 3600);
        assert!(score_12h > score_14d && score_12h < score_now);
    }

    #[test]
    fn frequency_ranks_above_single_recent_use_when_close() {
        let mut store = FrecencyStore::default();
        let t0 = 1_700_000_000;
        for _ in 0..10 {
            store.record_at("app:frequent", t0);
        }
        store.record_at("app:once", t0 + 3600);
        assert!(store.score_at("app:frequent", t0 + 3600) > store.score_at("app:once", t0 + 3600));
    }

    #[test]
    fn trim_caps_at_max_entries() {
        let mut store = FrecencyStore::default();
        let t0 = 1_700_000_000;
        store.record_at("app:old", t0);
        for i in 0..MAX_ENTRIES + 200 {
            store.record_at(&format!("app:{i}"), t0 + 100_000);
        }
        assert_eq!(store.entries.len(), MAX_ENTRIES);
        assert!(!store.entries.contains_key("app:old"));
    }

    #[test]
    fn save_and_load_round_trip() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "fletch-frecency-{}-{nanos}.json",
            std::process::id()
        ));
        let mut store = FrecencyStore::default();
        store.record_at("app:firefox", 1_700_000_000);
        store.save_to(&path).expect("save frecency");
        let loaded = FrecencyStore::load_from(&path);
        let _ = fs::remove_file(&path);
        assert_eq!(loaded, store);
    }
}
