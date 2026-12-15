//! Shared coordinates for syntax visitors, before converting columns to bytes.

use proc_macro2::{LineColumn, Span};

use crate::scip::{Position, Range};

pub(super) fn position(location: LineColumn) -> Position {
    Position {
        line: u32::try_from(location.line - 1).unwrap_or(u32::MAX),
        column: u32::try_from(location.column).unwrap_or(u32::MAX),
    }
}

pub(super) fn range(start: Span, end: Span) -> Range {
    Range {
        start: position(start.start()),
        end: position(end.end()),
    }
}
