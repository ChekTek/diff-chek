use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Sender;

use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};

use crate::diff::{Body, FileDiff};
use crate::git::{Base, Branch, Repo};
use crate::highlight::Highlighted;
use crate::loader::{Request, Snapshot};
use crate::state::Saved;
use crate::theme::Theme;
use crate::tree::{self, Node};
use crate::view::{FileView, HEADER_HEIGHT, LineMap, Row};

const WHEEL_ROWS: isize = 3;
const NARROW: u16 = 120;
const CHANGE_MARGIN: usize = 3;

#[derive(Clone)]
pub enum Action {
    Absorb,
    CollapseAll,
    SetSplit(bool),
    OpenPicker,
    ClosePicker,
    PickBase(usize),
    PreviousChange,
    NextChange,
    Sideways(isize),
    ToggleFiles,
    ToggleFile(usize),
    ToggleDir(PathBuf),
    JumpToFile(usize),
    ToggleExpanded(usize),
    Reveal { file: usize, start: usize, len: usize },
    ScrollBar { top: u16, height: u16 },
}

pub struct Picker {
    pub branches: Vec<Branch>,
    pub query: String,
    pub selected: usize,
    pub offset: usize,
}

impl Picker {
    pub fn matches(&self) -> Vec<usize> {
        let query = self.query.to_lowercase();
        (0..self.branches.len()).filter(|i| self.branches[*i].base.label().to_lowercase().contains(&query)).collect()
    }
}

#[derive(Default)]
pub struct Areas {
    pub hits: Vec<(Rect, Action)>,
    pub code: Rect,
    pub files: Rect,
    pub picker: Rect,
    pub picker_rows: usize,
    pub code_width: usize,
}

struct Drag {
    from: Position,
    scroll: usize,
    sideways: usize,
    axis: Option<Axis>,
}

#[derive(Clone, Copy, PartialEq)]
enum Axis {
    Horizontal,
    Vertical,
    Bar { top: u16, height: u16 },
}

struct Anchor {
    path: PathBuf,
    line: Option<usize>,
    offset: isize,
}

pub struct App {
    pub theme: Theme,
    pub base: Base,
    pub files: Vec<FileView>,
    pub tree: Vec<Node>,
    pub loading: bool,
    pub error: Option<String>,
    pub saved: Saved,
    pub overlay_open: bool,
    pub picker: Option<Picker>,
    pub scroll: usize,
    pub sideways: usize,
    pub tree_scroll: usize,
    pub width: u16,
    pub areas: Areas,
    pub quit: bool,
    repo: Repo,
    closed_dirs: HashSet<PathBuf>,
    drag: Option<Drag>,
    requests: Sender<Request>,
    highlights: Sender<Arc<FileDiff>>,
}

impl App {
    pub fn new(
        repo: Repo,
        base: Base,
        theme: Theme,
        requests: Sender<Request>,
        highlights: Sender<Arc<FileDiff>>,
    ) -> Self {
        Self {
            theme,
            base,
            files: Vec::new(),
            tree: Vec::new(),
            loading: true,
            error: None,
            saved: Saved::load(),
            overlay_open: false,
            picker: None,
            scroll: 0,
            sideways: 0,
            tree_scroll: 0,
            width: 0,
            areas: Areas::default(),
            quit: false,
            repo,
            closed_dirs: HashSet::new(),
            drag: None,
            requests,
            highlights,
        }
    }

    pub fn is_narrow(&self) -> bool {
        self.width < NARROW
    }

    pub fn files_visible(&self) -> bool {
        if self.is_narrow() { self.overlay_open } else { self.saved.files_open }
    }

    pub fn loaded(&mut self, snapshot: Snapshot) {
        if snapshot.base != self.base {
            return;
        }
        self.loading = false;
        let files = match snapshot.files {
            Ok(files) => {
                self.error = None;
                files
            }
            Err(error) => {
                self.error = Some(error);
                Vec::new()
            }
        };
        let anchor = self.anchor();
        let anchored = anchor.as_ref().and_then(|a| self.files.iter().find(|f| f.diff.path == a.path));
        let anchor_diff = anchored.map(|f| f.diff.clone());
        let mut previous: HashMap<PathBuf, FileView> =
            self.files.drain(..).map(|file| (file.diff.path.clone(), file)).collect();
        for diff in files {
            let view = match previous.remove(&diff.path) {
                Some(view) if Arc::ptr_eq(&view.diff, &diff) => view,
                Some(view) => FileView::succeed(diff, view, self.saved.split),
                None => FileView::new(diff, self.saved.split),
            };
            self.files.push(view);
        }
        self.arrange();
        self.rebuild_tree();
        if let Some(mut anchor) = anchor {
            let current = self.files.iter().find(|f| f.diff.path == anchor.path).map(|f| f.diff.clone());
            if let (Some(before), Some(after)) = (anchor_diff, current)
                && let (Some(before), Some(after)) = (before.text(), after.text())
            {
                let map = LineMap::new(&before.new, &after.new);
                anchor.line = anchor.line.map(|line| map.nearest(line));
            }
            self.restore(anchor);
        }
    }

