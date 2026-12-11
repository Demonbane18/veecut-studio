//! The auto-edit receipt, saved with the draft so Studio, the CLI and agents show the same notes.
//! Studio reads `Auto-edit summary: ` and `Auto-edit review: ` markers at -1. Those strings match
//! `veecut-studio`'s constants.

use std::path::Path;

use anyhow::Result;

use crate::ops::{self, Op};
use crate::workspace::Workspace;

pub const SUMMARY_PREFIX: &str = "Auto-edit summary: ";
pub const REVIEW_PREFIX: &str = "Auto-edit review: ";
pub const AT: f64 = -1.0;

/// Writes summary and review lines into the project as unpinned markers. Lines already stored
/// are left as they are, so a second save (Studio after `edit`) does not duplicate them.
pub fn save_edit_receipt(
    ws: &Workspace,
    dir: &Path,
    summary: &[String],
    review: &[String],
) -> Result<()> {
    let notes: Vec<String> = summary
        .iter()
        .map(|text| format!("{SUMMARY_PREFIX}{text}"))
        .chain(review.iter().map(|text| format!("{REVIEW_PREFIX}{text}")))
        .collect();
    if notes.is_empty() {
        return Ok(());
    }
    ws.edit_project(dir, |project| {
        let ops: Vec<Op> = notes
            .iter()
            .filter(|note| project.markers.iter().all(|marker| marker.note != **note))
            .map(|note| Op::AddMarker {
                at: AT,
                note: note.clone(),
            })
            .collect();
        if ops.is_empty() {
            return Ok(());
        }
        ops::apply_all(project, &ops).map(drop)
    })
}
