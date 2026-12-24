use std::ops::Range;

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Style};
use unicode_width::UnicodeWidthStr;

use crate::app::{Action, App, Areas, Picker};
use crate::diff::Body;
use crate::git::{Base, Status};
use crate::highlight::Spans;
use crate::theme::Theme;
use crate::tree::Node;
use crate::view::{FileView, HEADER_HEIGHT, Row, char_width, is_unsafe};

const TOOLBAR_HEIGHT: u16 = 1;
const EXPAND_WIDTH: u16 = 10;
const MIN_EXPAND_ROW: u16 = 60;
const ARROW_WIDTH: u16 = 3;
const ARROWS_WIDTH: u16 = (ARROW_WIDTH + 1) * 2 + 1;
const MIN_ARROWS_ROW: u16 = 36;
const SEARCH_HEIGHT: u16 = 3;
const BRANCH_HEIGHT: u16 = 2;

#[derive(Default)]
struct Hits {
    near: Vec<(Rect, Action)>,
    exact: Vec<(Rect, Action)>,
}

impl Hits {
    /// Also accepts taps one row above and below, unless something else is there.
    fn push_near(&mut self, area: Rect, action: Action) {
        let top = area.y.saturating_sub(1);
        self.near.push((Rect { y: top, height: area.bottom() + 1 - top, ..area }, action.clone()));
        self.exact.push((area, action));
    }
}

struct Button {
    label: Vec<(String, Color)>,
    action: Action,
    active: bool,
}

struct Gutter {
    split: bool,
    digits: usize,
}

impl Gutter {
    fn width(&self) -> u16 {
        let digits = self.digits as u16;
        if self.split { digits + 2 } else { digits * 2 + 3 }
    }
}

struct Side<'a> {
    text: &'a str,
    spans: &'a [(usize, Color)],
    words: &'a [Range<usize>],
    line: Color,
    word: Color,
}

pub fn draw(app: &mut App, frame: &mut Frame) {
    let area = frame.area();
    let buf = frame.buffer_mut();
    app.width = area.width;
    buf.set_style(area, Style::new().fg(app.theme.text).bg(app.theme.background));
    if area.height < TOOLBAR_HEIGHT + 3 || area.width < 20 {
        put(buf, area, 0, "Window too small", Style::new());
        app.areas = Areas::default();
        return;
    }

    let toolbar = Rect { height: TOOLBAR_HEIGHT, ..area };
    let body = Rect { y: area.y + TOOLBAR_HEIGHT, height: area.height - TOOLBAR_HEIGHT, ..area };
    let files_visible = app.files_visible();
    let files = match (files_visible, app.is_narrow()) {
        (false, _) => Rect::default(),
        (true, true) => right_part(body, body.width.min(60)),
        (true, false) => right_part(body, (body.width * 3 / 10).min(48)),
    };
    let docked = if app.is_narrow() { 0 } else { files.width };
    let pane = Rect { width: body.width - docked, ..body };
    let code = Rect { width: pane.width - 1, height: pane.height - 1, ..pane };

    let longest = app.files.iter().filter_map(|f| f.diff.text()).map(|t| t.old.len().max(t.new.len())).max();
    let gutter = Gutter { split: app.saved.split, digits: longest.unwrap_or(0).to_string().len().max(3) };
    let column = if gutter.split { (code.width - 1) / 2 } else { code.width };
    app.areas = Areas {
        code,
        files: Rect { y: files.y + 1, height: files.height.saturating_sub(1), ..files },
        code_width: column.saturating_sub(gutter.width()) as usize,
        ..Areas::default()
    };
    app.clamp();

    let mut hits = Hits::default();
    let visible = draw_code(app, buf, code, &gutter, &mut hits);
    draw_scrollbars(app, buf, pane, &mut hits);
    draw_toolbar(app, buf, toolbar, &mut hits);
    if files_visible {
        if app.is_narrow() {
            hits.exact.push((body, Action::ToggleFiles));
        }
        draw_files(app, buf, files, &mut hits);
    }
    if let Some(picker) = &app.picker {
        let button = hits.exact.iter().find(|(_, action)| matches!(action, Action::OpenPicker)).map_or(0, |(r, _)| r.x);
        hits.exact.push((area, Action::ClosePicker));
        let (popup, rows) = draw_picker(app, picker, buf, body, button, &mut hits);
        app.areas.picker = popup;
        app.areas.picker_rows = rows;
    }
    app.areas.hits = hits.near;
    app.areas.hits.extend(hits.exact);
    for index in visible {
        app.request_highlight(index);
    }
}

