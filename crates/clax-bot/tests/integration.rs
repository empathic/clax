//! ClaxBot runs end to end: a scripted Messages API on 127.0.0.1, the
//! QuickJS sandbox, a fake host and a store on a scratch home with an
//! injected clock. No test reaches the network or sleeps for a condition.
#![warn(clippy::disallowed_methods)]

mod common;

mod cancel;
mod driver;
mod endings;
mod finish;
mod generic;
mod golden;
mod kept;
mod landed;
mod library;
mod limits;
mod messages;
mod money;
mod outside;
mod park;
mod policy;
mod pricing;
mod providers;
mod replay;
mod resume;
mod rules;
mod runs;
mod seam;
mod skills;
mod unreadable;
mod web;
