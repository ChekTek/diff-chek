use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};

use ratatui::style::Color;
use syntect::easy::HighlightLines;
use syntect::highlighting::Theme;
use syntect::parsing::{SyntaxReference, SyntaxSet};

use crate::Msg;
use crate::diff::FileDiff;

const MAX_LINE: usize = 5000;

pub type Spans = Vec<(usize, Color)>;

pub struct Highlighted {
    pub file: Arc<FileDiff>,
    pub old: Vec<Spans>,
    pub new: Vec<Spans>,
}

pub fn worker(requests: Receiver<Arc<FileDiff>>, results: Sender<Msg>, theme: Theme) {
    let syntaxes = two_face::syntax::extra_newlines();
    for file in requests {
        let Some(text) = file.text() else { continue };
        let old_path = file.old_path.as_ref().unwrap_or(&file.path);
        let new = highlight(&syntaxes, &theme, &file.path, &text.new);
        let old = highlight(&syntaxes, &theme, old_path, &text.old);
        if results.send(Msg::Highlighted(Highlighted { file, old, new })).is_err() {
            return;
        }
    }
}

fn highlight(syntaxes: &SyntaxSet, theme: &Theme, path: &Path, lines: &[String]) -> Vec<Spans> {
    let Some(syntax) = find_syntax(syntaxes, path, lines) else { return Vec::new() };
    if lines.iter().any(|line| line.len() > MAX_LINE) {
        return Vec::new();
    }
    let mut highlighter = HighlightLines::new(syntax, theme);
    let mut result = Vec::with_capacity(lines.len());
    let mut buffer = String::new();
    for line in lines {
        buffer.clear();
        buffer.push_str(line);
        buffer.push('\n');
        let Ok(regions) = highlighter.highlight_line(&buffer, syntaxes) else { break };
        let mut spans: Spans = Vec::new();
        for (style, piece) in regions {
            let c = style.foreground;
            let color = Color::Rgb(c.r, c.g, c.b);
            match spans.last_mut() {
                Some((len, last)) if *last == color => *len += piece.len(),
                _ => spans.push((piece.len(), color)),
            }
        }
        result.push(spans);
    }
    result
}

fn find_syntax<'a>(syntaxes: &'a SyntaxSet, path: &Path, lines: &[String]) -> Option<&'a SyntaxReference> {
    let name = path.file_name()?.to_string_lossy();
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    let alias = match extension.as_ref() {
        "mts" | "cts" => "ts",
        "mjs" | "cjs" | "jsx" => "js",
        "jsonc" | "json5" => "json",
        other => other,
    };
    syntaxes
        .find_syntax_by_extension(&name)
        .or_else(|| syntaxes.find_syntax_by_extension(alias))
        .or_else(|| syntaxes.find_syntax_by_first_line(lines.first()?))
}