fn draw_code(app: &App, buf: &mut Buffer, area: Rect, gutter: &Gutter, hits: &mut Hits) -> Vec<usize> {
    let theme = &app.theme;
    if app.files.is_empty() {
        let message = match (&app.error, app.loading, &app.base) {
            (Some(error), _, _) => error.clone(),
            (None, true, _) => "Loading…".into(),
            (None, false, Base::Uncommitted) => "No uncommitted changes".into(),
            (None, false, base) => format!("No changes since {}", base.label()),
        };
        let row = Rect { y: area.y + area.height / 2, height: 1, ..area };
        let indent = (area.width as usize).saturating_sub(message.width()) / 2;
        put(buf, row, indent as u16, &message, Style::new().fg(theme.muted));
        return Vec::new();
    }
    let bottom = app.scroll + area.height as usize;
    let mut visible = Vec::new();
    for (index, file) in app.files.iter().enumerate() {
        if file.end() <= app.scroll || file.start >= bottom {
            continue;
        }
        visible.push(index);
        if !file.collapsed {
            let body_start = file.start + HEADER_HEIGHT;
            let first = app.scroll.saturating_sub(body_start);
            for (i, row) in file.rows.iter().enumerate().skip(first) {
                let position = body_start + i;
                if position >= bottom {
                    break;
                }
                let line = Rect { y: area.y + (position - app.scroll) as u16, height: 1, ..area };
                draw_row(app, buf, line, gutter, index, row, hits);
            }
        }
        let natural = file.start as isize - app.scroll as isize;
        let pinned = (file.end() as isize - app.scroll as isize - HEADER_HEIGHT as isize).min(0);
        draw_header(app, buf, area, natural.max(pinned), index, file, hits);
    }
    visible
}

fn draw_header(app: &App, buf: &mut Buffer, area: Rect, top: isize, index: usize, file: &FileView, hits: &mut Hits) {
    let theme = &app.theme;
    let arrows = if area.width >= MIN_ARROWS_ROW { ARROWS_WIDTH } else { 0 };
    let diff = &file.diff;
    let stats: Vec<(String, Color)> = match diff.body {
        Body::Text(_) => stats(theme, diff.added, diff.removed),
        Body::Large => vec![("large file, tap to open".into(), theme.muted)],
        Body::Note(note) => vec![(note.into(), theme.muted)],
    };
    let stats_width = label_width(&stats) as u16;
    let taken = arrows + stats_width + 1;
    if top < 0 || top >= area.height as isize {
        return;
    }
    let row = Rect { y: area.y + top as u16, height: 1, ..area };
    fill(buf, row, " ", Style::new().bg(theme.element));
    hits.exact.push((row, Action::ToggleFile(index)));
    if arrows > 0 && !file.collapsed && file.diff.text().is_some() {
        draw_arrows(app, buf, row, hits);
    }
    let expand = draw_expand(theme, buf, row, row.width.saturating_sub(taken + 1), (index, file), hits);
    let name = diff.path.file_name().unwrap_or_default().to_string_lossy();
    let mut detail = diff.path.parent().map(|dir| dir.to_string_lossy().into_owned()).unwrap_or_default();
    if !detail.is_empty() {
        detail.push('/');
    }
    if let Some(old) = &diff.old_path {
        detail.push_str(&format!("  from {}", old.display()));
    }
    let text = Rect { width: row.width.saturating_sub(taken + expand + 1), ..row };
    let arrow = if file.collapsed { "▸" } else { "▾" };
    put(buf, text, 1, arrow, Style::new().fg(theme.muted));
    let x = put(buf, text, 4, &name, Style::new().fg(status_color(theme, diff.status)));
    put(buf, text, x + 1, &detail, Style::new().fg(theme.muted));
    if row.width > taken {
        put_label(buf, row, row.width - taken, &stats);
    }
}

fn draw_expand(
    theme: &Theme,
    buf: &mut Buffer,
    row: Rect,
    right: u16,
    (index, file): (usize, &FileView),
    hits: &mut Hits,
) -> u16 {
    if file.collapsed || !(file.expanded || file.has_hidden) {
        return 0;
    }
    let (label, width) = match (row.width >= MIN_EXPAND_ROW, file.expanded) {
        (true, true) => (" Collapse ", EXPAND_WIDTH),
        (true, false) => ("  Expand  ", EXPAND_WIDTH),
        (false, _) => (" ⇕ ", 3),
    };
    if right < width + 2 {
        return 0;
    }
    let target = Rect { x: row.x + right - width - 1, width: width + 2, ..row }.intersection(row);
    put(buf, row, right - width, label, Style::new().fg(theme.text).bg(theme.selected));
    hits.push_near(target, Action::ToggleExpanded(index));
    width + 2
}

