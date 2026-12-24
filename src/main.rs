mod app;
mod diff;
mod git;
mod highlight;
mod loader;
mod state;
mod theme;
mod tree;
mod ui;
mod view;

use std::io::{IsTerminal, Write, stdout};
use std::process::ExitCode;
use std::sync::mpsc::{Receiver, channel};
use std::thread;

use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};

use crate::app::App;
use crate::git::{Base, Repo};
use crate::highlight::Highlighted;
use crate::loader::Snapshot;
use crate::theme::Theme;

const USAGE: &str = "Usage: diff-chek [BASE]

Shows uncommitted changes, or everything since you branched from BASE.

Keys: q quit, j/k scroll, n/p next/previous change, left/right scroll sideways,
      s split/unified, f files, b base, c collapse all,
      e expand/collapse the current file";

const MOUSE_ON: &[u8] = b"\x1b[?1000h\x1b[?1002h\x1b[?1006h";
const MOUSE_OFF: &[u8] = b"\x1b[?1006l\x1b[?1002l\x1b[?1000l";

pub enum Msg {
    Input(Event),
    Loaded(Snapshot),
    Highlighted(Highlighted),
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["-h" | "--help"] => {
            println!("{USAGE}");
            Ok(())
        }
        ["-V" | "--version"] => {
            println!("diff-chek {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        [] => start(None),
        [base] if !base.starts_with('-') => start(Some(base)),
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn start(base: Option<&str>) -> git::Result<()> {
    let repo = Repo::discover()?;
    let base = base.map_or(Ok(Base::Uncommitted), |name| repo.resolve(name))?;
    if !stdout().is_terminal() {
        return Err("diff-chek needs a terminal".into());
    }
    let theme = Theme::detect();
    let (messages, inbox) = channel();
    let (requests, request_inbox) = channel();
    let (highlights, highlight_inbox) = channel();
    let _watcher = loader::watch(&repo, requests.clone()).map_err(|e| format!("Could not watch for changes: {e}"))?;

    let (syntax_theme, sender) = (theme.syntect(), messages.clone());
    thread::spawn(move || highlight::worker(highlight_inbox, sender, syntax_theme));
    let (worker_repo, worker_base, sender) = (repo.clone(), base.clone(), messages.clone());
    thread::spawn(move || loader::worker(worker_repo, worker_base, request_inbox, sender));

    let mut terminal = ratatui::init();
    let restore = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        set_mouse(false);
        restore(info);
    }));
    set_mouse(true);
    thread::spawn(move || {
        while let Ok(event) = event::read() {
            if messages.send(Msg::Input(event)).is_err() {
                return;
            }
        }
    });
    let result = run(&mut terminal, App::new(repo, base, theme, requests, highlights), inbox);
    set_mouse(false);
    ratatui::restore();
    result.map_err(|e| e.to_string())
}

fn run(terminal: &mut DefaultTerminal, mut app: App, inbox: Receiver<Msg>) -> std::io::Result<()> {
    while !app.quit {
        execute!(stdout(), BeginSynchronizedUpdate)?;
        terminal.draw(|frame| ui::draw(&mut app, frame))?;
        execute!(stdout(), EndSynchronizedUpdate)?;
        let Ok(first) = inbox.recv() else { break };
        for message in std::iter::once(first).chain(inbox.try_iter()) {
            match message {
                Msg::Input(event) => app.handle(event),
                Msg::Loaded(snapshot) => app.loaded(snapshot),
                Msg::Highlighted(result) => app.highlighted(result),
            }
        }
    }
    Ok(())
}

fn set_mouse(on: bool) {
    let mut out = stdout();
    let _ = out.write_all(if on { MOUSE_ON } else { MOUSE_OFF });
    let _ = out.flush();
}
