use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use similar::{Algorithm, DiffOp, capture_diff_slices, capture_diff_slices_deadline};

use crate::git::{Entry, Status};

const MAX_INLINE_LINE: usize = 1000;
const MIN_INLINE_SIMILARITY: f32 = 0.4;

pub struct FileDiff {
    pub path: PathBuf,
    pub old_path: Option<PathBuf>,
    pub status: Status,
    pub old_id: Option<String>,
    pub body: Body,
    pub added: usize,
    pub removed: usize,
}

pub enum Body {
    Text(TextDiff),
    Large,
    Note(&'static str),
}

pub struct TextDiff {
    pub old: Vec<String>,
    pub new: Vec<String>,
    pub blocks: Vec<Block>,
    pub old_words: HashMap<usize, Vec<Range<usize>>>,
    pub new_words: HashMap<usize, Vec<Range<usize>>>,
}

pub enum Block {
    Equal { old: usize, new: usize, len: usize },
    Change { old: Range<usize>, new: Range<usize> },
}

impl FileDiff {
    pub fn new(entry: Entry, body: Body) -> Self {
        let (mut added, mut removed) = (0, 0);
        if let Body::Text(text) = &body {
            for block in &text.blocks {
                if let Block::Change { old, new } = block {
                    removed += old.len();
                    added += new.len();
                }
            }
        }
        Self {
            path: entry.path,
            old_path: entry.old_path,
            status: entry.status,
            old_id: entry.old_id,
            body,
            added,
            removed,
        }
    }

    pub fn text(&self) -> Option<&TextDiff> {
        match &self.body {
            Body::Text(text) => Some(text),
            _ => None,
        }
    }
}

impl TextDiff {
    pub fn new(old: Vec<String>, new: Vec<String>) -> Self {
        let deadline = Instant::now() + Duration::from_secs(2);
        let ops = capture_diff_slices_deadline(Algorithm::Myers, &old, &new, Some(deadline));
        let mut blocks: Vec<Block> = Vec::new();
        for op in ops {
            if let DiffOp::Equal { old_index, new_index, len } = op {
                blocks.push(Block::Equal { old: old_index, new: new_index, len });
                continue;
            }
            let (next_old, next_new) = (op.old_range(), op.new_range());
            if let Some(Block::Change { old, new }) = blocks.last_mut() {
                old.end = old.end.max(next_old.end);
                new.end = new.end.max(next_new.end);
            } else {
                blocks.push(Block::Change { old: next_old, new: next_new });
            }
        }
        let mut old_words = HashMap::new();
        let mut new_words = HashMap::new();
        for block in &blocks {
            let Block::Change { old: o, new: n } = block else { continue };
            for (i, j) in o.clone().zip(n.clone()) {
                if let Some((a, b)) = changed_words(&old[i], &new[j]) {
                    old_words.insert(i, a);
                    new_words.insert(j, b);
                }
            }
        }
        Self { old, new, blocks, old_words, new_words }
    }

    pub fn has_changes(&self) -> bool {
        self.blocks.iter().any(|b| matches!(b, Block::Change { .. }))
    }
}

pub fn split_lines(content: &[u8]) -> Vec<String> {
    if content.is_empty() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(content);
    text.strip_suffix('\n')
        .unwrap_or(&text)
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_string())
        .collect()
}

type Ranges = Vec<Range<usize>>;

fn changed_words(old: &str, new: &str) -> Option<(Ranges, Ranges)> {
    if old.len() > MAX_INLINE_LINE || new.len() > MAX_INLINE_LINE {
        return None;
    }
    let (a, b) = (words(old), words(new));
    let (mut old_ranges, mut new_ranges) = (Vec::new(), Vec::new());
    let mut same = 0;
    for op in capture_diff_slices(Algorithm::Myers, &a, &b) {
        if let DiffOp::Equal { old_index, len, .. } = op {
            same += a[old_index..old_index + len].iter().map(|w| w.trim().len()).sum::<usize>();
        } else {
            push_range(&mut old_ranges, old, &a, op.old_range());
            push_range(&mut new_ranges, new, &b, op.new_range());
        }
    }
    let longest = a.iter().map(|w| w.trim().len()).sum::<usize>().max(b.iter().map(|w| w.trim().len()).sum());
    let similar = longest == 0 || same as f32 / longest as f32 >= MIN_INLINE_SIMILARITY;
    similar.then_some((old_ranges, new_ranges))
}

fn push_range(ranges: &mut Vec<Range<usize>>, line: &str, words: &[&str], changed: Range<usize>) {
    if changed.is_empty() {
        return;
    }
    let offset = |word: &str| word.as_ptr() as usize - line.as_ptr() as usize;
    let last = words[changed.end - 1];
    ranges.push(offset(words[changed.start])..offset(last) + last.len());
}

fn words(line: &str) -> Vec<&str> {
    let class = |c: char| match c {
        c if c.is_alphanumeric() || c == '_' => 0,
        c if c.is_whitespace() => 1,
        _ => 2,
    };
    let mut words = Vec::new();
    let mut start = 0;
    let mut previous = None;
    for (i, c) in line.char_indices() {
        let current = class(c);
        if previous.is_some_and(|p| p != current || current == 2) {
            words.push(&line[start..i]);
            start = i;
        }
        previous = Some(current);
    }
    if start < line.len() {
        words.push(&line[start..]);
    }
    words
}