fn draw_arrows(app: &App, buf: &mut Buffer, row: Rect, hits: &mut Hits) {
    let theme = &app.theme;
    let buttons = [("←", -1, app.sideways > 0), ("→", 1, app.sideways < app.max_sideways())];
    let mut x = row.right() - ARROWS_WIDTH;
    for (label, direction, enabled) in buttons {
        let target = Rect { x, width: ARROW_WIDTH + 2, ..row };
        let (color, back) = if enabled { (theme.text, theme.selected) } else { (theme.line_number, theme.element) };
        let button = Rect { x: x + 1, width: ARROW_WIDTH, ..row };
        fill(buf, button, " ", Style::new().bg(back));
        put(buf, button, ARROW_WIDTH / 2, label, Style::new().fg(color));
        hits.push_near(target, Action::Sideways(direction));
        x += ARROW_WIDTH + 1;
    }
}

fn draw_row(app: &App, buf: &mut Buffer, area: Rect, gutter: &Gutter, index: usize, row: &Row, hits: &mut Hits) {
    let theme = &app.theme;
    let file = &app.files[index];
    match *row {
        Row::Note(note) => {
            put(buf, area, 4, note, Style::new().fg(theme.muted));
        }
        Row::Gap { start, len } => {
            let style = Style::new().fg(theme.muted).bg(theme.surface);
            fill(buf, area, " ", style);
            let offer = if len <= 20 { "show all".to_string() } else { "show 20 more".to_string() };
            let x = put(buf, area, 1, "⇕", style.fg(theme.accent));
            let x = put(buf, area, x + 2, &format!("{len} hidden lines"), style);
            put(buf, area, x + 2, &offer, style.fg(theme.accent));
            hits.exact.push((area, Action::Reveal { file: index, start, len }));
        }
        Row::Line { old, new, changed } => {
            let Some(text) = file.diff.text() else { return };
            let side = |line: Option<usize>, is_old: bool| {
                line.map(|i| {
                    let (lines, spans, words) = if is_old {
                        (&text.old, &file.old_spans, &text.old_words)
                    } else {
                        (&text.new, &file.new_spans, &text.new_words)
                    };
                    let (line, word) = match (changed, is_old) {
                        (false, _) => (theme.background, theme.background),
                        (true, true) => (theme.deleted_line, theme.deleted_word),
                        (true, false) => (theme.added_line, theme.added_word),
                    };
                    Side {
                        text: &lines[i],
                        spans: spans.get(i).map_or(&[], Spans::as_slice),
                        words: words.get(&i).filter(|_| changed).map_or(&[], Vec::as_slice),
                        line,
                        word,
                    }
                })
            };
            let marker = |is_old: bool| {
                let color = if is_old { theme.deleted_marker } else { theme.added_marker };
                changed.then_some(color)
            };
            if gutter.split {
                let left_width = (area.width - 1) / 2;
                let left = Rect { width: left_width, ..area };
                let right = Rect { x: area.x + left_width + 1, width: area.width - left_width - 1, ..area };
                let old_side = if changed { side(old, true) } else { side(new, false) };
                draw_side(app, buf, left, gutter, &[old], marker(true), old_side);
                let divider = Rect { x: area.x + left_width, width: 1, ..area };
                fill(buf, divider, " ", Style::new().bg(theme.surface));
                draw_side(app, buf, right, gutter, &[new], marker(false), side(new, false));
            } else {
                let is_old = new.is_none();
                let shown = if is_old { side(old, true) } else { side(new, false) };
                draw_side(app, buf, area, gutter, &[old, new], marker(is_old), shown);
            }
        }
    }
}

