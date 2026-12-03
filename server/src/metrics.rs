//! История метрик хоста для графиков админ-панели.
//!
//! Контракт: Docs/CONTRACT.md §5 (`/api/v1/admin/metrics`);
//! Docs/SPEC-ADMIN.md §6.1. Точки снимаются фоновым заданием каждые
//! [`STEP_SEC`] секунд и живут в кольце в памяти: после перезапуска
//! история начинается заново, в БД не пишется.

use std::{
    collections::VecDeque,
    path::Path,
    sync::{Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::Serialize;

/// Шаг съёма метрик в секундах.
pub const STEP_SEC: i64 = 10;
/// Ёмкость кольца: 30 минут при шаге 10 секунд.
pub const CAPACITY: usize = 180;

/// Одна точка истории метрик.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Sample {
    /// Момент съёма, миллисекунды Unix.
    pub ts: i64,
    /// Загрузка ЦП системы, 0–100; на не-Linux и при первой выборке — 0.
    pub cpu_percent: f64,
    pub mem_used_bytes: u64,
    pub mem_total_bytes: u64,
    pub disk_free_bytes: u64,
    pub disk_total_bytes: u64,
    /// RSS процесса сервера.
    pub rss_bytes: u64,
}

/// Кольцо точек и предыдущая выборка `/proc/stat` для дельты ЦП.
#[derive(Debug, Default)]
pub struct MetricsHistory {
    samples: Mutex<VecDeque<Sample>>,
    last_cpu: Mutex<Option<(u64, u64)>>,
}

impl MetricsHistory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Снимает точку: ЦП, память, диск с данными и RSS процесса.
    ///
    /// Блокирующая работа (чтение `/proc`, опрос sysinfo); вызывать из
    /// `spawn_blocking`.
    pub fn sample(&self, db_path: &Path) -> Sample {
        let (mem_total_bytes, mem_used_bytes) = memory_usage();
        let (disk_total_bytes, disk_free_bytes) = disk_usage(db_path);
        Sample {
            ts: now_ms(),
            cpu_percent: self.cpu_percent(),
            mem_used_bytes,
            mem_total_bytes,
            disk_free_bytes,
            disk_total_bytes,
            rss_bytes: rss_bytes(),
        }
    }

    /// Кладёт точку в кольцо, вытесняя самую старую при переполнении.
    pub fn record(&self, sample: Sample) {
        let mut samples = lock(&self.samples);
        if samples.len() == CAPACITY {
            samples.pop_front();
        }
        samples.push_back(sample);
    }

    /// Последняя снятая точка.
    pub fn latest(&self) -> Option<Sample> {
        lock(&self.samples).back().cloned()
    }

    /// Точки окна `minutes` минут до `now_ms`, по возрастанию `ts`.
    pub fn series(&self, minutes: i64, now_ms: i64) -> Vec<Sample> {
        let since = now_ms - minutes.saturating_mul(60_000);
        let samples = lock(&self.samples);
        let mut items: Vec<Sample> = samples
            .iter()
            .filter(|sample| sample.ts >= since)
            .cloned()
            .collect();
        items.sort_by_key(|sample| sample.ts);
        items
    }

    /// Текущее число точек в кольце.
    #[cfg(test)]
    pub fn count(&self) -> usize {
        lock(&self.samples).len()
    }

    /// Загрузка ЦП по дельте `/proc/stat`; первая выборка и не-Linux — 0.
    fn cpu_percent(&self) -> f64 {
        #[cfg(target_os = "linux")]
        {
            let Some((total, idle)) = read_proc_stat() else {
                return 0.0;
            };
            let mut prev = lock(&self.last_cpu);
            let Some((prev_total, prev_idle)) = *prev else {
                *prev = Some((total, idle));
                return 0.0;
            };
            *prev = Some((total, idle));
            let total_delta = total.saturating_sub(prev_total);
            let idle_delta = idle.saturating_sub(prev_idle);
            if total_delta == 0 {
                return 0.0;
            }
            let busy = total_delta.saturating_sub(idle_delta);
            (busy as f64 * 100.0 / total_delta as f64).clamp(0.0, 100.0)
        }
        #[cfg(not(target_os = "linux"))]
        {
            // Поле нужно только Linux-ветке, но не должно считаться мёртвым.
            let _ = &self.last_cpu;
            0.0
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|err| err.into_inner())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |delta| {
            i64::try_from(delta.as_millis()).unwrap_or(i64::MAX)
        })
}

