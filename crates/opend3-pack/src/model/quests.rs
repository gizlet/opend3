//! Quests and conversations driven by their data records.

use opend3_formats::casc::CascArchive;
use opend3_formats::{read_i32, SnoGroup};

use super::DataModel;

/// A quest's decoded steps and objectives (filled in by milestone D3).
#[derive(Clone, Debug)]
pub struct QuestPlan {
    pub sno: i32,
}

/// A conversation's decoded lines (filled in by milestone D3).
#[derive(Clone, Debug)]
pub struct ConversationPlan {
    pub sno: i32,
}

/// Decode a quest's steps and objectives; `None` until D3 implements the decoder.
pub fn decode(_arc: &CascArchive, _quest_sno: i32) -> Option<QuestPlan> {
    None
}

/// Decode a conversation's lines; `None` until D3 implements the decoder.
pub fn decode_conversation(_arc: &CascArchive, _conv_sno: i32) -> Option<ConversationPlan> {
    None
}

/// Conversations referenced from an act's quest records.
pub fn act_conversations(arc: &CascArchive, model: &DataModel, quests: &[i32]) -> Vec<i32> {
    let mut out = Vec::new();
    for &q in quests {
        let Ok(raw) = arc.read_sno(q) else {
            continue;
        };
        for off in (0x14..raw.len().saturating_sub(3)).step_by(4) {
            let v = read_i32(&raw, off).unwrap_or(-1);
            if v > 0
                && model.group_of(v) == Some(SnoGroup::Conversation as i32)
                && !out.contains(&v)
            {
                out.push(v);
            }
        }
    }
    out
}
