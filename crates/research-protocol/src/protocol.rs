use uuid::Uuid;

use crate::error::Result;

pub struct Protocol {
    id: Uuid,
    title: String,
    description: String,
}

pub struct ProtocolService {}
