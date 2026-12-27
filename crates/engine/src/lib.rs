//! Portable core: one metadata index per volume feeds name search, content
//! search and disk usage analysis.
pub mod fold;
pub mod glob;
pub mod governor;
pub mod index;
pub mod persist;
pub mod query;
pub mod scan;
pub mod time;

pub use diskara_platform as platform;
