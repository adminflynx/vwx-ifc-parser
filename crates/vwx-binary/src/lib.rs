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
pub mod geometry;
pub mod header;
pub mod hexdump;
pub mod names;
pub mod nurbs;
pub mod parasolid;
pub mod record;
pub mod recordfmt;
pub mod scan;
pub mod settings;
pub mod viewport;
pub mod write;
pub mod xtmesh;
pub mod xtwrite;

/// Little-endian UTF-16 code units of `bytes` (a trailing odd byte is ignored).
pub fn utf16le_units(bytes: &[u8]) -> Vec<u16> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect()
}

pub use container::{BodyEncoding, Container, ContainerError};
pub use header::{Header, HeaderError};
pub use names::NameTable;
pub use record::{records, RawRecord};
