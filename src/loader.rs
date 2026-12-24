use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::Msg;
use crate::diff::{Body, FileDiff, TextDiff, split_lines};
use crate::git::{Base, Entry, Repo, Result, Status};

const LARGE_BYTES: usize = 512 * 1024;
const BINARY_PROBE: usize = 8000;
const SETTLE: Duration = Duration::from_millis(120);
const MAX_IGNORE_CHECK: usize = 500;

pub enum Request {
    Base(Base),
    Open(PathBuf),
    Changed(Vec<PathBuf>),
}

pub struct Snapshot {
    pub base: Base,
    pub files: Result<Vec<Arc<FileDiff>>>,
}

pub fn watch(repo: &Repo, requests: Sender<Request>) -> notify::Result<RecommendedWatcher> {
    let git_dirs = repo.git_dirs.clone();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else { return };
        if matches!(event.kind, EventKind::Access(_)) {
            return;
        }
        let paths: Vec<PathBuf> = event.paths.into_iter().filter(|p| is_relevant(p, &git_dirs)).collect();
        if !paths.is_empty() {
            let _ = requests.send(Request::Changed(paths));
        }
    })?;
    watcher.watch(&repo.root, RecursiveMode::Recursive)?;
    for dir in repo.git_dirs.iter().filter(|dir| !dir.starts_with(&repo.root)) {
        watcher.watch(dir, RecursiveMode::Recursive)?;
    }
    Ok(watcher)
}

fn is_relevant(path: &Path, git_dirs: &[PathBuf]) -> bool {
    let Some(inside) = git_dirs.iter().find_map(|dir| path.strip_prefix(dir).ok()) else {
        return true;
    };
    let is_lock = path.extension().is_some_and(|e| e == "lock");
    !is_lock
        && (inside.starts_with("refs") || ["HEAD", "index", "packed-refs"].iter().any(|name| inside == Path::new(name)))
}

pub fn worker(repo: Repo, base: Base, requests: Receiver<Request>, results: Sender<Msg>) {
    let mut loader = Loader { repo, base, opened: HashSet::new(), files: Vec::new() };
    if results.send(Msg::Loaded(loader.load())).is_err() {
        return;
    }
    let mut pause = SETTLE;
    while let Ok(first) = requests.recv() {
        let mut changed = Vec::new();
        let mut asked = loader.accept(first, &mut changed);
        if !asked {
            let until = Instant::now() + pause;
            while let Ok(next) = requests.recv_timeout(until.saturating_duration_since(Instant::now())) {
                asked |= loader.accept(next, &mut changed);
                if asked {
                    break;
                }
            }
        }
        while let Ok(next) = requests.try_recv() {
            asked |= loader.accept(next, &mut changed);
        }
        if !asked && loader.is_noise(changed) {
            continue;
        }
        let started = Instant::now();
        let previous = loader.files.clone();
        let snapshot = loader.load();
        pause = SETTLE.max(started.elapsed() * 2);
        let same = snapshot.files.is_ok()
            && previous.len() == loader.files.len()
            && previous.iter().zip(&loader.files).all(|(a, b)| Arc::ptr_eq(a, b));
        if (asked || !same) && results.send(Msg::Loaded(snapshot)).is_err() {
            return;
        }
    }
}

struct Loader {
    repo: Repo,
    base: Base,
    opened: HashSet<PathBuf>,
    files: Vec<Arc<FileDiff>>,
}

impl Loader {
    fn accept(&mut self, request: Request, changed: &mut Vec<PathBuf>) -> bool {
        match request {
            Request::Base(base) => self.base = base,
            Request::Open(path) => {
                self.opened.insert(path);
            }
            Request::Changed(paths) => {
                changed.extend(paths);
                return false;
            }
        }
        true
    }

    fn is_noise(&self, mut changed: Vec<PathBuf>) -> bool {
        changed.sort();
        changed.dedup();
        let in_git = |path: &PathBuf| self.repo.git_dirs.iter().any(|dir| path.starts_with(dir));
        changed.len() <= MAX_IGNORE_CHECK
            && !changed.iter().any(|path| in_git(path) || *path == self.repo.root)
            && self.repo.all_ignored(&changed)
    }

