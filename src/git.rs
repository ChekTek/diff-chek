use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub type Result<T> = std::result::Result<T, String>;

#[derive(Clone, PartialEq)]
pub enum Base {
    Uncommitted,
    Rev { label: String, rev: String },
}

impl Base {
    pub fn label(&self) -> &str {
        match self {
            Base::Uncommitted => "Uncommitted",
            Base::Rev { label, .. } => label,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Status {
    Added,
    Modified,
    Deleted,
    Renamed,
}

#[derive(Clone)]
pub struct Entry {
    pub path: PathBuf,
    pub old_path: Option<PathBuf>,
    pub status: Status,
    pub old_id: Option<String>,
    pub submodule: bool,
}

pub struct Branch {
    pub base: Base,
    pub detail: String,
}

#[derive(Clone)]
pub struct Repo {
    pub root: PathBuf,
    pub git_dirs: Vec<PathBuf>,
}

impl Repo {
    pub fn discover() -> Result<Self> {
        let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
        let path = |args: &[&str]| run(&cwd, args).map(|out| to_path(out.trim_ascii_end()));
        let root = path(&["rev-parse", "--show-toplevel"])?;
        let mut git_dirs = Vec::new();
        for flag in ["--absolute-git-dir", "--git-common-dir"] {
            let dir = cwd.join(path(&["rev-parse", flag])?);
            let dir = dir.canonicalize().unwrap_or(dir);
            if !git_dirs.contains(&dir) {
                git_dirs.push(dir);
            }
        }
        Ok(Self { root, git_dirs })
    }

    fn text(&self, args: &[&str]) -> Result<String> {
        run(&self.root, args).map(|out| String::from_utf8_lossy(&out).trim_end().to_string())
    }

    fn has_ref(&self, name: &str) -> bool {
        self.text(&["rev-parse", "--verify", "--quiet", "--end-of-options", name]).is_ok()
    }

    pub fn resolve(&self, name: &str) -> Result<Base> {
        let commit = format!("{name}^{{commit}}");
        if !self.has_ref(&commit) {
            return Err(format!("'{name}' is not a branch or commit in this repository"));
        }
        let local = format!("refs/heads/{name}");
        let rev = if self.has_ref(&local) { local } else { name.to_string() };
        Ok(Base::Rev { label: name.to_string(), rev })
    }

    pub fn branches(&self) -> Result<Vec<Branch>> {
        let current = self.text(&["symbolic-ref", "--quiet", "--short", "HEAD"]).unwrap_or_default();
        let log = self.text(&[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname:lstrip=2)%00%(authorname)%00%(committerdate:relative)%00%(subject)",
            "refs/heads",
        ])?;
        let mut branches: Vec<Branch> = log
            .lines()
            .filter_map(|line| {
                let mut parts = line.splitn(4, '\0');
                let name = parts.next()?;
                let detail = parts.collect::<Vec<_>>().join(" • ");
                (name != current).then(|| Branch {
                    base: Base::Rev { label: name.to_string(), rev: format!("refs/heads/{name}") },
                    detail,
                })
            })
            .collect();
        if let Some(default) = self.default_branch()
            && default != current
        {
            match branches.iter().position(|b| b.base.label() == default) {
                Some(i) => branches[..=i].rotate_right(1),
                None => {
                    if let Ok(base) = self.resolve(&default) {
                        branches.insert(0, Branch { base, detail: "Default branch".into() });
                    }
                }
            }
        }
        branches.insert(0, Branch { base: Base::Uncommitted, detail: "Changes since the last commit".into() });
        Ok(branches)
    }

    fn default_branch(&self) -> Option<String> {
        let is_local = |name: &str| self.has_ref(&format!("refs/heads/{name}"));
        if let Ok(remote) = self.text(&["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"]) {
            let local = remote.strip_prefix("origin/").unwrap_or(&remote).to_string();
            return Some(if is_local(&local) { local } else { remote });
        }
        let configured = self.text(&["config", "init.defaultBranch"]).unwrap_or_default();
        [configured.as_str(), "main", "master"]
            .into_iter()
            .find(|name| !name.is_empty() && is_local(name))
            .map(str::to_string)
    }

    fn base_commit(&self, base: &Base) -> Result<String> {
        match base {
            Base::Uncommitted if self.has_ref("HEAD") => Ok("HEAD".into()),
            Base::Uncommitted => self.text(&["hash-object", "-t", "tree", "/dev/null"]),
            Base::Rev { label, rev } => self
                .text(&["merge-base", rev, "HEAD"])
                .map_err(|_| format!("This branch shares no history with '{label}'")),
        }
    }

    pub fn entries(&self, base: &Base) -> Result<Vec<Entry>> {
        let commit = self.base_commit(base)?;
        let raw = run(&self.root, &["diff", "--raw", "-z", "--no-abbrev", "-M", "--no-ext-diff", &commit, "--"])?;
        let mut entries = BTreeMap::new();
        let mut fields = raw.split(|b| *b == 0).filter(|f| !f.is_empty());
        while let Some(meta) = fields.next() {
            let meta = String::from_utf8_lossy(meta).into_owned();
            let parts: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
            let [old_mode, new_mode, old_id, _, code] = parts[..] else {
                return Err("Could not read the output of git diff".into());
            };
            let Some(first) = fields.next().map(to_path) else { break };
            let (path, old_path) = match code.as_bytes()[0] {
                b'R' | b'C' => match fields.next() {
                    Some(new) => (to_path(new), Some(first)),
                    None => break,
                },
                _ => (first, None),
            };
            let status = match code.as_bytes()[0] {
                b'A' => Status::Added,
                b'D' => Status::Deleted,
                b'R' => Status::Renamed,
                b'C' => Status::Added,
                _ => Status::Modified,
            };
            let entry = Entry {
                path: path.clone(),
                old_path,
                status,
                old_id: old_id.bytes().any(|b| b != b'0').then(|| old_id.to_string()),
                submodule: old_mode == "160000" || new_mode == "160000",
            };
            if code == "U" {
                entries.entry(path).or_insert(entry);
            } else {
                entries.insert(path, entry);
            }
        }
        let untracked = run(&self.root, &["ls-files", "-z", "--others", "--exclude-standard"])?;
        for name in untracked.split(|b| *b == 0) {
            if name.is_empty() || name.ends_with(b"/") {
                continue;
            }
            let path = to_path(name);
            entries.entry(path.clone()).and_modify(|entry| entry.status = Status::Modified).or_insert(Entry {
                path,
                old_path: None,
                status: Status::Added,
                old_id: None,
                submodule: false,
            });
        }
        Ok(entries.into_values().collect())
    }

    pub fn blobs(&self, ids: &[String]) -> Result<Vec<Vec<u8>>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut child = command(&self.root, &["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut stdin = child.stdin.take().ok_or("git cat-file has no input")?;
        let mut stdout = BufReader::new(child.stdout.take().ok_or("git cat-file has no output")?);
        let request = ids.join("\n") + "\n";
        let writer = std::thread::spawn(move || stdin.write_all(request.as_bytes()));
        let mut blobs = Vec::with_capacity(ids.len());
        for _ in ids {
            let mut header = String::new();
            stdout.read_line(&mut header).map_err(|e| e.to_string())?;
            let size = header.trim_end().rsplit(' ').next().and_then(|s| s.parse::<usize>().ok());
            let mut blob = Vec::new();
            if let Some(size) = size {
                blob = vec![0; size + 1];
                stdout.read_exact(&mut blob).map_err(|e| e.to_string())?;
                blob.pop();
            }
            blobs.push(blob);
        }
        let _ = writer.join();
        let _ = child.wait();
        Ok(blobs)
    }

    pub fn all_ignored(&self, paths: &[PathBuf]) -> bool {
        let Ok(mut child) = command(&self.root, &["check-ignore", "-z", "--stdin"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        let mut request = Vec::new();
        for path in paths {
            request.extend_from_slice(path.as_os_str().as_bytes());
            request.push(0);
        }
        let Some(mut stdin) = child.stdin.take() else { return false };
        let writer = std::thread::spawn(move || stdin.write_all(&request));
        let output = child.wait_with_output();
        let _ = writer.join();
        output.is_ok_and(|out| out.stdout.iter().filter(|b| **b == 0).count() == paths.len())
    }
}

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command.current_dir(dir).args(args).env("GIT_OPTIONAL_LOCKS", "0");
    command
}

fn run(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let output = command(dir, args).stdin(Stdio::null()).output().map_err(|e| format!("Could not run git: {e}"))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

fn to_path(bytes: &[u8]) -> PathBuf {
    PathBuf::from(OsStr::from_bytes(bytes))
}
