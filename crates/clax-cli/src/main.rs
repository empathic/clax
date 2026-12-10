//! The `clax` binary: the commands (`clax-commands`) with the files the
//! binary embeds (`clax-embedded`), the daemon it runs in process
//! (`clax-server`), ClaxBot's own surface (`clax-bot`) and the runner of
//! a pack's cases in the daemon's sandbox (`clax-pack-run`). A new commit, a web UI edit or a daemon edit rebuilds
//! this crate, which is a few hundred lines; the commands are not rebuilt.

mod bundle;
mod pack_test;
mod serve;

fn main() -> std::process::ExitCode {
    clax_commands::run(clax_commands::Env {
        embedded: &bundle::Embedded,
        serve: serve::run,
        build_commit: env!("CLAX_BUILD_COMMIT"),
        bot_surface: clax_bot::api::definition,
        pack_test: pack_test::run,
    })
}