    pub fn highlighted(&mut self, result: Highlighted) {
        if let Some(file) = self.files.iter_mut().find(|f| Arc::ptr_eq(&f.diff, &result.file)) {
            file.old_spans = result.old;
            file.new_spans = result.new;
        }
    }

    pub fn request_highlight(&mut self, index: usize) {
        let file = &mut self.files[index];
        if !file.highlight_requested && file.diff.text().is_some() {
            file.highlight_requested = true;
            let _ = self.highlights.send(file.diff.clone());
        }
    }

    pub fn handle(&mut self, event: Event) {
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => self.key(key),
            Event::Mouse(mouse) => self.mouse(mouse),
            _ => {}
        }
    }

    fn key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            if key.code == KeyCode::Char('c') {
                self.quit = true;
            }
            return;
        }
        if self.picker.is_some() {
            return self.picker_key(key.code);
        }
        let page = self.areas.code.height.saturating_sub(HEADER_HEIGHT as u16 + 1) as isize;
        match key.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Esc => self.overlay_open = false,
            KeyCode::Up | KeyCode::Char('k') => self.scroll_by(-1),
            KeyCode::Down | KeyCode::Char('j') => self.scroll_by(1),
            KeyCode::PageUp => self.scroll_by(-page),
            KeyCode::PageDown | KeyCode::Char(' ') => self.scroll_by(page),
            KeyCode::Home | KeyCode::Char('g') => self.scroll = 0,
            KeyCode::End | KeyCode::Char('G') => self.scroll_to(usize::MAX),
            KeyCode::Left => self.act(Action::Sideways(-1)),
            KeyCode::Right => self.act(Action::Sideways(1)),
            KeyCode::Char('n') => self.act(Action::NextChange),
            KeyCode::Char('p') => self.act(Action::PreviousChange),
            KeyCode::Char('s') => self.act(Action::SetSplit(!self.saved.split)),
            KeyCode::Char('f') => self.act(Action::ToggleFiles),
            KeyCode::Char('b') => self.act(Action::OpenPicker),
            KeyCode::Char('c') => self.act(Action::CollapseAll),
            KeyCode::Char('e') => {
                if let Some(index) = self.current_file() {
                    self.act(Action::ToggleExpanded(index));
                }
            }
            _ => {}
        }
    }

    fn picker_key(&mut self, code: KeyCode) {
        let Some(picker) = &mut self.picker else { return };
        let matches = picker.matches();
        match code {
            KeyCode::Esc => self.picker = None,
            KeyCode::Up => picker.selected = picker.selected.saturating_sub(1),
            KeyCode::Down => picker.selected = (picker.selected + 1).min(matches.len().saturating_sub(1)),
            KeyCode::Enter => {
                if let Some(index) = matches.get(picker.selected) {
                    self.act(Action::PickBase(*index));
                }
                return;
            }
            KeyCode::Backspace => {
                picker.query.pop();
                picker.selected = 0;
            }
            KeyCode::Char(c) => {
                picker.query.push(c);
                picker.selected = 0;
            }
            _ => {}
        }
        let rows = self.areas.picker_rows.max(1);
        if let Some(picker) = &mut self.picker {
            let first_visible = (picker.selected + 1).saturating_sub(rows);
            picker.offset = picker.offset.clamp(first_visible, picker.selected.max(first_visible));
        }
    }

    fn mouse(&mut self, mouse: MouseEvent) {
        let at = Position::new(mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::ScrollUp => self.wheel(at, -WHEEL_ROWS),
            MouseEventKind::ScrollDown => self.wheel(at, WHEEL_ROWS),
            MouseEventKind::ScrollLeft => self.slide(self.sideways as isize - WHEEL_ROWS),
            MouseEventKind::ScrollRight => self.slide(self.sideways as isize + WHEEL_ROWS),
            MouseEventKind::Down(MouseButton::Left) => self.press(at),
            MouseEventKind::Drag(MouseButton::Left) => self.dragged(at),
            MouseEventKind::Up(_) => self.drag = None,
            _ => {}
        }
    }

    fn press(&mut self, at: Position) {
        self.drag = None;
        let hit = self.areas.hits.iter().rev().find(|(area, _)| area.contains(at)).map(|(_, action)| action.clone());
        let bar = match hit {
            Some(Action::ScrollBar { top, height }) => Some(Axis::Bar { top, height }),
            Some(action) => return self.act(action),
            None => None,
        };
        if bar.is_some() || self.areas.code.contains(at) {
            self.drag = Some(Drag { from: at, scroll: self.scroll, sideways: self.sideways, axis: bar });
            if bar.is_some() {
                self.dragged(at);
            }
        }
    }

    fn dragged(&mut self, at: Position) {
        let Some(drag) = &mut self.drag else { return };
        let dx = drag.from.x as isize - at.x as isize;
        let dy = drag.from.y as isize - at.y as isize;
        if drag.axis.is_none() && (dx, dy) != (0, 0) {
            drag.axis = Some(if dx.abs() >= dy.abs() { Axis::Horizontal } else { Axis::Vertical });
        }
        let (scroll, sideways) = (drag.scroll, drag.sideways);
        match drag.axis {
            Some(Axis::Horizontal) => self.slide(sideways as isize + dx),
            Some(Axis::Vertical) => self.scroll_to(scroll.saturating_add_signed(dy)),
            Some(Axis::Bar { top, height }) => {
                let row = at.y.saturating_sub(top).min(height.saturating_sub(1)) as usize;
                self.scroll_to(self.max_scroll() * row / (height.saturating_sub(1) as usize).max(1));
            }
            None => {}
        }
    }

    fn wheel(&mut self, at: Position, rows: isize) {
        if let Some(picker) = &mut self.picker {
            let max = picker.matches().len().saturating_sub(self.areas.picker_rows);
            picker.offset = picker.offset.saturating_add_signed(rows.signum()).min(max);
        } else if self.areas.files.contains(at) {
            let max = self.tree.len().saturating_sub(self.areas.files.height as usize);
            self.tree_scroll = self.tree_scroll.saturating_add_signed(rows).min(max);
        } else {
            self.scroll_by(rows);
        }
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::Absorb | Action::ScrollBar { .. } => {}
            Action::CollapseAll => self.collapse_all(),
            Action::SetSplit(split) => {
                let anchor = self.anchor();
                self.saved.split = split;
                self.saved.save();
                self.files.iter_mut().for_each(|file| file.rebuild(split));
                self.arrange();
                anchor.into_iter().for_each(|a| self.restore(a));
            }
            Action::OpenPicker => match self.repo.branches() {
                Ok(branches) => {
                    let selected = branches.iter().position(|b| b.base == self.base).unwrap_or(0);
                    self.picker = Some(Picker { branches, query: String::new(), selected, offset: 0 });
                }
                Err(error) => self.error = Some(error),
            },
            Action::ClosePicker => self.picker = None,
            Action::PickBase(index) => {
                let Some(picker) = self.picker.take() else { return };
                let base = picker.branches[index].base.clone();
                if base != self.base {
                    self.base = base.clone();
                    self.files.clear();
                    self.arrange();
                    self.rebuild_tree();
                    self.scroll = 0;
                    self.sideways = 0;
                    self.tree_scroll = 0;
                    self.error = None;
                    self.loading = true;
                    let _ = self.requests.send(Request::Base(base));
                }
            }
            Action::PreviousChange => {
                let target = self.change_targets().rev().find(|t| *t < self.scroll);
                self.scroll = target.unwrap_or(self.scroll);
            }
            Action::NextChange => {
                let target = self.change_targets().find(|t| *t > self.scroll);
                self.scroll = target.unwrap_or(self.scroll);
            }
            Action::Sideways(direction) => {
                let step = (self.areas.code_width / 2).max(1) as isize;
                self.slide(self.sideways as isize + direction * step);
            }
            Action::ToggleFiles => {
                if self.is_narrow() {
                    self.overlay_open = !self.overlay_open;
                } else {
                    self.saved.files_open = !self.saved.files_open;
                    self.saved.save();
                }
            }
            Action::ToggleFile(index) => {
                let collapsed = !self.files[index].collapsed;
                self.set_collapsed(index, collapsed);
                self.arrange();
                if collapsed {
                    self.scroll = self.scroll.min(self.files[index].start);
                }
                self.scroll_by(0);
            }
            Action::ToggleDir(path) => {
                if !self.closed_dirs.remove(&path) {
                    self.closed_dirs.insert(path);
                }
                self.rebuild_tree();
            }
            Action::JumpToFile(index) => {
                self.overlay_open = false;
                self.set_collapsed(index, false);
                self.arrange();
                self.scroll_to(self.files[index].start);
            }
            Action::ToggleExpanded(index) => self.toggle_expanded(index),
            Action::Reveal { file, start, len } => {
                let anchor = self.anchor();
                self.files[file].reveal(start, len);
                self.files[file].rebuild(self.saved.split);
                self.arrange();
                anchor.into_iter().for_each(|a| self.restore(a));
            }
        }
    }

    fn set_collapsed(&mut self, index: usize, collapsed: bool) {
        let file = &mut self.files[index];
        file.collapsed = collapsed;
        if !collapsed && matches!(file.diff.body, Body::Large) {
            let _ = self.requests.send(Request::Open(file.diff.path.clone()));
        }
    }

    fn toggle_expanded(&mut self, index: usize) {
        let split = self.saved.split;
        let file = &mut self.files[index];
        if file.collapsed || !(file.expanded || file.has_hidden) {
            return;
        }
        let first = self.scroll.saturating_sub(file.start);
        let last = (self.scroll + self.areas.code.height as usize).saturating_sub(file.start + HEADER_HEIGHT);
        let visible = || file.rows.iter().enumerate().take(last).skip(first);
        let kept = visible()
            .find(|(_, row)| matches!(row, Row::Line { changed: true, .. }))
            .or_else(|| visible().find(|(_, row)| matches!(row, Row::Line { .. })))
            .map(|(position, row)| (position, *row));
        file.toggle_expanded(split);
        let shift = kept.map_or(0, |(position, kept)| {
            let same = file.rows.iter().position(|row| *row == kept);
            let near = || match kept {
                Row::Line { new: Some(line), .. } => file.row_of(line),
                _ => None,
            };
            let now = same.or_else(near).unwrap_or(file.rows.len().saturating_sub(1));
            now as isize - position as isize
        });
        self.arrange();
        self.scroll_by(shift);
    }

    fn collapse_all(&mut self) {
        let current = self.current_file();
        let collapse = self.any_expanded();
        for file in &mut self.files {
            if collapse || file.diff.text().is_some() {
                file.collapsed = collapse;
            }
        }
        self.arrange();
        if let Some(index) = current {
            self.scroll_to(self.files[index].start);
        }
    }

    pub fn any_expanded(&self) -> bool {
        self.files.iter().any(|f| !f.collapsed)
    }

    pub fn current_file(&self) -> Option<usize> {
        self.files.iter().position(|f| f.end() > self.scroll)
    }

    pub fn total_rows(&self) -> usize {
        self.files.last().map_or(0, FileView::end)
    }

    pub fn max_scroll(&self) -> usize {
        let last_start = self.files.last().map_or(0, |f| f.start);
        self.total_rows().saturating_sub(self.areas.code.height as usize).max(last_start)
    }

    pub fn max_sideways(&self) -> usize {
        let widest = self.files.iter().filter(|f| !f.collapsed).map(|f| f.width).max().unwrap_or(0);
        widest.saturating_sub(self.areas.code_width)
    }

    pub fn clamp(&mut self) {
        self.scroll = self.scroll.min(self.max_scroll());
        self.sideways = self.sideways.min(self.max_sideways());
        self.tree_scroll = self.tree_scroll.min(self.tree.len().saturating_sub(self.areas.files.height as usize));
    }

    fn scroll_by(&mut self, rows: isize) {
        self.scroll_to(self.scroll.saturating_add_signed(rows));
    }

    fn scroll_to(&mut self, row: usize) {
        self.scroll = row.min(self.max_scroll());
    }

    fn slide(&mut self, column: isize) {
        self.sideways = (column.max(0) as usize).min(self.max_sideways());
    }

    fn change_targets(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        let max = self.max_scroll();
        self.files.iter().filter(|f| !f.collapsed).flat_map(move |file| {
            file.changes.iter().map(move |row| (file.start + row.saturating_sub(CHANGE_MARGIN)).min(max))
        })
    }

    fn arrange(&mut self) {
        let mut start = 0;
        for file in &mut self.files {
            file.start = start;
            start = file.end();
        }
    }

    fn rebuild_tree(&mut self) {
        self.tree = tree::build(&self.files, &self.closed_dirs);
    }

    fn anchor(&self) -> Option<Anchor> {
        let file = &self.files[self.current_file()?];
        let inside = self.scroll as isize - file.start as isize;
        if inside > 0 && !file.collapsed {
            let first = inside as usize;
            for row in first..file.rows.len() {
                if let Some(line) = file.new_line_at(row) {
                    let offset = first as isize - row as isize;
                    return Some(Anchor { path: file.diff.path.clone(), line: Some(line), offset });
                }
            }
        }
        Some(Anchor { path: file.diff.path.clone(), line: None, offset: inside })
    }

    fn restore(&mut self, anchor: Anchor) {
        let Some(file) = self.files.iter().find(|f| f.diff.path >= anchor.path) else {
            return self.scroll_by(0);
        };
        let mut target = file.start as isize;
        if file.diff.path == anchor.path && !file.collapsed {
            target += match anchor.line.and_then(|line| file.row_of(line)) {
                Some(row) => row as isize + anchor.offset,
                None if anchor.line.is_none() => anchor.offset.min(file.height() as isize - 1),
                None => file.rows.len() as isize - 1,
            };
        }
        self.scroll_to(target.max(0) as usize);
    }
}
