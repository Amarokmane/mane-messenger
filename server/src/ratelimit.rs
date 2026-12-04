//! Простые лимитеры в памяти с фиксированным окном.
//!
//! Map ограничена [`MAX_ENTRIES`]: при переполнении вытесняются истёкшие
//! записи, затем самые старые. Полная очистка выполняется амортизированно,
//! а не на каждом вызове, чтобы не сканировать всю map под мьютексом.

use std::{
    collections::{HashMap, VecDeque},
    sync::Mutex,
    time::{Duration, Instant},
};

/// Максимум ключей в одном лимитере.
const MAX_ENTRIES: usize = 10_000;
/// Как часто (в вызовах) делать полную очистку истёкших записей.
const PRUNE_EVERY: u32 = 128;

struct Window {
    count: u32,
    reset_at: Instant,
}

struct Entries {
    map: HashMap<String, Window>,
    /// Порядок вставки для вытеснения самых старых ключей.
    order: VecDeque<String>,
    /// Счётчик вызовов для амортизированной очистки.
    ops: u32,
}

/// Лимитер по ключу (IP, сессия, IP+email).
pub struct RateLimiter {
    limit: u32,
    window: Duration,
    entries: Mutex<Entries>,
}

impl RateLimiter {
    pub fn new(limit: u32, window: Duration) -> Self {
        Self {
            limit,
            window,
            entries: Mutex::new(Entries {
                map: HashMap::new(),
                order: VecDeque::new(),
                ops: 0,
            }),
        }
    }

    /// Проверяет лимит, не расходуя попытку.
    pub fn check(&self, key: &str) -> Result<(), u64> {
        let now = Instant::now();
        let mut entries = self.lock();
        entries.ops = entries.ops.wrapping_add(1);
        self.maybe_prune(&mut entries, now);
        match entries.map.get(key) {
            Some(entry) if entry.reset_at > now && entry.count >= self.limit => {
                Err(retry_after(entry, now))
            }
            _ => Ok(()),
        }
    }

    /// Расходует одну попытку.
    pub fn record(&self, key: &str) {
        let now = Instant::now();
        let mut entries = self.lock();
        entries.ops = entries.ops.wrapping_add(1);
        self.maybe_prune(&mut entries, now);
        self.insert_and_count(&mut entries, key, now);
    }

    /// Атомарно проверяет лимит и расходует попытку.
    pub fn hit(&self, key: &str) -> Result<(), u64> {
        let now = Instant::now();
        let mut entries = self.lock();
        entries.ops = entries.ops.wrapping_add(1);
        self.maybe_prune(&mut entries, now);

        if let Some(entry) = entries.map.get_mut(key) {
            if entry.reset_at <= now {
                entry.count = 0;
                entry.reset_at = now + self.window;
            }
            if entry.count >= self.limit {
                return Err(retry_after(entry, now));
            }
            entry.count = entry.count.saturating_add(1);
            return Ok(());
        }

        self.insert_and_count(&mut entries, key, now);
        Ok(())
    }

    pub fn clear(&self, key: &str) {
        self.lock().map.remove(key);
    }

    /// Вставляет новую запись и расходует попытку, поддерживая размер map не
    /// выше [`MAX_ENTRIES`].
    fn insert_and_count(&self, entries: &mut Entries, key: &str, now: Instant) {
        if !entries.map.contains_key(key) {
            if entries.map.len() >= MAX_ENTRIES {
                entries.map.retain(|_, entry| entry.reset_at > now);
                while entries.map.len() >= MAX_ENTRIES {
                    let Some(oldest) = entries.order.pop_front() else {
                        break;
                    };
                    entries.map.remove(&oldest);
                }
            }
            entries.order.push_back(key.to_string());
        }

        let entry = entries
            .map
            .entry(key.to_string())
            .or_insert_with(|| Window {
                count: 0,
                reset_at: now + self.window,
            });
        if entry.reset_at <= now {
            entry.count = 0;
            entry.reset_at = now + self.window;
        }
        entry.count = entry.count.saturating_add(1);
    }

    /// Полная очистка истёкших записей раз в [`PRUNE_EVERY`] вызовов.
    fn maybe_prune(&self, entries: &mut Entries, now: Instant) {
        if entries.ops % PRUNE_EVERY != 0 {
            return;
        }
        entries.map.retain(|_, entry| entry.reset_at > now);
        entries.order.retain(|key| entries.map.contains_key(key));
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Entries> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.lock().map.len()
    }
}

fn retry_after(entry: &Window, now: Instant) -> u64 {
    entry
        .reset_at
        .saturating_duration_since(now)
        .as_secs()
        .max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_size_is_capped() {
        let limiter = RateLimiter::new(1, Duration::from_secs(60));
        for index in 0..(MAX_ENTRIES + 50) {
            let _ = limiter.hit(&format!("key-{index}"));
        }
        assert!(limiter.len() <= MAX_ENTRIES);
    }

    #[test]
    fn expired_entries_do_not_count() {
        let limiter = RateLimiter::new(1, Duration::from_millis(1));
        assert!(limiter.hit("key").is_ok());
        std::thread::sleep(Duration::from_millis(5));
        assert!(limiter.hit("key").is_ok());
        assert!(limiter.hit("key").is_err());
    }
}
