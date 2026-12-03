//! Libraries run in the native sandbox (`clax-bot-js`): one call settled
//! as section 8.8 of the Pack API reference says, and a pack's cases.
#![warn(clippy::disallowed_methods)]

mod board;
mod call;
mod common;
mod conformance;
mod interrupted;
mod nested;
mod rules;
mod service;
