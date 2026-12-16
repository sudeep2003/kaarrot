use sysinfo::{Disks, System, MINIMUM_CPU_UPDATE_INTERVAL};

use kaarrot_core::SystemMetrics;

fn disk_used_percent(total: u64, avail: u64) -> f32 {
    if total == 0 {
        return 0.0;
    }
    let used = total.saturating_sub(avail);
    ((used as f64 / total as f64 * 100.0) as f32).clamp(0.0, 100.0)
}

fn read(sys: &System) -> SystemMetrics {
    let disks = Disks::new_with_refreshed_list();
    let (mut total, mut avail) = (0u64, 0u64);
    for d in disks.list() {
        total += d.total_space();
        avail += d.available_space();
    }
    let disk = disk_used_percent(total, avail);

    SystemMetrics {
        cpu: sys.global_cpu_usage(),
        ram_used_mb: sys.used_memory() / 1024 / 1024,
        ram_total_mb: sys.total_memory() / 1024 / 1024,
        disk,
        uptime_secs: System::uptime(),
    }
}

pub struct SystemSampler {
    sys: System,
}

impl SystemSampler {
    pub fn new() -> Self {
        let mut sys = System::new();
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        Self { sys }
    }

    pub fn sample(&mut self) -> SystemMetrics {
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        read(&self.sys)
    }
}

impl Default for SystemSampler {
    fn default() -> Self {
        Self::new()
    }
}

pub async fn sample_once() -> SystemMetrics {
    let mut sys = System::new();
    sys.refresh_cpu_usage();
    tokio::time::sleep(MINIMUM_CPU_UPDATE_INTERVAL).await;
    sys.refresh_cpu_usage();
    sys.refresh_memory();
    read(&sys)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::disk_used_percent;

    #[test]
    fn more_available_than_total_does_not_panic_or_wrap() {
        assert_eq!(disk_used_percent(100, 150), 0.0);
    }

    #[test]
    fn no_mounted_volumes_reports_zero() {
        assert_eq!(disk_used_percent(0, 0), 0.0);
    }

    #[test]
    fn ordinary_readings_are_a_percentage() {
        assert_eq!(disk_used_percent(100, 25), 75.0);
        assert_eq!(disk_used_percent(100, 100), 0.0);
        assert_eq!(disk_used_percent(100, 0), 100.0);
    }
}
