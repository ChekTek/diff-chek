use std::fs::File;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::str::FromStr;

use ratatui::crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use ratatui::style::Color;
use syntect::highlighting::{
    Color as SyntectColor, ScopeSelectors, StyleModifier, Theme as SyntectTheme, ThemeItem, ThemeSettings,
};

pub struct Theme {
    pub background: Color,
    pub surface: Color,
    pub element: Color,
    pub selected: Color,
    pub border: Color,
    pub text: Color,
    pub muted: Color,
    pub accent: Color,
    pub code: Color,
    pub line_number: Color,
    pub invisible: Color,
    pub created: Color,
    pub deleted: Color,
    pub modified: Color,
    pub added_marker: Color,
    pub deleted_marker: Color,
    pub added_line: Color,
    pub deleted_line: Color,
    pub added_word: Color,
    pub deleted_word: Color,
    syntax: Syntax,
}

#[derive(Clone, Copy)]
struct Syntax {
    code: u32,
    attribute: u32,
    boolean: u32,
    comment: u32,
    constant: u32,
    escape: u32,
    function: u32,
    keyword: u32,
    number: u32,
    operator: u32,
    parameter: u32,
    property: u32,
    regex: u32,
    string: u32,
    title: u32,
    type_name: u32,
    special: u32,
}

impl Theme {
    pub fn dark() -> Self {
        let background = 0x282c33;
        Self {
            background: rgb(background),
            surface: rgb(0x2f343e),
            element: rgb(0x363c46),
            selected: rgb(0x454a56),
            border: rgb(0x464b57),
            text: rgb(0xdce0e5),
            muted: rgb(0xa9afbc),
            accent: rgb(0x74ade8),
            code: rgb(0xacb2be),
            line_number: rgb(0x4e5a5f),
            invisible: rgb(0x4e5a5f),
            created: rgb(0xa1c181),
            deleted: rgb(0xd07277),
            modified: rgb(0xdec184),
            added_marker: rgb(0x27a657),
            deleted_marker: rgb(0xe06c76),
            added_line: blend(0x27a657, background, 0.14),
            deleted_line: blend(0xe06c76, background, 0.14),
            added_word: blend(0x2ea048, background, 0.42),
            deleted_word: blend(0x78081b, background, 0.8),
            syntax: Syntax {
                code: 0xacb2be,
                attribute: 0x74ade8,
                boolean: 0xbf956a,
                comment: 0x5d636f,
                constant: 0xdfc184,
                escape: 0x878e98,
                function: 0x73ade9,
                keyword: 0xb477cf,
                number: 0xbf956a,
                operator: 0x6eb4bf,
                parameter: 0xd07277,
                property: 0xd07277,
                regex: 0xbf956a,
                string: 0xa1c181,
                title: 0xd07277,
                type_name: 0x6eb4bf,
                special: 0xbf956a,
            },
        }
    }

    pub fn light() -> Self {
        let background = 0xfafafa;
        Self {
            background: rgb(background),
            surface: rgb(0xebebec),
            element: rgb(0xdfdfe0),
            selected: rgb(0xcacaca),
            border: rgb(0xc9c9ca),
            text: rgb(0x242529),
            muted: rgb(0x58585a),
            accent: rgb(0x5c78e2),
            code: rgb(0x242529),
            line_number: rgb(0xb4b4bb),
            invisible: rgb(0xb4b4bb),
            created: rgb(0x669f59),
            deleted: rgb(0xd36151),
            modified: rgb(0xa48819),
            added_marker: rgb(0x27a657),
            deleted_marker: rgb(0xe06c76),
            added_line: blend(0x27a657, background, 0.14),
            deleted_line: blend(0xe06c76, background, 0.14),
            added_word: blend(0x2ea048, background, 0.35),
            deleted_word: blend(0xf85149, background, 0.4),
            syntax: Syntax {
                code: 0x242529,
                attribute: 0x5c78e2,
                boolean: 0xad6e25,
                comment: 0xa2a3a7,
                constant: 0xc18401,
                escape: 0x7c7e86,
                function: 0x5b79e3,
                keyword: 0xa449ab,
                number: 0xad6e25,
                operator: 0x3882b7,
                parameter: 0xd3604f,
                property: 0xd3604f,
                regex: 0xad6e26,
                string: 0x649f57,
                title: 0xd3604f,
                type_name: 0x3882b7,
                special: 0xad6e25,
            },
        }
    }

    pub fn detect() -> Self {
        match terminal_background() {
            Some([r, g, b]) if 0.299 * r + 0.587 * g + 0.114 * b > 0.5 => Self::light(),
            _ => Self::dark(),
        }
    }

