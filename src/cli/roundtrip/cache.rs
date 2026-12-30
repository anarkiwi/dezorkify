//! Successful ZILF builds in a private, content-addressed directory.
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    sync::OnceLock,
};

type Files = BTreeMap<String, [u8; 32]>;

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn digest(path: &Path) -> io::Result<[u8; 32]> {
    Ok(Sha256::digest(fs::read(path)?).into())
}

fn compiler() -> Option<[u8; 32]> {
    static ID: OnceLock<Option<[u8; 32]>> = OnceLock::new();
    *ID.get_or_init(|| {
        let path = env::var_os("PATH")?;
        let mut hash = Sha256::new();
        for name in ["zilf", "zapf"] {
            let exe = env::split_paths(&path)
                .map(|dir| dir.join(name))
                .find(|f| f.is_file())?;
            hash.update(digest(&exe).ok()?);
        }
        Some(hash.finalize().into())
    })
}

fn files(dir: &Path) -> io::Result<Vec<String>> {
    fs::read_dir(dir)?
        .map(|item| {
            let item = item?;
            if !item.file_type()?.is_file() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            item.file_name()
                .into_string()
                .map_err(|_| io::ErrorKind::InvalidData.into())
        })
        .collect()
}

/// The lock covers lookup, compilation and publication, including across test processes.
pub(crate) struct Entry {
    _lock: File,
    root: PathBuf,
    before: Vec<String>,
}

impl Entry {
    pub(crate) fn open(dir: &Path, args: &[&str], input: impl Fn(&str) -> bool) -> Option<Self> {
        let root = env::var_os("DEZORKIFY_ZILF_CACHE").unwrap_or_else(|| ".cache/zilf".into());
        if root.is_empty() {
            return None;
        }
        let before = files(dir).ok()?;
        let mut sources = Files::new();
        for name in before.iter().filter(|name| input(name)) {
            sources.insert(name.clone(), digest(&dir.join(name)).ok()?);
        }
        let key = serde_json::to_vec(&(compiler()?, args, sources)).ok()?;
        let root = PathBuf::from(root).join(format!("v1-{}", hex(&Sha256::digest(key))));
        fs::create_dir_all(&root).ok()?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join("lock"))
            .ok()?;
        lock.lock().ok()?;
        Some(Self {
            _lock: lock,
            root,
            before,
        })
    }

    pub(crate) fn restore(&self, dir: &Path) -> io::Result<bool> {
        let entry = self.root.join("build");
        let Ok(data) = fs::read(entry.join("manifest")) else {
            return Ok(false);
        };
        let Ok(manifest) = serde_json::from_slice::<Files>(&data) else {
            return Ok(false);
        };
        let artifacts = entry.join("outputs");
        if manifest.is_empty()
            || !manifest.iter().all(|(name, expected)| {
                Path::new(name).file_name() == Some(name.as_ref())
                    && !self.before.contains(name)
                    && digest(&artifacts.join(name)).ok().as_ref() == Some(expected)
            })
        {
            return Ok(false);
        }
        for name in manifest.keys() {
            fs::copy(artifacts.join(name), dir.join(name))?;
        }
        Ok(true)
    }

    pub(crate) fn save(self, dir: &Path) -> io::Result<()> {
        let temp = tempfile::tempdir_in(&self.root)?;
        let artifacts = temp.path().join("outputs");
        fs::create_dir(&artifacts)?;
        let mut manifest = Files::new();
        for name in files(dir)? {
            if self.before.contains(&name) {
                continue;
            }
            let target = artifacts.join(&name);
            fs::copy(dir.join(&name), &target)?;
            manifest.insert(name, digest(&target)?);
        }
        fs::write(temp.path().join("manifest"), serde_json::to_vec(&manifest)?)?;
        let entry = self.root.join("build");
        if entry.exists() {
            fs::remove_dir_all(&entry)?
        }
        fs::rename(temp.path(), entry)
    }
}
