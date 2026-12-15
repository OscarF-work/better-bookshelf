//! Book sources: places to find books outside the library.
//!
//! Every remote source is described by a [`manifest::SourceManifest`], a small
//! JSON file. The app ships a few built-in manifests (Project Gutenberg,
//! Standard Ebooks) and users can add more: either a plain OPDS catalog URL
//! (the app writes the manifest for them) or a manifest file written by
//! someone else (an "extension"). Manifests are data, not code: they can only
//! point the built-in OPDS client at a URL, declare settings such as a login,
//! and say how to send credentials. That keeps extensions safe to install.
//! A "web" extension (see [`web`]) points the built-in HTML reader at an
//! ordinary website instead, with CSS selectors saying where the books are.
//!
//! Watched local folders live in [`local`].

pub mod http;
pub mod local;
pub mod manifest;
pub mod opds;
pub mod opds2;
pub mod registry;
pub mod web;

pub use local::{LocalFolder, Source, SourceEntry};
pub use manifest::{Auth, SettingField, SettingKind, SourceManifest};
pub use opds::{Acquisition, Feed, FeedEntry, FeedGroup};
pub use registry::{SourceInfo, SourceRegistry};
