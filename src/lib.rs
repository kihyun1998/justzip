//! Unpacks tar, tar.gz and gz archives into a new folder or file, without
//! trusting what they hold.
//!
//! * Nothing is written outside the destination, and nothing that existed is
//!   changed: the destination has to be new.
//! * The app sets how much an archive may unpack to.
//! * After a failure, or a stop the app asked for, what was made is removed.
//!
//! A tar goes into a folder and a single gz file into a file, so an app that
//! was given a gz file asks [`inspect_gz`] which of the two it is before it
//! chooses a destination:
//!
//! ```no_run
//! use std::fs::File;
//! use justzip::{GzContent, Limits, Options};
//!
//! # fn main() -> Result<(), justzip::Error> {
//! let limits = Limits { max_bytes: 10_000_000_000, max_files: 100_000 };
//! let options = Options::new(limits);
//! let report = match justzip::inspect_gz(File::open("download.gz")?)?.content() {
//!     GzContent::Tar => {
//!         justzip::unpack_tar_gz(File::open("download.gz")?, "download", options)?
//!     }
//!     GzContent::File => {
//!         justzip::unpack_gz(File::open("download.gz")?, "download.txt", options)?
//!     }
//! };
//! for skipped in report.skipped() {
//!     println!("{} was not unpacked: {:?}", skipped.name(), skipped.reason());
//! }
//! # Ok(())
//! # }
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod crc32;
mod deflate;
mod destination;
mod error;
#[cfg(fuzzing)]
#[doc(hidden)]
#[allow(missing_docs)]
pub mod fuzzing;
mod gzip;
mod name;
mod options;
mod report;
mod stream;
mod tar;
mod unpack;

pub use error::{Error, Limit};
pub use options::{Limits, Options};
pub use report::{EntryName, RenameReason, Renamed, Report, SkipReason, Skipped};
pub use unpack::{GzContent, GzInfo, inspect_gz, unpack_gz, unpack_tar, unpack_tar_gz};
