pub mod error;
mod interface;
mod sqlite;

pub use interface::{RecordedEvent, StorageInterface};
pub use sqlite::SqliteStorage;
