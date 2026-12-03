//! What a library call is charged: its usage on its pack's own library
//! compute line. Kept apart from the call itself, since nothing here is
//! what a library observes ([`crate::LIBRARY_RUNTIME`]).

use crate::call::LibraryUsage;
use clax_store::credits::{KeySource, Metered, compute_qty, library_line};

impl LibraryUsage {
    /// The usage to charge for a call of pack `pack`'s library, on the
    /// person's key source `key_source`: on the pack's own line
    /// ([`library_line`]), its CPU at the larger of the memory limit and
    /// the peak, in MiB rounded up ([`compute_qty`]). For a call that
    /// called other packs' libraries, `pack` is the outer call's and the
    /// usage the whole tree's (the Pack API reference, 8.10, "One
    /// budget").
    #[must_use]
    pub fn metered(&self, pack: &str, key_source: KeySource) -> Metered {
        Metered::new(library_line(pack), self.compute(), key_source)
    }

    /// Its compute in script compute's base (MiB·ms): its CPU at the
    /// larger of the memory limit and the peak, in MiB rounded up
    /// ([`compute_qty`]). A pack's test cases are measured the same way
    /// (`clax_store::credits::tests_line`).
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
    use clax_store::credits::{KeySource, compute_qty};

    #[test]
    fn metered_charges_the_pack_s_line_at_the_larger_of_limit_and_peak() {
        let usage = LibraryUsage {
            cpu_us: 2_000_000,
            memory_bytes: 64 << 20,
            mem_peak_bytes: 10 << 20,
            ..LibraryUsage::default()
        };
        let m = usage.metered("board", KeySource::Own);
        assert_eq!(m.line, "library.compute.board");
        assert_eq!(m.qty, compute_qty(2_000_000, 64));
        assert_eq!(m.key_source, KeySource::Own);
        assert!(!m.absorbed && !m.estimated && m.rate.is_none());
        // A peak over the limit is what is billed, in MiB rounded up.
        let over = LibraryUsage {
            mem_peak_bytes: (200 << 20) + 1,
            ..usage
        };
        let m = over.metered("sprints", KeySource::Instance);
        assert_eq!(m.line, "library.compute.sprints");
        assert_eq!(m.qty, compute_qty(2_000_000, 201));
    }
}