fn draw_side(
    app: &App,
    buf: &mut Buffer,
    area: Rect,
    gutter: &Gutter,
    numbers: &[Option<usize>],
    marker: Option<Color>,
    side: Option<Side>,
) {
    let theme = &app.theme;
    let Some(side) = side else {
        return fill(buf, area, "╱", Style::new().fg(theme.element));
    };
    fill(buf, area, " ", Style::new().bg(side.line));
    let number_style = Style::new().fg(marker.unwrap_or(theme.line_number)).bg(side.line);
    if marker.is_some() {
        fill(buf, Rect { width: 1, ..area }, " ", Style::new().bg(number_style.fg.unwrap_or(side.line)));
    }
    let mut x = 1;
    for number in numbers {
        let label = number.map_or(String::new(), |n| (n + 1).to_string());
        put(buf, area, x, &format!("{label:>width$}", width = gutter.digits), number_style);
        x += gutter.digits as u16 + 1;
    }
    let start = gutter.width().min(area.width);
    let text = Rect { x: area.x + start, width: area.width - start, ..area };
    draw_text(theme, buf, text, app.sideways, &side);
}

fn draw_text(theme: &Theme, buf: &mut Buffer, area: Rect, sideways: usize, side: &Side) {
    let end = sideways + area.width as usize;
    let mut column = 0;
    let mut spans = side.spans.iter();
    let mut span = spans.next();
    let mut span_end = span.map_or(usize::MAX, |s| s.0);
    let mut words = side.words.iter().peekable();
    let mut previous: Option<u16> = None;
    let mut encoded = [0; 4];
    for (i, c) in side.text.char_indices() {
        while i >= span_end {
            span = spans.next();
            span_end = span.map_or(usize::MAX, |s| span_end + s.0);
        }
        while words.next_if(|w| w.end <= i).is_some() {}
        let is_word = words.peek().is_some_and(|w| w.contains(&i));
        let style = Style::new().fg(span.map_or(theme.code, |s| s.1)).bg(if is_word { side.word } else { side.line });
        let width = char_width(c, column);
        if width == 0 {
            if let Some(x) = previous {
                let cell = &mut buf[(x, area.y)];
                let combined = format!("{}{c}", cell.symbol());
                cell.set_symbol(&combined);
            }
            continue;
        }
        if column >= end {
            break;
        }
        let fits = column >= sideways && column + width <= end;
        let invisible = style.fg(theme.invisible);
        previous = None;
        for offset in 0..width {
            let at = column + offset;
            if at < sideways || at >= end {
                continue;
            }
            let x = area.x + (at - sideways) as u16;
            let cell = &mut buf[(x, area.y)];
            match c {
                '\t' => cell.set_symbol(if offset == 0 { "→" } else { " " }).set_style(invisible),
                ' ' => cell.set_symbol("·").set_style(invisible),
                c if is_unsafe(c) => cell.set_symbol("�").set_style(style.fg(theme.deleted)),
                c if fits && offset == 0 => {
                    previous = Some(x);
                    cell.set_symbol(c.encode_utf8(&mut encoded)).set_style(style)
                }
                _ => cell.set_symbol(" ").set_style(style),
            };
        }
        column += width;
    }
}

fn draw_scrollbars(app: &App, buf: &mut Buffer, pane: Rect, hits: &mut Hits) {
    let theme = &app.theme;
    let code = app.areas.code;
    let bottom = Rect { y: code.bottom(), height: 1, ..pane };
    fill(buf, bottom, "─", Style::new().fg(theme.element));
    let hidden = app.max_sideways();
    if hidden > 0 {
        let (start, len) = thumb(bottom.width as usize, app.areas.code_width, app.sideways, hidden);
        let bar = Rect { x: bottom.x + start as u16, width: len as u16, ..bottom };
        fill(buf, bar, "━", Style::new().fg(theme.muted));
    }
    let max = app.max_scroll();
    if max > 0 {
        let height = code.height as usize;
        let (start, len) = thumb(height, height, app.scroll, max);
        let track = Rect { x: code.right(), width: 1, ..code };
        let bar = Rect { y: track.y + start as u16, height: len as u16, ..track };
        fill(buf, bar, " ", Style::new().bg(theme.border));
        hits.exact.push((track, Action::ScrollBar { top: track.y, height: track.height }));
    }
}

fn thumb(track: usize, page: usize, position: usize, max: usize) -> (usize, usize) {
    let len = (track * page / (page + max)).clamp(1, track);
    ((track - len) * position / max, len)
}

