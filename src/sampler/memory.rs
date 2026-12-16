use mach2::kern_return::KERN_SUCCESS;
use mach2::mach_types::host_t;
use mach2::vm_types::natural_t;
use std::mem;

const HOST_VM_INFO: i32 = 2;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VmStatistics {
    free_count: natural_t,
    active_count: natural_t,
    inactive_count: natural_t,
    wire_count: natural_t,
    zero_fill_count: natural_t,
    reactivations: natural_t,
    pageins: natural_t,
    pageouts: natural_t,
    faults: natural_t,
    cow_faults: natural_t,
    lookups: natural_t,
    hits: natural_t,
    purgeable_count: natural_t,
    purges: natural_t,
    speculative_count: natural_t,
}

#[allow(clashing_extern_declarations)]
extern "C" {
    fn mach_host_self() -> host_t;
    #[link_name = "host_statistics"]
    fn host_statistics_vm(
        host: host_t,
        flavor: i32,
        host_info: *mut VmStatistics,
        count: *mut u32,
    ) -> i32;
    fn host_page_size(host: host_t, page_size: *mut u32) -> i32;
}

#[derive(Clone, Copy, Debug)]
pub struct MemoryInfo {
    pub free_bytes: u64,
    pub active_bytes: u64,
    pub inactive_bytes: u64,
    pub wired_bytes: u64,
    pub total_bytes: u64,
    pub speculative_bytes: u64,
}

impl MemoryInfo {
    pub fn sample() -> Option<Self> {
        unsafe {
            let host = mach_host_self();

            let mut page_size: u32 = 0;
            if host_page_size(host, &mut page_size) != KERN_SUCCESS {
                return None;
            }

            let mut info = VmStatistics::default();
            let mut count =
                (mem::size_of::<VmStatistics>() / mem::size_of::<natural_t>()) as u32;

            let ret = host_statistics_vm(host, HOST_VM_INFO, &mut info, &mut count);
            if ret != KERN_SUCCESS {
                return None;
            }

            let ps = page_size as u64;
            let free = info.free_count as u64 * ps;
            let active = info.active_count as u64 * ps;
            let inactive = info.inactive_count as u64 * ps;
            let wired = info.wire_count as u64 * ps;
            let speculative = info.speculative_count as u64 * ps;
            let total = total_physical_memory()?;

            Some(Self {
                free_bytes: free,
                active_bytes: active,
                inactive_bytes: inactive,
                wired_bytes: wired,
                total_bytes: total,
                speculative_bytes: speculative,
            })
        }
    }

    pub fn free_gb(&self) -> f64 {
        self.free_bytes as f64 / (1024.0 * 1024.0 * 1024.0)
    }

    pub fn total_gb(&self) -> f64 {
        self.total_bytes as f64 / (1024.0 * 1024.0 * 1024.0)
    }

    pub fn available_bytes(&self) -> u64 {
        self.free_bytes + self.inactive_bytes + self.speculative_bytes
    }

    pub fn available_gb(&self) -> f64 {
        self.available_bytes() as f64 / (1024.0 * 1024.0 * 1024.0)
    }
}

const HOST_VM_INFO64: i32 = 4;

/// `struct vm_statistics64` from `<mach/vm_statistics.h>`: the 64-bit counters, which add the
/// compressor and the anonymous / file-backed split that the 32-bit flavor lacks.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VmStatistics64 {
    free_count: natural_t,
    active_count: natural_t,
    inactive_count: natural_t,
    wire_count: natural_t,
    zero_fill_count: u64,
    reactivations: u64,
    pageins: u64,
    pageouts: u64,
    faults: u64,
    cow_faults: u64,
    lookups: u64,
    hits: u64,
    purges: u64,
    purgeable_count: natural_t,
    speculative_count: natural_t,
    decompressions: u64,
    compressions: u64,
    swapins: u64,
    swapouts: u64,
    compressor_page_count: natural_t,
    throttled_count: natural_t,
    external_page_count: natural_t,
    internal_page_count: natural_t,
    total_uncompressed_pages_in_compressor: u64,
}

