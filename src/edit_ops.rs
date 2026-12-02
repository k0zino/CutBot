//! CutBot's editor-independent wire format. Adapters translate these operations;
//! neither a native command name nor a path to an engine is part of a request.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const SCHEMA_VERSION: u32 = 1;
pub const MAX_OPS: usize = 16;
pub const MAX_BATCH_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditBatch {
    pub schema_version: u32,
    pub project_id: Uuid,
    pub expected_revision: u64,
    pub idempotency_key: Uuid,
    /// An opaque identifier from the adapter's edit context, not the sequence name.
    pub sequence_id: String,
    pub ops: Vec<EditOp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum EditOp {
    AddMarker {
        ticks: i64,
        name: String,
        #[serde(default)]
        comment: String,
    },
    /// Shorten one clip, leaving its start, other clips (including linked ones),
    /// and their timeline positions unchanged. `end_ticks` is exclusive.
    TrimClipEnd {
        clip_id: String,
        expected_end_ticks: i64,
        end_ticks: i64,
    },
    /// Shorten one clip from the beginning, keeping its exclusive end fixed.
    TrimClipStart {
        clip_id: String,
        expected_start_ticks: i64,
        start_ticks: i64,
    },
    /// Cut one clip into two consecutive pieces without moving other clips.
    SplitClip {
        clip_id: String,
        expected_start_ticks: i64,
        expected_end_ticks: i64,
        at_ticks: i64,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum VerifiedOp {
    AddMarker { marker_id: String, ticks: i64 },
    TrimClipEnd { clip_id: String, before_end_ticks: i64, end_ticks: i64, source_out_ticks: i64 },
    TrimClipStart {
        clip_id: String,
        before_start_ticks: i64,
        start_ticks: i64,
        source_in_ticks: i64,
    },
    SplitClip { clip_id: String, at_ticks: i64, left_clip_id: String, right_clip_id: String, source_cut_ticks: i64 },
}

#[derive(Debug, thiserror::Error)]
pub enum InvalidBatch {
    #[error("unsupported EditOp schema version {0}; expected {SCHEMA_VERSION}")]
    Version(u32),
    #[error("EditBatch requires non-nil project and idempotency UUIDs, a positive revision, and a sequence ID")]
    Target,
    #[error("EditBatch must contain 1–{MAX_OPS} operations")]
    Length,
    #[error("EditOp #{index}: {reason}")]
    Op { index: usize, reason: &'static str },
}

impl EditBatch {
    pub fn validate(&self) -> Result<(), InvalidBatch> {
        if self.schema_version != SCHEMA_VERSION { return Err(InvalidBatch::Version(self.schema_version)); }
        if self.project_id.is_nil() || self.idempotency_key.is_nil() || self.expected_revision == 0 || !valid_id(&self.sequence_id) {
            return Err(InvalidBatch::Target);
        }
        if !(1..=MAX_OPS).contains(&self.ops.len()) { return Err(InvalidBatch::Length); }
        for (index, op) in self.ops.iter().enumerate() {
            let reason = match op {
                EditOp::AddMarker { ticks, name, comment }
                    if *ticks < 0 || name.trim().is_empty() || name.len() > 200
                        || name.chars().any(char::is_control) || comment.len() > 2_000 || comment.contains('\0') =>
                    "marker needs nonnegative ticks, a single-line name of at most 200 bytes and a comment of at most 2000 bytes",
                EditOp::TrimClipEnd { clip_id, expected_end_ticks, end_ticks }
                    if !valid_id(clip_id) || *end_ticks <= 0 || end_ticks >= expected_end_ticks =>
                    "trim needs a clip ID and a positive end strictly before its expected end",
                EditOp::TrimClipStart { clip_id, expected_start_ticks, start_ticks }
                    if !valid_id(clip_id) || *expected_start_ticks < 0 || start_ticks <= expected_start_ticks =>
                    "trim needs a clip ID and a start strictly after its nonnegative expected start",
                EditOp::SplitClip { clip_id, expected_start_ticks, expected_end_ticks, at_ticks }
                    if !valid_id(clip_id) || *expected_start_ticks < 0 || at_ticks <= expected_start_ticks || at_ticks >= expected_end_ticks =>
                    "split needs a clip ID and a cut strictly inside the expected clip range",
                _ => continue,
            };
            return Err(InvalidBatch::Op { index: index + 1, reason });
        }
        Ok(())
    }
}

fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && !value.chars().any(|c| c.is_whitespace() || c.is_control())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_typed_versioned_operations_can_be_submitted() {
        let mut wire = json!({
            "schema_version": 1, "project_id": Uuid::new_v4(), "expected_revision": 2,
            "idempotency_key": Uuid::new_v4(), "sequence_id": "main-1",
            "ops": [{"op":"add_marker","ticks":25,"name":"Review"}],
        });
        let batch = serde_json::from_value::<EditBatch>(wire.clone()).unwrap();
        assert!(batch.validate().is_ok());
        wire["ops"][0]["ticks"] = json!(25.0);
        assert!(serde_json::from_value::<EditBatch>(wire.clone()).is_err());
        wire["ops"][0]["ticks"] = json!(25);
        wire["ops"][0]["command"] = json!("file.save");
        assert!(serde_json::from_value::<EditBatch>(wire.clone()).is_err());
        wire["ops"] = json!([{"op":"trim_clip_end","clip_id":"1","expected_end_ticks":100,"end_ticks":90}]);
        wire["actor"] = json!("ai");
        assert!(serde_json::from_value::<EditBatch>(wire.clone()).is_err());
        wire.as_object_mut().unwrap().remove("actor");
        wire["schema_version"] = json!(2);
        assert!(matches!(serde_json::from_value::<EditBatch>(wire).unwrap().validate(), Err(InvalidBatch::Version(2))));
    }

    #[test]
    fn split_requires_integer_ticks_strictly_inside_the_clip() {
        let mut wire = json!({
            "schema_version": 1, "project_id": Uuid::new_v4(), "expected_revision": 2,
            "idempotency_key": Uuid::new_v4(), "sequence_id": "main-1",
            "ops": [{"op":"split_clip","clip_id":"7","expected_start_ticks":10,"expected_end_ticks":20,"at_ticks":15}],
        });
        assert!(serde_json::from_value::<EditBatch>(wire.clone()).unwrap().validate().is_ok());
        for outside in [9, 10, 20, 21] {
            wire["ops"][0]["at_ticks"] = json!(outside);
            assert!(matches!(serde_json::from_value::<EditBatch>(wire.clone()).unwrap().validate(), Err(InvalidBatch::Op { index: 1, .. })));
        }
        wire["ops"][0]["at_ticks"] = json!(15.5);
        assert!(serde_json::from_value::<EditBatch>(wire).is_err());
    }
}
