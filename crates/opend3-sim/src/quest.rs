//! Lore journal entries; quests and dialogue live in [`crate::story`].

pub use crate::story::{DialogueLine, QuestEvent, QuestLog};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoreEntry {
    pub id: String,
    pub sno_id: i32,
    pub title: String,
    pub body: String,
}