/// Объём и свободное место файловой системы с данными: диск, содержащий
/// `MM_DB`, иначе `/`, иначе самый большой.
fn disk_usage(db_path: &Path) -> (u64, u64) {
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let mut target = db_path
        .canonicalize()
        .unwrap_or_else(|_| db_path.to_path_buf())
        .to_string_lossy()
        .to_lowercase();
    // Windows canonicalize возвращает verbatim-путь `\\?\C:\…`.
    if let Some(stripped) = target.strip_prefix(r"\\?\") {
        target = stripped.to_string();
    }
    let mount = |disk: &&sysinfo::Disk| disk.mount_point().to_string_lossy().to_lowercase();
    let disk = disks
        .list()
        .iter()
        .filter(|disk| target.starts_with(&mount(disk)))
        .max_by_key(|disk| disk.mount_point().as_os_str().len())
        .or_else(|| {
            disks
                .list()
                .iter()
                .find(|disk| disk.mount_point() == Path::new("/"))
        })
        .or_else(|| disks.list().iter().max_by_key(|disk| disk.total_space()));
    disk.map_or((0, 0), |disk| (disk.total_space(), disk.available_space()))
}

/// Память: Linux — `/proc/meminfo` (`MemTotal`, `MemAvailable`),
/// иначе — `sysinfo`.
fn memory_usage() -> (u64, u64) {
    #[cfg(target_os = "linux")]
    if let Some(usage) = read_proc_meminfo() {
        return usage;
    }
    let mut system = sysinfo::System::new();
    system.refresh_memory();
    (system.total_memory(), system.used_memory())
}

/// RSS процесса: Linux — `VmRSS` из `/proc/self/status`, иначе — `sysinfo`.
fn rss_bytes() -> u64 {
    #[cfg(target_os = "linux")]
    if let Some(rss) = read_proc_rss() {
        return rss;
    }
    let mut system = sysinfo::System::new();
    system.refresh_processes();
    system
        .process(sysinfo::Pid::from_u32(std::process::id()))
        .map_or(0, sysinfo::Process::memory)
}

#[cfg(target_os = "linux")]
fn read_proc_stat() -> Option<(u64, u64)> {
    let content = std::fs::read_to_string("/proc/stat").ok()?;
    let line = content.lines().next()?;
    let mut fields = line.split_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    let ticks: Vec<u64> = fields.filter_map(|field| field.parse().ok()).collect();
    // user nice system idle iowait irq softirq steal …
    if ticks.len() < 4 {
        return None;
    }
    let total: u64 = ticks.iter().take(8).sum();
    let idle = ticks[3] + ticks.get(4).copied().unwrap_or(0);
    Some((total, idle))
}

#[cfg(target_os = "linux")]
fn read_proc_meminfo() -> Option<(u64, u64)> {
    let content = std::fs::read_to_string("/proc/meminfo").ok()?;
    let mut total_kib = None;
    let mut available_kib = None;
    for line in content.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else {
            continue;
        };
        match key {
            "MemTotal:" => {
                total_kib = parts.next().and_then(|value| value.parse::<u64>().ok());
            }
            "MemAvailable:" => {
                available_kib = parts.next().and_then(|value| value.parse::<u64>().ok());
            }
            _ => {}
        }
    }
    let total_kib = total_kib?;
    let available_kib = available_kib.unwrap_or(0).min(total_kib);
    Some((total_kib * 1024, (total_kib - available_kib) * 1024))
}

#[cfg(target_os = "linux")]
fn read_proc_rss() -> Option<u64> {
    let content = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in content.lines() {
        if let Some(value) = line.strip_prefix("VmRSS:") {
            let kib: u64 = value.split_whitespace().next()?.parse().ok()?;
            return Some(kib * 1024);
        }
    }
    None
}