extern "C" {
    fn host_statistics64(
        host: host_t,
        flavor: i32,
        host_info: *mut VmStatistics64,
        count: *mut u32,
    ) -> i32;
}

/// Where physical memory is going, in the same terms as Activity Monitor's Memory tab.
/// Reported for people to read; the pressure level is not computed from it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryBreakdown {
    /// Anonymous memory apps have allocated (not purgeable).
    pub app_bytes: u64,
    /// Memory the kernel cannot page out.
    pub wired_bytes: u64,
    /// Physical memory holding compressed pages.
    pub compressed_bytes: u64,
    /// File cache and purgeable memory: given back as soon as something needs it.
    pub cached_bytes: u64,
    /// What is left: total minus the four above.
    pub free_bytes: u64,
    pub page_size: u64,
    /// Pages read back from swap since boot (a running total).
    pub swapins: u64,
    /// Pages written to swap since boot (a running total).
    pub swapouts: u64,
}

impl MemoryBreakdown {
    pub fn sample() -> Option<Self> {
        unsafe {
            let host = mach_host_self();
            let mut page_size: u32 = 0;
            if host_page_size(host, &mut page_size) != KERN_SUCCESS {
                return None;
            }
            let mut info = VmStatistics64::default();
            let mut count =
                (mem::size_of::<VmStatistics64>() / mem::size_of::<natural_t>()) as u32;
            if host_statistics64(host, HOST_VM_INFO64, &mut info, &mut count) != KERN_SUCCESS {
                return None;
            }
            Some(Self::from_pages(
                PageCounts {
                    internal: info.internal_page_count as u64,
                    external: info.external_page_count as u64,
                    purgeable: info.purgeable_count as u64,
                    wired: info.wire_count as u64,
                    compressor: info.compressor_page_count as u64,
                },
                page_size as u64,
                total_physical_memory()?,
                info.swapins,
                info.swapouts,
            ))
        }
    }

    fn from_pages(pages: PageCounts, page_size: u64, total_bytes: u64, swapins: u64, swapouts: u64) -> Self {
        let app_bytes = pages.internal.saturating_sub(pages.purgeable) * page_size;
        let wired_bytes = pages.wired * page_size;
        let compressed_bytes = pages.compressor * page_size;
        let cached_bytes = (pages.external + pages.purgeable) * page_size;
        let accounted = app_bytes + wired_bytes + compressed_bytes + cached_bytes;
        Self {
            app_bytes,
            wired_bytes,
            compressed_bytes,
            cached_bytes,
            free_bytes: total_bytes.saturating_sub(accounted),
            page_size,
            swapins,
            swapouts,
        }
    }
}

/// The page counts a breakdown is built from.
#[derive(Clone, Copy, Debug, Default)]
struct PageCounts {
    internal: u64,
    external: u64,
    purgeable: u64,
    wired: u64,
    compressor: u64,
}

