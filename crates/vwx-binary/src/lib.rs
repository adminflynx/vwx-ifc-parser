//! Low-level access to the `.vwx` binary format.
//!
//! The format is proprietary and undocumented. This crate holds what we have
//! confirmed so far ([`header`], [`container`], [`record`]) and the tooling
//! used to discover the rest
//! ([`scan`], [`diff`], [`hexdump`]). Every structural fact added here must be
//! backed by a test on a real sample file (see `docs/FORMAT.md`).

pub mod container;
pub mod diff;
pub mod document;
pub mod header;
pub mod hexdump;
pub mod names;
pub mod record;
pub mod recordfmt;
pub mod scan;

pub use container::{BodyEncoding, Container, ContainerError};
pub use header::{Header, HeaderError};
pub use names::NameTable;
pub use record::{records, RawRecord};