    fn load(&mut self) -> Snapshot {
        let files = self.load_files();
        self.files = files.as_ref().cloned().unwrap_or_default();
        Snapshot { base: self.base.clone(), files }
    }

    fn load_files(&self) -> Result<Vec<Arc<FileDiff>>> {
        let entries = self.repo.entries(&self.base)?;
        let mut ids: Vec<String> = entries.iter().filter(|e| !e.submodule).filter_map(|e| e.old_id.clone()).collect();
        ids.sort();
        ids.dedup();
        let blobs: HashMap<String, Vec<u8>> = ids.iter().cloned().zip(self.repo.blobs(&ids)?).collect();
        let cached: HashMap<&Path, &Arc<FileDiff>> = self.files.iter().map(|f| (f.path.as_path(), f)).collect();

        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
        let size = entries.len().div_ceil(threads).max(1);
        let files = std::thread::scope(|scope| {
            let workers: Vec<_> = entries
                .chunks(size)
                .map(|chunk| {
                    let (blobs, cached) = (&blobs, &cached);
                    scope.spawn(move || {
                        let build = |entry: &Entry| self.build(entry, blobs, cached.get(entry.path.as_path()).copied());
                        chunk.iter().map(build).collect::<Vec<_>>()
                    })
                })
                .collect();
            workers.into_iter().flat_map(|w| w.join().unwrap_or_default()).collect()
        });
        Ok(files)
    }

    fn build(&self, entry: &Entry, blobs: &HashMap<String, Vec<u8>>, cached: Option<&Arc<FileDiff>>) -> Arc<FileDiff> {
        let body = self.body(entry, blobs);
        if let Some(cached) = cached
            && cached.status == entry.status
            && cached.old_id == entry.old_id
            && cached.old_path == entry.old_path
            && match (&cached.body, &body) {
                (Body::Text(a), Loaded::Lines(_, new)) => a.new == *new,
                (Body::Large, Loaded::Large) => true,
                (Body::Note(a), Loaded::Note(b)) => a == b,
                _ => false,
            }
        {
            return cached.clone();
        }
        let body = match body {
            Loaded::Large => Body::Large,
            Loaded::Note(note) => Body::Note(note),
            Loaded::Lines(old, new) => {
                let text = TextDiff::new(old, new);
                if text.has_changes() { Body::Text(text) } else { Body::Note(unchanged_note(entry)) }
            }
        };
        Arc::new(FileDiff::new(entry.clone(), body))
    }

    fn body(&self, entry: &Entry, blobs: &HashMap<String, Vec<u8>>) -> Loaded {
        if entry.submodule {
            return Loaded::Note("Submodule changed");
        }
        let empty = Vec::new();
        let old = entry.old_id.as_ref().and_then(|id| blobs.get(id)).unwrap_or(&empty);
        let path = self.repo.root.join(&entry.path);
        let is_open = self.opened.contains(&entry.path);
        let metadata = fs::symlink_metadata(&path).ok().filter(|_| entry.status != Status::Deleted);
        let new_size = metadata.as_ref().map_or(0, |m| m.len() as usize);
        if !is_open && old.len().max(new_size) > LARGE_BYTES {
            return Loaded::Large;
        }
        let new = match metadata {
            None => Vec::new(),
            Some(m) if m.is_symlink() => {
                fs::read_link(&path).map(|target| target.as_os_str().as_bytes().to_vec()).unwrap_or_default()
            }
            Some(m) if m.is_file() => match fs::read(&path) {
                Ok(content) => content,
                Err(_) => return Loaded::Note("This file could not be read"),
            },
            Some(_) => return Loaded::Note("Not a regular file"),
        };
        if is_binary(old) || is_binary(&new) {
            return Loaded::Note("Binary file");
        }
        Loaded::Lines(split_lines(old), split_lines(&new))
    }
}

enum Loaded {
    Lines(Vec<String>, Vec<String>),
    Large,
    Note(&'static str),
}

fn is_binary(content: &[u8]) -> bool {
    content[..content.len().min(BINARY_PROBE)].contains(&0)
}

fn unchanged_note(entry: &Entry) -> &'static str {
    match entry.status {
        Status::Renamed => "Renamed without changes",
        Status::Added | Status::Deleted => "Empty file",
        Status::Modified => "Only line endings or file permissions changed",
    }
}
