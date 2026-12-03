//! A pack's cases, each run on a scratch store of its own (the Pack API
//! reference, sections 7.4 and 9.2).

use crate::call::{LibraryCall, LibraryEnd, LibraryLimits, call_library};
use crate::docs::ScratchDocs;
use crate::host::AllowAll;
use crate::journal::MemoryJournal;
use clax_bot_sandbox::{CancelToken, ErrorKind, Sandbox};
use clax_pack::{Case, Observed, ValidPack, Verdict, judge_case};

/// Runs `case` of `pack` as section 7.4 says: one call of its operation
/// on a fresh scratch store seeded from it ([`ScratchDocs`]), as its
/// owner with no db rules, through [`call_library`] with its arguments as
/// `Operation::check_args` gives them back, the clock at `0`, the seed
/// `0`, a fresh [`MemoryJournal`] and every call allowed, under
/// `limits`; and reads the whole store back.
///
/// A call that runs out of CPU or memory, or that the sandbox could not
/// take, is run once more on a fresh store (section 9.2); if it still
/// cannot be decided, the observation says why
/// ([`Observed::inconclusive`]). So does a store that could not be made
/// or read.
pub async fn run_case(
    sandbox: &dyn Sandbox,
    pack: &ValidPack,
    case: &Case,
    limits: LibraryLimits,
) -> Observed {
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
                return Observed {
                    outcome: Err((clax_bot_sandbox::CODE_INVALID_ARGS.to_string(), e.message)),
                    documents: case.documents.clone(),
                    logs: Vec::new(),
                    inconclusive: None,
                };
            }
        },
        None => case.args.clone(),
    };
    let mut attempt = 0;
    loop {
        attempt += 1;
        let docs = match ScratchDocs::new(&case.documents) {
            Ok(docs) => docs,
            Err(e) => return undecided(format!("the scratch store could not be made: {e}")),
        };
        let call = LibraryCall {
            pack,
            op,
            args: args.clone(),
            now_ms: 0,
            seed: 0,
            limits,
        };
        let out = call_library(
            sandbox,
            &call,
            &docs,
            &MemoryJournal::new(),
            &AllowAll,
            &CancelToken::new(),
        )
        .await;
        let documents = match docs.documents() {
            Ok(documents) => documents,
            Err(e) => return undecided(format!("the scratch store could not be read: {e}")),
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
        if why.is_some() && attempt < 2 {
            continue;
        }
        return Observed {
            outcome: out.settled.map_err(|e| (e.code, e.message)),
            documents,
            logs: out.logs,
            inconclusive: why.map(|w| format!("{w} twice")),
        };
    }
}

/// Runs the cases of `pack` named in `names` (every case when it is
/// empty), each with [`run_case`] under the default library limits, and
/// judges each ([`judge_case`]): by case name, in name order. A name
/// that is no case of the pack is left out.
pub async fn run_cases(
    sandbox: &dyn Sandbox,
    pack: &ValidPack,
    names: &[String],
) -> Vec<(String, Verdict, Observed)> {
    let mut out = Vec::new();
    for (name, case) in &pack.cases {
        if !names.is_empty() && !names.contains(name) {
            continue;
        }
        let observed = run_case(sandbox, pack, case, LibraryLimits::default()).await;
        out.push((name.clone(), judge_case(case, &observed), observed));
    }
    out
}
