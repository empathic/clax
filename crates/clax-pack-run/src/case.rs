//! A pack's cases, each run on a scratch store of its own (the Pack API
//! reference, sections 7.4 and 9.2).

use crate::call::{LibraryCall, LibraryEnd, LibraryLimits, LibraryUsage, call_library_at};
use crate::deps::{Deps, MemoryLevel, Tree, service_spec};
use crate::docs::ScratchDocs;
use crate::host::Nest;
use crate::journal::MemoryJournal;
use clax_bot_sandbox::{CancelToken, ErrorKind, Sandbox};
use clax_pack::{LibraryTest, Observed, ValidPack, Verdict, judge_case};

/// How many times a library test that could not be decided is run: once,
/// and once more (the Pack API reference, 9.2). No existing bound governs
/// it; the second attempt tells a busy machine from a test that cannot be
/// decided, and the suite's budget (`clax_server::pack_tests::Tests::budget`)
/// leaves room for two.
pub const ATTEMPTS: u32 = 2;

/// Runs `case` of `pack` as section 7.4 says: one call of its operation
/// on a fresh scratch store seeded from it ([`ScratchDocs`]), as its
/// owner with no db rules, in a fresh library service of `pack` and
/// `packs` (a case shares no library's memory with another, section
/// 9.2), through [`call_library_at`] with its arguments as
/// `Operation::check_args` gives them back, the clock at `0`, the seed
/// `0`, a fresh [`MemoryJournal`] and every call allowed, under
/// `limits`; and reads the whole store back. A dependency (section
/// 8.10) is answered by its library among `packs` (the clax's valid
/// packs, of the same version), on the same scratch store.
///
/// A call that runs out of CPU or memory, or that the sandbox could not
/// take, is run again on a fresh store, [`ATTEMPTS`] times in all
/// (section 9.2); if it still
/// cannot be decided, the observation says why
/// ([`Observed::inconclusive`]). So does a store that could not be made
/// or read.
///
/// Its service is run for no one ([`run_case_for`]).
pub async fn run_case(
    sandbox: &dyn Sandbox,
    pack: &ValidPack,
    packs: &[ValidPack],
    case: &LibraryTest,
    limits: LibraryLimits,
) -> Observed {
    run_case_metered(sandbox, pack, packs, case, limits, None)
        .await
        .0
}

/// [`run_case`], its service run for `person`, by their person key
/// ([`Sandbox::serve_for`]: whose share of a bounded sandbox's isolates
/// it draws on).
pub async fn run_case_for(
    sandbox: &dyn Sandbox,
    pack: &ValidPack,
    packs: &[ValidPack],
    case: &LibraryTest,
    limits: LibraryLimits,
    person: Option<&str>,
) -> Observed {
    run_case_metered(sandbox, pack, packs, case, limits, person)
        .await
        .0
}

