//! The build a pack's test results are kept under (the Pack API
//! reference, section 9.2: "kept by hash, API version and Clax build").
//!
//! A library's behaviour depends on more than Clax's version: the sandbox's
//! prelude, the settlement rules of section 8.8, the checks of the five `db`
//! operations and the engine. Builds that share a version can differ in
//! them, so the build key names the version, [`LIBRARY_RUNTIME`] and the
//! engine.

/// The revision of what a library observes: the library service's
/// JavaScript, settlement, the five `db` operations' checks. Raised by
/// hand with any change to them. A test pins the SHA-256 of the service's
/// JavaScript (`clax_bot_sandbox::SERVICE`), of `src/library.d.ts` and of the sources
/// of settlement, the library host, the scratch documents, a call and its
/// dependencies' calls (`src/settle.rs`, `src/host.rs`, `src/docs.rs`,
/// `src/call.rs`, `src/deps.rs`), and the Worker's crate pins, against this
/// number, its library service's driver and the job it writes for each call
/// (`crates/clax-worker/src/sandbox/tests.rs`,
/// `the_service_driver_and_its_job_pin_the_library_runtime`), so a change
/// to any of them fails until this is raised (or the change is judged not to alter
/// what a library observes) and the digests are pinned again. 2: a scratch
/// store refuses a write of an invalid variant (`clax:agents`, Pack API
/// reference 6.4), as a clax's does. 3: calls of other packs' libraries
/// (8.10). 4: both. 5: a stop after a write may have landed (a cancel,
/// or running out in a call made again) is interrupted; a dependency's
/// uncaught failure is the caller's `provider_error`. 6: one library
/// service serves every call of a clax's libraries while its owner holds
/// it (8.4): a module's top level runs once per service, what it keeps is
/// seen by later calls, and a call of another pack's library runs in the
/// same realm. 7: a dependency's call draws `Math.random` from a seed of
/// its own (8.9); a batch refused (by the gate or the store) leaves the
/// tree not landed, so later reads still ask the gate.
pub const LIBRARY_RUNTIME: u32 = 7;

/// The build key of this build on the engine named `engine`:
/// `<Clax version>+lib.<LIBRARY_RUNTIME>+<engine>`, such as
/// `0.7.1+lib.7+quickjs`. Results kept under one key are never read under
/// another.
///
/// It does not tell apart two builds of one Clax version whose host Rust
/// differs elsewhere (the QuickJS bindings, the sandbox's own checks, a
/// dependency's update): dev builds of one version share a key, so a
/// result kept by one is read by the next. Only what the test pins raises
/// it.
#[must_use]
pub fn build_key(engine: &str) -> String {
    format!(
        "{}+lib.{LIBRARY_RUNTIME}+{engine}",
        env!("CARGO_PKG_VERSION")
    )
}
