pub mod ansible;
pub(crate) mod argcheck;
pub(crate) mod args;
pub mod argv;
pub mod aws;
pub mod chan;
pub mod cli;
pub mod codec;
pub(crate) mod cursor;
pub mod datum;
pub mod dotenv;
pub mod encoding;
pub mod finder;
pub mod fmt;
pub(crate) mod fmtpath;
mod fswalk;
pub mod hash;
pub mod hcl;
pub mod http;
pub mod io;
pub mod ito;
pub mod j2;
pub mod json;
pub mod log;
pub mod null;
pub(crate) mod opts;
pub mod path;
pub mod pathmap;
pub mod print;
pub mod proc;
pub mod re;
pub mod redirect;
pub mod require;
pub mod rfs;
pub mod ssh;

pub(crate) mod bignum;
pub(crate) mod ctor;
pub(crate) mod select;
pub mod task;
pub mod time;
pub mod toml;
pub(crate) mod trivia;
pub mod ui;
pub mod value;
pub mod vfs;
pub(crate) mod views;
pub mod yaml;

pub use argv::Argv;
pub use pathmap::PathMapper;
pub use vfs::Vfs;

/// Serializes tests that change the process-wide working directory.
#[cfg(test)]
pub(crate) static CWD_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests;
