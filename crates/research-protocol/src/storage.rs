pub mod error;
mod interface;

pub use interface::{Actor, AppendCommand, StorageInterface, StoredEvent};

mod sqlite;
pub use sqlite::SqliteStorage;