fn draw_toolbar(app: &App, buf: &mut Buffer, area: Rect, hits: &mut Hits) {
    let theme = &app.theme;
    let width = |buttons: &[Button], padding: u16| -> u16 {
        buttons.iter().map(|b| label_width(&b.label) as u16 + padding * 2).sum()
    };
    let total = |level: usize| {
        let (left, right, padding) = buttons(app, level);
        let stats = if level < 2 { label_width(&totals(app)) as u16 + 2 } else { 0 };
        width(&left, padding) + width(&right, padding) + stats
    };
    let level = (0..3).find(|level| total(*level) <= area.width).unwrap_or(3);
    let (left, right, padding) = buttons(app, level);
    let mut x = 0;
    for button in &left {
        x = draw_button(theme, buf, area, x, padding, button, hits);
    }
    let mut x = area.width.saturating_sub(width(&right, padding)).max(x);
    if level < 2 {
        let stats = totals(app);
        let row = Rect { height: 1, ..area };
        put_label(buf, row, x.saturating_sub(label_width(&stats) as u16 + 1), &stats);
    }
    for button in &right {
        x = draw_button(theme, buf, area, x, padding, button, hits);
    }
}

fn buttons(app: &App, level: usize) -> (Vec<Button>, Vec<Button>, u16) {
    let theme = &app.theme;
    let button =
        |label: &str, action: Action| Button { label: vec![(label.to_string(), theme.muted)], action, active: false };
    let collapse = match (level, app.any_expanded()) {
        (0, true) => "Collapse all",
        (0, false) => "Expand all",
        _ => "⇕",
    };
    let mut left = vec![button(collapse, Action::CollapseAll)];
    if level < 2 {
        let mut unified = button("Unified", Action::SetSplit(false));
        let mut split = button("Split", Action::SetSplit(true));
        unified.active = !app.saved.split;
        split.active = app.saved.split;
        left.extend([unified, split]);
    } else {
        let label = if app.saved.split { "Split" } else { "Unified" };
        left.push(button(label, Action::SetSplit(!app.saved.split)));
    }
    let limit = [40, 24, 14, 8][level];
    let mut base = button(&truncate(app.base.label(), limit), Action::OpenPicker);
    base.label[0].1 = theme.text;
    base.label.push((" ▾".into(), theme.muted));
    left.push(base);

    let files = if level < 2 { format!("Files {}", app.files.len()) } else { "Files".into() };
    let mut files = button(&files, Action::ToggleFiles);
    files.active = app.files_visible();
    let right = vec![files];
    (left, right, if level < 3 { 2 } else { 1 })
}

fn draw_button(
    theme: &Theme,
    buf: &mut Buffer,
    area: Rect,
    x: u16,
    padding: u16,
    button: &Button,
    hits: &mut Hits,
) -> u16 {
    let width = label_width(&button.label) as u16 + padding * 2;
    let rect = Rect { x: area.x + x, width, ..area }.intersection(area);
    if rect.is_empty() {
        return x + width;
    }
    put_label(buf, rect, padding, &button.label);
    if button.active {
        buf.set_style(rect, Style::new().fg(theme.accent));
    }
    hits.exact.push((rect, button.action.clone()));
    x + width
}

fn draw_files(app: &App, buf: &mut Buffer, area: Rect, hits: &mut Hits) {
    let theme = &app.theme;
    fill(buf, area, " ", Style::new().bg(theme.surface));
    hits.exact.push((area, Action::Absorb));
    if app.is_narrow() {
        fill(buf, Rect { width: 1, ..area }, " ", Style::new().bg(theme.border));
    }
    let title = Rect { height: 1, ..area };
    put(buf, title, 2, &format!("Changes ({})", app.files.len()), Style::new().fg(theme.muted));
    let current = app.current_file();
    let list = app.areas.files;
    for (i, node) in app.tree.iter().skip(app.tree_scroll).take(list.height as usize).enumerate() {
        let row = Rect { x: list.x + 1, y: list.y + i as u16, width: list.width - 1, height: 1 };
        match node {
            Node::Dir { path, name, depth, closed } => {
                let arrow = if *closed { "▸" } else { "▾" };
                let x = put(buf, row, indent(*depth), arrow, Style::new().fg(theme.muted));
                put(buf, row, x + 1, name, Style::new().fg(theme.muted));
                hits.exact.push((row, Action::ToggleDir(path.clone())));
            }
            Node::File { index, name, depth } => {
                let file = &app.files[*index];
                if current == Some(*index) {
                    fill(buf, row, " ", Style::new().bg(theme.selected));
                }
                let stats = match file.diff.body {
                    Body::Text(_) => stats(theme, file.diff.added, file.diff.removed),
                    _ => Vec::new(),
                };
                let stats_width = label_width(&stats) as u16;
                let text = Rect { width: row.width.saturating_sub(stats_width + 2), ..row };
                let status = Style::new().fg(status_color(theme, file.diff.status));
                let x = put(buf, text, indent(*depth), file.status_label(), status);
                put(buf, text, x + 1, name, Style::new().fg(theme.text));
                put_label(buf, row, row.width.saturating_sub(stats_width + 1), &stats);
                hits.exact.push((row, Action::JumpToFile(*index)));
            }
        }
    }
}

