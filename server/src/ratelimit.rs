//! Простые лимитеры в памяти с фиксированным окном.

use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

struct Window {
    count: u32,
    reset_at: Instant,
}

/// Лимитер по ключу (IP, сессия, IP+email).
pub struct RateLimiter {
    limit: u32,
    window: Duration,
    entries: Mutex<HashMap<String, Window>>,
}

impl RateLimiter {
    pub fn new(limit: u32, window: Duration) -> Self {
        Self {
            limit,
            window,
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// Проверяет лимит, не расходуя попытку.
    pub fn check(&self, key: &str) -> Result<(), u64> {
        let now = Instant::now();
        let mut entries = self.lock();
        prune(&mut entries, now);
        match entries.get(key) {
            Some(entry) if entry.count >= self.limit => Err(retry_after(entry, now)),
            _ => Ok(()),
        }
    }

    /// Расходует одну попытку.
    pub fn record(&self, key: &str) {
        let now = Instant::now();
        let mut entries = self.lock();
        prune(&mut entries, now);
        let entry = entries.entry(key.to_string()).or_insert_with(|| Window {
            count: 0,
            reset_at: now + self.window,
        });
        entry.count = entry.count.saturating_add(1);
    }

    /// Атомарно проверяет лимит и расходует попытку.
    pub fn hit(&self, key: &str) -> Result<(), u64> {
        let now = Instant::now();
        let mut entries = self.lock();
        prune(&mut entries, now);
        let entry = entries.entry(key.to_string()).or_insert_with(|| Window {
            count: 0,
            reset_at: now + self.window,
        });
        if entry.count >= self.limit {
            return Err(retry_after(entry, now));
        }
        entry.count = entry.count.saturating_add(1);
        Ok(())
    }

    pub fn clear(&self, key: &str) {
        self.lock().remove(key);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Window>> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn prune(entries: &mut HashMap<String, Window>, now: Instant) {
    entries.retain(|_, entry| entry.reset_at > now);
}

fn retry_after(entry: &Window, now: Instant) -> u64 {
    entry
        .reset_at
        .saturating_duration_since(now)
        .as_secs()
        .max(1)
}
