//! Trailmix engine: filesystem listing and sorting with no UI types, so it can be tested
//! headless and reused by the CLI (`tm`) and plugins.

pub mod list;
pub mod network;
pub mod sort;

pub use list::{Entry, EntryId, EntryKind, ListOptions, ListReport, list_dir};
pub use sort::{SortDir, SortKey, SortSpec, compare_entries, sort_entries};
pub mod bulk;
pub mod checksum;
mod copy;
pub mod dupes;
pub mod fmt;
pub mod group;
pub mod highlight;
pub mod kind;
pub mod ops;
pub mod places;
pub mod preview;
pub mod props;
pub mod search;