fn draw_picker(
    app: &App,
    picker: &Picker,
    buf: &mut Buffer,
    body: Rect,
    button: u16,
    hits: &mut Hits,
) -> (Rect, usize) {
    let theme = &app.theme;
    let matches = picker.matches();
    let width = body.width.min(64);
    let wanted = picker.branches.len() as u16 * BRANCH_HEIGHT + SEARCH_HEIGHT + 2;
    let popup = Rect { x: button.min(body.right() - width), y: body.y, width, height: wanted.min(body.height) };
    fill(buf, popup, " ", Style::new().bg(theme.surface));
    hits.exact.push((popup, Action::Absorb));
    let inner = Rect { x: popup.x + 1, y: popup.y + 1, width: width - 2, height: popup.height.saturating_sub(2) };
    let search = Rect { y: inner.y + 1, height: 1, ..inner };
    if picker.query.is_empty() {
        put(buf, search, 2, "Search branches…", Style::new().fg(theme.line_number));
    } else {
        let x = put(buf, search, 2, &picker.query, Style::new().fg(theme.text));
        put(buf, search, x, "▏", Style::new().fg(theme.accent));
    }
    let rows = (inner.height.saturating_sub(SEARCH_HEIGHT) / BRANCH_HEIGHT) as usize;
    if matches.is_empty() {
        put(buf, Rect { y: search.y + 2, ..search }, 2, "No matching branches", Style::new().fg(theme.muted));
    }
    for (line, (position, index)) in matches.iter().enumerate().skip(picker.offset).take(rows).enumerate() {
        let branch = &picker.branches[*index];
        let y = inner.y + SEARCH_HEIGHT + line as u16 * BRANCH_HEIGHT;
        let row = Rect { y, height: BRANCH_HEIGHT, ..inner };
        if position == picker.selected {
            fill(buf, row, " ", Style::new().bg(theme.selected));
        }
        let top = Rect { height: 1, ..row };
        let detail = Rect { y: y + 1, width: row.width - 1, ..top };
        if branch.base == app.base {
            put(buf, top, 1, "✓", Style::new().fg(theme.accent));
        }
        put(buf, top, 3, branch.base.label(), Style::new().fg(theme.text));
        put(buf, detail, 3, &branch.detail, Style::new().fg(theme.muted));
        hits.exact.push((row, Action::PickBase(*index)));
    }
    (popup, rows)
}

fn totals(app: &App) -> Vec<(String, Color)> {
    let added = app.files.iter().map(|f| f.diff.added).sum();
    let removed = app.files.iter().map(|f| f.diff.removed).sum();
    stats(&app.theme, added, removed)
}

fn stats(theme: &Theme, added: usize, removed: usize) -> Vec<(String, Color)> {
    vec![(format!("+{added} "), theme.added_marker), (format!("−{removed}"), theme.deleted_marker)]
}

fn status_color(theme: &Theme, status: Status) -> Color {
    match status {
        Status::Added => theme.created,
        Status::Deleted => theme.deleted,
        Status::Modified => theme.modified,
        Status::Renamed => theme.accent,
    }
}

fn indent(depth: usize) -> u16 {
    1 + 2 * depth as u16
}

fn right_part(area: Rect, width: u16) -> Rect {
    Rect { x: area.right() - width, width, ..area }
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    text.chars().take(limit - 1).chain(['…']).collect()
}

fn label_width(label: &[(String, Color)]) -> usize {
    label.iter().map(|(text, _)| text.width()).sum()
}

fn put_label(buf: &mut Buffer, area: Rect, mut x: u16, label: &[(String, Color)]) {
    for (text, color) in label {
        x = put(buf, area, x, text, Style::new().fg(*color));
    }
}

fn put(buf: &mut Buffer, area: Rect, x: u16, text: &str, style: Style) -> u16 {
    if x >= area.width || !buf.area.contains(Position::new(area.x + x, area.y)) {
        return x;
    }
    buf.set_stringn(area.x + x, area.y, text, (area.width - x) as usize, style).0 - area.x
}

fn fill(buf: &mut Buffer, area: Rect, symbol: &str, style: Style) {
    for position in area.intersection(buf.area).positions() {
        buf[position].set_symbol(symbol).set_style(style);
    }
}
