//! The runner of `clax pack test` (`clax_commands::Env::pack_test`): a
//! pack's cases in the sandbox the daemon runs scripts in
//! (`clax_server::bot::sandbox`), driven on a runtime of its own for the
//! command, one thread with its timer.

use clax_pack::{Observed, ValidPack, Verdict};

/// Runs and judges the cases of `pack` named in `names` (every case for
/// none), its dependencies among `packs`, by case name
/// ([`clax_pack_run::run_cases`]).
///
/// # Panics
/// When no runtime can be made for the command.
pub fn run(
    pack: &ValidPack,
    packs: &[ValidPack],
    names: &[String],
) -> Vec<(String, Verdict, Observed)> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("clax pack test: a runtime for its sandbox");
    let sandbox = clax_server::bot::sandbox();
    rt.block_on(clax_pack_run::run_cases(
        sandbox.as_ref(),
        pack,
        packs,
        names,
    ))
}
