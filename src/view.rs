use std::sync::Arc;

use unicode_width::UnicodeWidthChar;

use crate::diff::{Block, Body, FileDiff};
use crate::git::Status;
use crate::highlight::Spans;

pub const HEADER_HEIGHT: usize = 1;
pub const TAB_WIDTH: usize = 4;
const CONTEXT: usize = 3;
const REVEAL_STEP: usize = 20;

#[derive(Clone, Copy, PartialEq)]
pub enum Row {
    Line { old: Option<usize>, new: Option<usize>, changed: bool },
    Gap { start: usize, len: usize },
    Note(&'static str),
}

pub struct FileView {
    pub diff: Arc<FileDiff>,
    pub collapsed: bool,
    pub expanded: bool,
    pub has_hidden: bool,
    pub start: usize,
    pub rows: Vec<Row>,
    pub changes: Vec<usize>,
    pub width: usize,
    pub old_spans: Vec<Spans>,
    pub new_spans: Vec<Spans>,
    pub highlight_requested: bool,
    revealed: Vec<bool>,
}

impl FileView {
    pub fn new(diff: Arc<FileDiff>, split: bool) -> Self {
        let revealed = vec![false; diff.text().map_or(0, |t| t.new.len())];
        let mut view = Self {
            collapsed: !matches!(diff.body, Body::Text(_)),
            expanded: false,
            has_hidden: false,
            diff,
            start: 0,
            rows: Vec::new(),
            changes: Vec::new(),
            width: 0,
            old_spans: Vec::new(),
            new_spans: Vec::new(),
            highlight_requested: false,
            revealed,
        };
        view.rebuild(split);
        view
    }

    /// Carries the reader's state over from the previous version of the same file.
    pub fn succeed(diff: Arc<FileDiff>, previous: FileView, split: bool) -> Self {
        let mut view = Self::new(diff, split);
        let was_opened = matches!(previous.diff.body, Body::Large) && view.diff.text().is_some();
        if !was_opened {
            view.collapsed = previous.collapsed;
        }
        view.expanded = previous.expanded;
        if let (Some(before), Some(after)) = (previous.diff.text(), view.diff.text()) {
            let map = LineMap::new(&before.new, &after.new);
            view.new_spans = vec![Spans::new(); after.new.len()];
            for (i, spans) in previous.new_spans.into_iter().enumerate() {
                if let Some(j) = map.get(i) {
                    view.new_spans[j] = spans;
                }
            }
            for (i, _) in previous.revealed.iter().enumerate().filter(|(_, shown)| **shown) {
                if let Some(j) = map.get(i) {
                    view.revealed[j] = true;
                }
            }
            if previous.diff.old_id == view.diff.old_id {
                view.old_spans = previous.old_spans;
            }
        }
        view.rebuild(split);
        view
    }

    pub fn height(&self) -> usize {
        HEADER_HEIGHT + if self.collapsed { 0 } else { self.rows.len() }
    }

    pub fn end(&self) -> usize {
        self.start + self.height()
    }