    pub fn syntect(&self) -> SyntectTheme {
        let s = self.syntax;
        let rules = [
            ("comment, punctuation.definition.comment", s.comment),
            ("string, punctuation.definition.string, markup.raw", s.string),
            ("string.regexp", s.regex),
            ("constant.character.escape", s.escape),
            ("constant", s.constant),
            ("constant.numeric", s.number),
            ("constant.language", s.boolean),
            ("keyword, storage", s.keyword),
            ("keyword.operator, storage.type.function.arrow", s.operator),
            (
                "keyword.operator.new, keyword.operator.expression, keyword.operator.word, keyword.operator.logical.python",
                s.keyword,
            ),
            ("entity.name.function, support.function, variable.function", s.function),
            (
                "entity.name.type, entity.name.class, entity.name.struct, entity.name.enum, entity.other.inherited-class, support.type, support.class, storage.type.rust",
                s.type_name,
            ),
            ("entity.name.tag", s.attribute),
            ("entity.other.attribute-name", s.attribute),
            (
                "variable.other.property, variable.other.object.property, variable.other.member, meta.object-literal.key, support.type.property-name, entity.name.tag.yaml",
                s.property,
            ),
            (
                "meta.mapping.key.json string, meta.structure.dictionary.key.json string, support.type.property-name.json, support.type.property-name.json punctuation",
                s.property,
            ),
            ("meta.object-literal.key entity.name.function", s.function),
            ("variable.parameter", s.parameter),
            ("variable.language", s.special),
            ("markup.heading, entity.name.section", s.title),
            ("meta.template.expression, meta.interpolation", s.code),
        ];
        SyntectTheme {
            settings: ThemeSettings { foreground: Some(syntect_color(s.code)), ..Default::default() },
            scopes: rules
                .into_iter()
                .filter_map(|(selector, color)| {
                    Some(ThemeItem {
                        scope: ScopeSelectors::from_str(selector).ok()?,
                        style: StyleModifier { foreground: Some(syntect_color(color)), ..Default::default() },
                    })
                })
                .collect(),
            ..Default::default()
        }
    }
}

fn channels(hex: u32) -> [u8; 3] {
    [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8]
}

fn rgb(hex: u32) -> Color {
    let [r, g, b] = channels(hex);
    Color::Rgb(r, g, b)
}

fn blend(top: u32, bottom: u32, alpha: f32) -> Color {
    let (top, bottom) = (channels(top), channels(bottom));
    let mix = |i: usize| (top[i] as f32 * alpha + bottom[i] as f32 * (1.0 - alpha)).round() as u8;
    Color::Rgb(mix(0), mix(1), mix(2))
}

fn syntect_color(hex: u32) -> SyntectColor {
    let [r, g, b] = channels(hex);
    SyntectColor { r, g, b, a: 255 }
}

/// Asks the terminal for its background colour. A device attributes query follows it,
/// because every terminal answers that one, which ends the wait early.
fn terminal_background() -> Option<[f32; 3]> {
    enable_raw_mode().ok()?;
    let reply = query_background();
    let _ = disable_raw_mode();
    let reply = reply?;
    let color = reply.split("rgb:").nth(1)?;
    let mut channels = color.split('/').map(|part| {
        let digits: String = part.chars().take_while(char::is_ascii_hexdigit).collect();
        let max = 16f32.powi(digits.len() as i32) - 1.0;
        u32::from_str_radix(&digits, 16).ok().map(|value| value as f32 / max)
    });
    Some([channels.next()??, channels.next()??, channels.next()??])
}

fn query_background() -> Option<String> {
    let mut tty = File::options().read(true).write(true).open("/dev/tty").ok()?;
    let read_with_timeout = Command::new("stty")
        .args(["min", "0", "time", "5"])
        .stdin(Stdio::from(tty.try_clone().ok()?))
        .stderr(Stdio::null())
        .status()
        .ok()?;
    if !read_with_timeout.success() {
        return None;
    }
    tty.write_all(b"\x1b]11;?\x07\x1b[c").ok()?;
    let mut reply = Vec::new();
    let mut chunk = [0; 256];
    loop {
        match tty.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => reply.extend_from_slice(&chunk[..n]),
        }
        let text = String::from_utf8_lossy(&reply);
        if text.rsplit("\x1b[?").next().is_some_and(|tail| text.contains("\x1b[?") && tail.contains('c')) {
            break;
        }
    }
    Some(String::from_utf8_lossy(&reply).into_owned())
}
