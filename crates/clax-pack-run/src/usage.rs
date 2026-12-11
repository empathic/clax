//! What a library call's compute is, in script compute's base. Kept apart
//! from the call itself, since nothing here is what a library observes
//! ([`crate::LIBRARY_RUNTIME`]).

use crate::call::LibraryUsage;
use clax_store::credits::compute_qty;

impl LibraryUsage {
    /// Its compute in script compute's base (MiB·ms): its CPU at the
    /// larger of the memory limit and the peak, in MiB rounded up
    /// ([`compute_qty`]). For a call that called other packs' libraries,
    /// the usage is the whole tree's (the Pack API reference, 8.10, "One
    /// budget"). A pack's test cases are measured the same way
    /// ([`crate::run_cases_metered`]).
    #[must_use]
    pub fn compute(&self) -> i64 {
        let memory = self.memory_bytes.max(self.mem_peak_bytes);
        let mib = u32::try_from(memory.div_ceil(1 << 20)).unwrap_or(u32::MAX);
        compute_qty(self.cpu_us, mib)
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use crate::call::LibraryUsage;
    use clax_store::credits::compute_qty;

    #[test]
    fn compute_is_the_cpu_at_the_larger_of_limit_and_peak() {
        let usage = LibraryUsage {
            cpu_us: 2_000_000,
            memory_bytes: 64 << 20,
            mem_peak_bytes: 10 << 20,
            ..LibraryUsage::default()
        };
        assert_eq!(usage.compute(), compute_qty(2_000_000, 64));
        // A peak over the limit is what is measured, in MiB rounded up.
        let over = LibraryUsage {
            mem_peak_bytes: (200 << 20) + 1,
            ..usage
        };
        assert_eq!(over.compute(), compute_qty(2_000_000, 201));
    }
}