    pub fn rebuild(&mut self, split: bool) {
        self.rows.clear();
        self.changes.clear();
        self.width = 0;
        self.has_hidden = false;
        let text = match &self.diff.body {
            Body::Text(text) => text,
            Body::Large => return self.rows.push(Row::Note("Loading…")),
            Body::Note(note) => return self.rows.push(Row::Note(note)),
        };
        let last_block = text.blocks.len().saturating_sub(1);
        for (index, block) in text.blocks.iter().enumerate() {
            match block {
                Block::Equal { old, new, len } => {
                    let shown = |i: usize| {
                        self.expanded
                            || (index > 0 && i < CONTEXT)
                            || (index < last_block && i + CONTEXT >= *len)
                            || self.revealed[new + i]
                    };
                    let mut i = 0;
                    while i < *len {
                        let hidden = (i..*len).take_while(|i| !shown(*i)).count();
                        let is_edge = (index == 0 && i == 0) || (index == last_block && i + hidden == *len);
                        if hidden > 0 && is_edge {
                            self.has_hidden = true;
                            i += hidden;
                        } else if hidden > 1 {
                            self.has_hidden = true;
                            self.rows.push(Row::Gap { start: new + i, len: hidden });
                            i += hidden;
                        } else {
                            self.rows.push(Row::Line { old: Some(old + i), new: Some(new + i), changed: false });
                            i += 1;
                        }
                    }
                }
                Block::Change { old, new } => {
                    self.changes.push(self.rows.len());
                    if split {
                        for i in 0..old.len().max(new.len()) {
                            self.rows.push(Row::Line {
                                old: old.clone().nth(i),
                                new: new.clone().nth(i),
                                changed: true,
                            });
                        }
                    } else {
                        let removed = old.clone().map(|i| Row::Line { old: Some(i), new: None, changed: true });
                        let added = new.clone().map(|i| Row::Line { old: None, new: Some(i), changed: true });
                        self.rows.extend(removed.chain(added));
                    }
                }
            }
        }
        for row in &self.rows {
            if let Row::Line { old, new, .. } = row {
                let old = old.map_or(0, |i| display_width(&text.old[i]));
                let new = new.map_or(0, |i| display_width(&text.new[i]));
                self.width = self.width.max(old).max(new);
            }
        }
    }

    pub fn reveal(&mut self, start: usize, len: usize) {
        if len <= REVEAL_STEP {
            self.revealed[start..start + len].fill(true);
        } else {
            self.revealed[start..start + REVEAL_STEP / 2].fill(true);
            self.revealed[start + len - REVEAL_STEP / 2..start + len].fill(true);
        }
    }

    pub fn toggle_expanded(&mut self, split: bool) {
        self.expanded = !self.expanded;
        self.revealed.fill(false);
        self.rebuild(split);
    }

    pub fn new_line_at(&self, row: usize) -> Option<usize> {
        match self.rows.get(row)? {
            Row::Line { new, .. } => *new,
            Row::Gap { .. } | Row::Note(_) => None,
        }
    }

    pub fn row_of(&self, line: usize) -> Option<usize> {
        self.rows.iter().position(|row| match row {
            Row::Line { new: Some(new), .. } => *new >= line,
            Row::Gap { start, len, .. } => start + len > line,
            _ => false,
        })
    }

    pub fn status_label(&self) -> &'static str {
        match self.diff.status {
            Status::Added => "A",
            Status::Modified => "M",
            Status::Deleted => "D",
            Status::Renamed => "R",
        }
    }
}

/// Maps line numbers between two versions of a file by their common start and end.
pub struct LineMap {
    prefix: usize,
    suffix: usize,
    before: usize,
    after: usize,
}

impl LineMap {
    pub fn new(before: &[String], after: &[String]) -> Self {
        let prefix = before.iter().zip(after).take_while(|(a, b)| a == b).count();
        let rest = before.len().min(after.len()) - prefix;
        let suffix = before.iter().rev().zip(after.iter().rev()).take(rest).take_while(|(a, b)| a == b).count();
        Self { prefix, suffix, before: before.len(), after: after.len() }
    }

    pub fn get(&self, line: usize) -> Option<usize> {
        if line < self.prefix {
            Some(line)
        } else if line >= self.before - self.suffix {
            Some(line + self.after - self.before)
        } else {
            None
        }
    }

    pub fn nearest(&self, line: usize) -> usize {
        self.get(line).unwrap_or_else(|| line.min(self.after - self.suffix))
    }
}

pub fn display_width(line: &str) -> usize {
    line.chars().fold(0, |column, c| column + char_width(c, column))
}

pub fn char_width(c: char, column: usize) -> usize {
    match c {
        '\t' => TAB_WIDTH - column % TAB_WIDTH,
        c if is_unsafe(c) => 1,
        c => c.width().unwrap_or(1),
    }
}

/// Control and text-direction characters, which could disturb the terminal or disguise code.
pub fn is_unsafe(c: char) -> bool {
    c.is_control() || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}
