pub mod error;
mod interface;

pub use interface::{
    Actor, AppendCommand, PendingDispatch, StorageInterface, StoredEvent,
};

mod sqlite;
pub use sqlite::SqliteStorage;
