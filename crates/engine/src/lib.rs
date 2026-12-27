//! Portable core: one metadata index per volume feeds name search, content
//! search and disk usage analysis.
pub mod catalog;
pub mod content;
pub mod fold;
pub mod glob;
pub mod governor;
pub mod ignore;
pub mod index;
pub mod persist;
pub mod query;
pub mod scan;
pub mod table;
pub mod text;
pub mod time;
pub mod usage;

pub use diskara_platform as platform;
