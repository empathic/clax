//! `claxbot_usage_seed <home>`: made-up ClaxBot usage in a throwaway home
//! ([`clax_testkit::claxbot_usage::seed_home`]), before a demonstration
//! daemon is started on it. It refuses any other home.
#![warn(clippy::disallowed_methods)]

use clax_core::home::Home;
use clax_core::working::{Clock, ManualClock, SystemClock};
use clax_testkit::claxbot_usage::seed_home;

fn main() -> std::process::ExitCode {
    let mut args = std::env::args_os().skip(1);
    let (Some(home), None) = (args.next(), args.next()) else {
        eprintln!("usage: claxbot_usage_seed <throwaway home>");
        return 2.into();
    };
    let now = clax_core::time::stamp(SystemClock.now());
    match seed_home(&Home::at(home.into()), ManualClock::at(&now)) {
        Ok(s) => {
            println!("seeded mock usage for {} people", s.people.len());
            0.into()
        }
        Err(e) => {
            eprintln!("{e}");
            1.into()
        }
    }
}