/// [`run_case_for`], with what its attempts used together: their CPU
/// added up, the largest memory peak and the service's memory limit,
/// what a suite is charged ([`LibraryUsage::compute`]).
pub async fn run_case_metered(
    sandbox: &dyn Sandbox,
    pack: &ValidPack,
    packs: &[ValidPack],
    case: &LibraryTest,
    limits: LibraryLimits,
    person: Option<&str>,
) -> (Observed, LibraryUsage) {
    let mut used = LibraryUsage {
        memory_bytes: limits.0.memory_bytes,
        ..LibraryUsage::default()
    };
    let undecided = |why: String| Observed {
        outcome: Err(("unavailable".to_string(), why.clone())),
        documents: case.documents.clone(),
        logs: Vec::new(),
        inconclusive: Some(why),
    };
    let op = case
        .test
        .strip_prefix(&format!("{}.", pack.name))
        .unwrap_or(&case.test);
    let args = match pack.surface.operation(&case.test) {
        Some(operation) => match operation.check_args(&case.args) {
            Ok(args) => args,
            Err(e) => {
                let observed = Observed {
                    outcome: Err((clax_bot_sandbox::CODE_INVALID_ARGS.to_string(), e.message)),
                    documents: case.documents.clone(),
                    logs: Vec::new(),
                    inconclusive: None,
                };
                return (observed, used);
            }
        },
        None => case.args.clone(),
    };
    let mut attempt = 0;
    loop {
        attempt += 1;
        let docs = match ScratchDocs::new(&case.documents) {
            Ok(docs) => docs,
            Err(e) => {
                let why = format!("the scratch store could not be made: {e}");
                return (undecided(why), used);
            }
        };
        let call = LibraryCall {
            pack,
            op,
            args: args.clone(),
            now_ms: 0,
            seed: 0,
            limits,
        };
        let cancel = CancelToken::new();
        let level = MemoryLevel {
            journal: MemoryJournal::new(),
            docs: &docs,
        };
        let tree = Tree::new(limits);
        let held: Vec<clax_pack::ValidPack> = std::iter::once(pack.clone())
            .chain(packs.iter().filter(|p| p.name != pack.name).cloned())
            .collect();
        let service = sandbox.serve_for(service_spec(&held, limits), person);
        let deps = Deps {
            packs,
            service: &*service,
            cancel: &cancel,
        };
        let nest = Nest::new(deps, &level, 0, 0, &tree);
        let out = call_library_at(&call, nest).await;
        used.cpu_us = used.cpu_us.saturating_add(out.usage.cpu_us);
        used.busy_us = used.busy_us.saturating_add(out.usage.busy_us);
        used.wall_us = used.wall_us.saturating_add(out.usage.wall_us);
        used.mem_peak_bytes = used.mem_peak_bytes.max(out.usage.mem_peak_bytes);
        let documents = match docs.documents() {
            Ok(documents) => documents,
            Err(e) => {
                let why = format!("the scratch store could not be read: {e}");
                return (undecided(why), used);
            }
        };
        let why = match out.end {
            LibraryEnd::OutOfCompute(ErrorKind::CpuLimit) => {
                Some(format!("ran out of CPU ({} ms)", limits.0.cpu_ms))
            }
            LibraryEnd::OutOfCompute(ErrorKind::MemoryLimit) => Some(format!(
                "ran out of memory ({} bytes)",
                limits.0.memory_bytes
            )),
            LibraryEnd::Unavailable => Some(format!(
                "could not be run ({})",
                out.settled
                    .as_ref()
                    .err()
                    .map_or("", |e| e.message.as_str())
            )),
            _ => None,
        };
        if why.is_some() && attempt < ATTEMPTS {
            continue;
        }
        let observed = Observed {
            outcome: out.settled.map_err(|e| (e.code, e.message)),
            documents,
            logs: out.logs,
            inconclusive: why.map(|w| format!("{w} twice")),
        };
        return (observed, used);
    }
}

/// Runs the library tests of `pack` named in `names` (every one when it
/// is empty), each with [`run_case`] under the default library limits
/// (its dependencies among `packs`),
/// and judges each ([`judge_case`]): by case name, in name order. A name
/// that is no library test of the pack, an eval's among them (an eval
/// runs a model, section 7.7), is left out.
///
/// Their services are run for no one ([`run_cases_for`]).
pub async fn run_cases(
    sandbox: &dyn Sandbox,
    pack: &ValidPack,
    packs: &[ValidPack],
    names: &[String],
) -> Vec<(String, Verdict, Observed)> {
    run_cases_metered(sandbox, pack, packs, names, None).await.0
}

/// [`run_cases`], each case's service run for `person` ([`run_case_for`]):
/// the person who pays for the suite.
pub async fn run_cases_for(
    sandbox: &dyn Sandbox,
    pack: &ValidPack,
    packs: &[ValidPack],
    names: &[String],
    person: Option<&str>,
) -> Vec<(String, Verdict, Observed)> {
    run_cases_metered(sandbox, pack, packs, names, person)
        .await
        .0
}

/// [`run_cases_for`], with the compute its cases used together, in script
/// compute's base (MiB·ms): each case's [`LibraryUsage::compute`], added
/// up. What a suite is charged.
pub async fn run_cases_metered(
    sandbox: &dyn Sandbox,
    pack: &ValidPack,
    packs: &[ValidPack],
    names: &[String],
    person: Option<&str>,
) -> (Vec<(String, Verdict, Observed)>, i64) {
    let mut out = Vec::new();
    let mut compute = 0i64;
    for (name, case) in &pack.cases {
        let Some(case) = case.test() else { continue };
        if !names.is_empty() && !names.contains(name) {
            continue;
        }
        let (observed, used) =
            run_case_metered(sandbox, pack, packs, case, LibraryLimits::default(), person).await;
        compute = compute.saturating_add(used.compute());
        out.push((name.clone(), judge_case(case, &observed), observed));
    }
    (out, compute)
}
