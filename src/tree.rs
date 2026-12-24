use std::collections::HashSet;
use std::path::PathBuf;

use crate::view::FileView;

pub enum Node {
    Dir { path: PathBuf, name: String, depth: usize, closed: bool },
    File { index: usize, name: String, depth: usize },
}

struct Item {
    index: usize,
    parts: Vec<String>,
}

pub fn build(files: &[FileView], closed: &HashSet<PathBuf>) -> Vec<Node> {
    let items: Vec<Item> = files
        .iter()
        .enumerate()
        .map(|(index, file)| Item {
            index,
            parts: file.diff.path.iter().map(|part| part.to_string_lossy().into_owned()).collect(),
        })
        .collect();
    let mut nodes = Vec::new();
    push_level(&items, 0, 0, closed, &mut nodes);
    nodes
}

fn push_level(items: &[Item], level: usize, depth: usize, closed: &HashSet<PathBuf>, nodes: &mut Vec<Node>) {
    for group in items.chunk_by(|a, b| a.parts[level] == b.parts[level] && a.parts.len() > level + 1) {
        let first = &group[0];
        if first.parts.len() == level + 1 {
            for item in group {
                nodes.push(Node::File { index: item.index, name: item.parts[level].clone(), depth });
            }
            continue;
        }
        let mut end = level + 1;
        while group.iter().all(|item| item.parts.len() > end + 1 && item.parts[end] == first.parts[end]) {
            end += 1;
        }
        let path: PathBuf = first.parts[..end].iter().collect();
        let is_closed = closed.contains(&path);
        nodes.push(Node::Dir { name: first.parts[level..end].join("/"), path, depth, closed: is_closed });
        if !is_closed {
            push_level(group, end, depth + 1, closed, nodes);
        }
    }
}