fn total_physical_memory() -> Option<u64> {
    let mut size: u64 = 0;
    let mut len = mem::size_of::<u64>();
    let name = b"hw.memsize\0";
    let ret = unsafe {
        libc::sysctlbyname(
            name.as_ptr() as *const libc::c_char,
            &mut size as *mut u64 as *mut libc::c_void,
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if ret == 0 {
        Some(size)
    } else {
        None
    }
}

/// The kernel's own memory-pressure verdict — the same signal behind Activity Monitor's
/// memory-pressure graph. Unlike "free pages" or "swap used %", it accounts for compression,
/// purgeable memory and how hard the VM system is actually working.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MemoryPressureLevel {
    Normal,
    Warn,
    Critical,
    /// The sysctl is unavailable or returned a value we do not know.
    Unknown,
}

impl MemoryPressureLevel {
    /// `kern.memorystatus_vm_pressure_level`: 1 = normal, 2 = warn, 4 = critical.
    pub fn from_raw(value: u32) -> Self {
        match value {
            1 => Self::Normal,
            2 => Self::Warn,
            4 => Self::Critical,
            _ => Self::Unknown,
        }
    }

    pub fn sample() -> Self {
        let mut value: u32 = 0;
        let mut len = mem::size_of::<u32>();
        let name = b"kern.memorystatus_vm_pressure_level\0";
        let ret = unsafe {
            libc::sysctlbyname(
                name.as_ptr() as *const libc::c_char,
                &mut value as *mut u32 as *mut libc::c_void,
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if ret != 0 || len != mem::size_of::<u32>() {
            return Self::Unknown;
        }
        Self::from_raw(value)
    }
}

impl std::fmt::Display for MemoryPressureLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Normal => write!(f, "normal"),
            Self::Warn => write!(f, "warn"),
            Self::Critical => write!(f, "critical"),
            Self::Unknown => write!(f, "unknown"),
        }
    }
}

#[cfg(test)]
mod pressure_level_tests {
    use super::*;

    #[test]
    fn maps_kernel_values() {
        assert_eq!(MemoryPressureLevel::from_raw(1), MemoryPressureLevel::Normal);
        assert_eq!(MemoryPressureLevel::from_raw(2), MemoryPressureLevel::Warn);
        assert_eq!(MemoryPressureLevel::from_raw(4), MemoryPressureLevel::Critical);
    }

    #[test]
    fn unexpected_values_are_unknown_not_normal() {
        for v in [0u32, 3, 5, 8, u32::MAX] {
            assert_eq!(MemoryPressureLevel::from_raw(v), MemoryPressureLevel::Unknown);
        }
    }

    #[test]
    fn sampling_never_panics_and_is_known_on_macos() {
        // The sysctl exists on every supported macOS; a real machine reports a known level.
        assert_ne!(MemoryPressureLevel::sample(), MemoryPressureLevel::Unknown);
    }
}

#[cfg(test)]
mod breakdown_tests {
    use super::*;

    const PAGE: u64 = 16_384;
    const GB: u64 = 1024 * 1024 * 1024;

    #[test]
    fn splits_pages_the_way_activity_monitor_does() {
        let pages = PageCounts { internal: 1000, external: 400, purgeable: 100, wired: 300, compressor: 200 };
        let b = MemoryBreakdown::from_pages(pages, PAGE, 8 * GB, 7, 9);
        assert_eq!(b.app_bytes, 900 * PAGE);
        assert_eq!(b.cached_bytes, 500 * PAGE);
        assert_eq!(b.wired_bytes, 300 * PAGE);
        assert_eq!(b.compressed_bytes, 200 * PAGE);
        assert_eq!(b.free_bytes, 8 * GB - 1900 * PAGE);
        assert_eq!((b.swapins, b.swapouts), (7, 9));
    }

    #[test]
    fn free_never_underflows_when_counts_exceed_total() {
        let pages = PageCounts { internal: 10, external: 0, purgeable: 50, wired: 1_000_000, compressor: 0 };
        let b = MemoryBreakdown::from_pages(pages, PAGE, GB, 0, 0);
        assert_eq!(b.app_bytes, 0);
        assert_eq!(b.free_bytes, 0);
    }

    #[test]
    fn live_sample_accounts_for_most_of_physical_memory() {
        let b = MemoryBreakdown::sample().expect("host_statistics64 works on macOS");
        let total = total_physical_memory().unwrap();
        let used = b.app_bytes + b.wired_bytes + b.compressed_bytes + b.cached_bytes;
        assert!(b.wired_bytes > 0 && b.app_bytes > 0, "{b:?}");
        // The four categories are counted at slightly different instants, so allow slack.
        assert!(used <= total + total / 20, "{b:?} vs total {total}");
        assert!(used >= total / 4, "{b:?} vs total {total}");
    }
}
