use std::fs;
use std::path::PathBuf;

pub struct Saved {
    pub split: bool,
    pub files_open: bool,
}

impl Saved {
    pub fn load() -> Self {
        let content = path().and_then(|path| fs::read_to_string(path).ok()).unwrap_or_default();
        let is_set = |line: &str| content.lines().any(|l| l == line);
        Self { split: !is_set("view=unified"), files_open: !is_set("files=closed") }
    }

    pub fn save(&self) {
        let Some(path) = path() else { return };
        let view = if self.split { "split" } else { "unified" };
        let files = if self.files_open { "open" } else { "closed" };
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(path, format!("view={view}\nfiles={files}\n"));
    }
}

fn path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| Some(std::env::home_dir()?.join(".local/state")))?;
    Some(base.join("diff-chek/state"))
}
