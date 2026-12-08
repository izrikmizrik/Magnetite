//! The client's cache of server content (docs/design/server-content-delivery.md): the files
//! servers send over `horizon:content` (mods, packs, models), stored by their sha256 and kept
//! between runs. Leaving the game deletes nothing: files go only when the cache is over its
//! limit (the least recently used first) or when the player clears a server.
//!
//! ```text
//! <root>/sha256/ab/abcdef…     the files, never changed once there
//! <root>/servers/<id>.json     a server's files and when it last used each
//! <root>/tmp/                  downloads in progress; what a crash left is removed on open
//! ```
//!
//! A file reaches `sha256/` only whole and checked: it is written to `tmp/` and renamed.
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// A file's sha256.
pub type Hash = [u8; 32];

/// Lowercase hex, the name a file has in the cache.
pub fn hex(hash: &Hash) -> String {
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// A hash from its lowercase hex.
pub fn parse_hex(text: &str) -> Option<Hash> {
    if text.len() != 64 || !text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let mut hash = [0; 32];
    for (i, byte) in hash.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(hash)
}

/// The sha256 of `data`.
pub fn sha256(data: &[u8]) -> Hash {
    Sha256::digest(data).into()
}

/// Whether `id` may name a server's index: 1 to 128 of `A-Z a-z 0-9 . _ -`, not starting with a dot.
pub fn valid_server_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Why a download was thrown away.
#[derive(Debug)]
pub enum DownloadError {
    Io(io::Error),
    /// A piece that doesn't start where the last one ended.
    OutOfOrder {
        expected: u64,
        offset: u64,
    },
    /// More bytes than the offer said.
    TooLong,
    /// Fewer bytes than the offer said, at the end.
    Short {
        size: u64,
        written: u64,
    },
    /// The bytes don't have the offered hash.
    WrongHash,
}

impl From<io::Error> for DownloadError {
    fn from(e: io::Error) -> Self {
        DownloadError::Io(e)
    }
}

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DownloadError::Io(e) => write!(f, "{e}"),
            DownloadError::OutOfOrder { expected, offset } => {
                write!(f, "a piece at {offset}, expected {expected}")
            }
            DownloadError::TooLong => write!(f, "more bytes than offered"),
            DownloadError::Short { size, written } => {
                write!(f, "{written} of {size} bytes")
            }
            DownloadError::WrongHash => write!(f, "the file's hash differs from the offer"),
        }
    }
}

impl std::error::Error for DownloadError {}

/// How much of the cache one server's files take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerUsage {
    pub server: String,
    pub files: usize,
    /// Bytes of its files, shared ones included.
    pub bytes: u64,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Index {
    /// File hash (hex) → when the server last used it (seconds since the epoch).
    files: BTreeMap<String, u64>,
}

/// The cache.
pub struct Store {
    root: PathBuf,
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

impl Store {
    /// Opens (and makes) the cache at `root`, removing downloads a crash left behind.
    pub fn open(root: impl Into<PathBuf>) -> io::Result<Self> {
        let root = root.into();
        for dir in ["sha256", "servers", "tmp"] {
            fs::create_dir_all(root.join(dir))?;
        }
        for entry in fs::read_dir(root.join("tmp"))? {
            let _ = fs::remove_file(entry?.path());
        }
        Ok(Store { root })
    }

    /// Where the file `hash` is, or would be.
    pub fn path(&self, hash: &Hash) -> PathBuf {
        let name = hex(hash);
        self.root.join("sha256").join(&name[..2]).join(name)
    }

    pub fn contains(&self, hash: &Hash) -> bool {
        self.path(hash).is_file()
    }

    /// The hashes of `hashes` the cache lacks, in their order: what a client asks for.
    pub fn missing(&self, hashes: &[Hash]) -> Vec<Hash> {
        hashes
            .iter()
            .filter(|h| !self.contains(h))
            .copied()
            .collect()
    }

    /// Starts receiving the file `hash` of `size` bytes.
    pub fn download(&self, hash: Hash, size: u64) -> io::Result<Download> {
        let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = self
            .root
            .join("tmp")
            .join(format!("{}.{}.{n}", hex(&hash), std::process::id()));
        Ok(Download {
            file: File::create(&tmp)?,
            tmp,
            dest: self.path(&hash),
            hasher: Sha256::new(),
            written: 0,
            size,
            hash,
        })
    }

    fn index_path(&self, server: &str) -> io::Result<PathBuf> {
        if !valid_server_id(server) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("not a server id: {server:?}"),
            ));
        }
        Ok(self.root.join("servers").join(format!("{server}.json")))
    }

    fn read_index(path: &Path) -> Index {
        fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn write_index(&self, path: &Path, index: &Index) -> io::Result<()> {
        let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = self
            .root
            .join("tmp")
            .join(format!("index.{}.{n}", std::process::id()));
        fs::write(
            &tmp,
            serde_json::to_vec_pretty(index).map_err(io::Error::other)?,
        )?;
        fs::rename(tmp, path)
    }

    fn indexes(&self) -> io::Result<Vec<(String, PathBuf, Index)>> {
        let mut out = Vec::new();
        for entry in fs::read_dir(self.root.join("servers"))? {
            let path = entry?.path();
            let Some(server) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".json"))
                .filter(|n| valid_server_id(n))
                .map(str::to_owned)
            else {
                continue;
            };
            let index = Self::read_index(&path);
            out.push((server, path, index));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    /// Records that `server` uses `hashes` at `now` (seconds since the epoch): at every join.
    pub fn touch(&self, server: &str, hashes: &[Hash], now: u64) -> io::Result<()> {
        let path = self.index_path(server)?;
        let mut index = Self::read_index(&path);
        for hash in hashes {
            index.files.insert(hex(hash), now);
        }
        self.write_index(&path, &index)
    }

    fn size_of(&self, hash: &Hash) -> u64 {
        fs::metadata(self.path(hash)).map_or(0, |m| m.len())
    }

    /// Each server's share of the cache, by its id.
    pub fn usage(&self) -> io::Result<Vec<ServerUsage>> {
        Ok(self
            .indexes()?
            .into_iter()
            .map(|(server, _, index)| {
                let present: Vec<Hash> = index
                    .files
                    .keys()
                    .filter_map(|h| parse_hex(h))
                    .filter(|h| self.contains(h))
                    .collect();
                ServerUsage {
                    server,
                    files: present.len(),
                    bytes: present.iter().map(|h| self.size_of(h)).sum(),
                }
            })
            .collect())
    }

    /// Forgets `server` and deletes its files that no other server lists. Returns the bytes freed.
    pub fn clear_server(&self, server: &str) -> io::Result<u64> {
        let path = self.index_path(server)?;
        let index = Self::read_index(&path);
        let _ = fs::remove_file(&path);
        let others: HashSet<String> = self
            .indexes()?
            .into_iter()
            .flat_map(|(_, _, i)| i.files.into_keys())
            .collect();
        let mut freed = 0;
        for hash in index.files.keys().filter(|h| !others.contains(*h)) {
            if let Some(hash) = parse_hex(hash) {
                freed += self.remove(&hash)?;
            }
        }
        Ok(freed)
    }

    fn remove(&self, hash: &Hash) -> io::Result<u64> {
        let size = self.size_of(hash);
        match fs::remove_file(self.path(hash)) {
            Ok(()) => Ok(size),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
            Err(e) => Err(e),
        }
    }

    /// Every file in the cache with its size.
    fn files(&self) -> io::Result<Vec<(Hash, u64)>> {
        let mut out = Vec::new();
        for dir in fs::read_dir(self.root.join("sha256"))? {
            let dir = dir?.path();
            if !dir.is_dir() {
                continue;
            }
            for file in fs::read_dir(dir)? {
                let file = file?;
                if let Some(hash) = file.file_name().to_str().and_then(parse_hex) {
                    out.push((hash, file.metadata()?.len()));
                }
            }
        }
        Ok(out)
    }

    /// Deletes the least recently used files until the cache holds at most `limit` bytes,
    /// never one of `keep` (what the game uses now). Returns the bytes freed.
    pub fn evict(&self, limit: u64, keep: &[Hash]) -> io::Result<u64> {
        let files = self.files()?;
        let mut total: u64 = files.iter().map(|(_, size)| size).sum();
        if total <= limit {
            return Ok(0);
        }
        let mut indexes = self.indexes()?;
        let mut last_used: HashMap<String, u64> = HashMap::new();
        for (_, _, index) in &indexes {
            for (hash, &at) in &index.files {
                let entry = last_used.entry(hash.clone()).or_default();
                *entry = (*entry).max(at);
            }
        }
        let keep: HashSet<&Hash> = keep.iter().collect();
        let mut candidates: Vec<(u64, Hash, u64)> = files
            .into_iter()
            .filter(|(hash, _)| !keep.contains(hash))
            .map(|(hash, size)| (last_used.get(&hex(&hash)).copied().unwrap_or(0), hash, size))
            .collect();
        candidates.sort();
        let mut removed = HashSet::new();
        let mut freed = 0;
        for (_, hash, _) in candidates {
            if total <= limit {
                break;
            }
            let size = self.remove(&hash)?;
            total -= size;
            freed += size;
            removed.insert(hex(&hash));
        }
        for (_, path, index) in &mut indexes {
            let before = index.files.len();
            index.files.retain(|h, _| !removed.contains(h));
            if index.files.len() != before {
                self.write_index(path, index)?;
            }
        }
        Ok(freed)
    }
}

/// A file arriving in pieces, in order. Dropped unfinished, it leaves nothing behind.
pub struct Download {
    file: File,
    tmp: PathBuf,
    dest: PathBuf,
    hasher: Sha256,
    written: u64,
    size: u64,
    hash: Hash,
}

impl Download {
    /// Adds the piece that starts at `offset`.
    pub fn push(&mut self, offset: u64, data: &[u8]) -> Result<(), DownloadError> {
        if offset != self.written {
            return Err(DownloadError::OutOfOrder {
                expected: self.written,
                offset,
            });
        }
        if self.size - self.written < data.len() as u64 {
            return Err(DownloadError::TooLong);
        }
        self.file.write_all(data)?;
        self.hasher.update(data);
        self.written += data.len() as u64;
        Ok(())
    }

    /// Whether every byte arrived.
    pub fn is_complete(&self) -> bool {
        self.written == self.size
    }

    /// Bytes received so far.
    pub fn written(&self) -> u64 {
        self.written
    }

    /// Checks the hash and moves the file into the cache; returns where it is.
    pub fn finish(mut self) -> Result<PathBuf, DownloadError> {
        if !self.is_complete() {
            return Err(DownloadError::Short {
                size: self.size,
                written: self.written,
            });
        }
        let hash: Hash = std::mem::take(&mut self.hasher).finalize().into();
        if hash != self.hash {
            return Err(DownloadError::WrongHash);
        }
        self.file.sync_all()?;
        if let Some(dir) = self.dest.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::rename(&self.tmp, &self.dest)?;
        Ok(self.dest.clone())
    }
}

impl Drop for Download {
    fn drop(&mut self) {
        // After `finish` the file was renamed and this finds nothing.
        let _ = fs::remove_file(&self.tmp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(store: &Store, data: &[u8]) -> Hash {
        let hash = sha256(data);
        let mut download = store.download(hash, data.len() as u64).unwrap();
        for (i, piece) in data.chunks(3).enumerate() {
            download.push((i * 3) as u64, piece).unwrap();
        }
        download.finish().unwrap();
        hash
    }

    fn tmp_is_empty(dir: &Path) -> bool {
        fs::read_dir(dir.join("tmp")).unwrap().next().is_none()
    }

    #[test]
    fn a_file_in_pieces_lands_under_its_hash_and_survives_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let data = b"a model of a lamp, in eleven pieces of three bytes";
        let hash = {
            let store = Store::open(dir.path()).unwrap();
            put(&store, data)
        };
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(fs::read(store.path(&hash)).unwrap(), data);
        assert_eq!(store.missing(&[hash, [0; 32]]), vec![[0; 32]]);
        assert!(tmp_is_empty(dir.path()));
    }

    #[test]
    fn bad_downloads_leave_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let data = b"0123456789";
        let hash = sha256(data);

        let mut d = store.download(hash, 10).unwrap();
        d.push(0, b"01234").unwrap();
        assert!(matches!(
            d.push(6, b"6789"),
            Err(DownloadError::OutOfOrder { expected: 5, .. })
        ));
        assert!(matches!(d.push(5, b"5678901"), Err(DownloadError::TooLong)));
        assert!(matches!(d.finish(), Err(DownloadError::Short { .. })));

        let mut d = store.download(hash, 10).unwrap();
        d.push(0, b"0123456780").unwrap();
        assert!(matches!(d.finish(), Err(DownloadError::WrongHash)));

        assert!(!store.contains(&hash));
        assert!(tmp_is_empty(dir.path()));
    }

    #[test]
    fn eviction_frees_the_least_recently_used_and_spares_what_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let old = put(&store, &[1; 100]);
        let shared = put(&store, &[2; 100]);
        let new = put(&store, &[3; 100]);
        let kept = put(&store, &[4; 100]);
        store.touch("alpha", &[old, shared, kept], 10).unwrap();
        store.touch("beta", &[shared], 30).unwrap();
        store.touch("beta", &[new], 40).unwrap();

        // 400 bytes, limit 250: `kept` is the oldest but kept, then `old` (10) and `shared` (30) go.
        assert_eq!(store.evict(250, &[kept]).unwrap(), 200);
        assert!(!store.contains(&old) && !store.contains(&shared));
        assert!(store.contains(&kept) && store.contains(&new));
        let files: Vec<_> = store
            .usage()
            .unwrap()
            .into_iter()
            .map(|u| (u.server, u.files))
            .collect();
        assert_eq!(files, vec![("alpha".into(), 1), ("beta".into(), 1)]);
        assert_eq!(store.evict(1_000, &[]).unwrap(), 0);
    }

    #[test]
    fn clearing_a_server_keeps_files_another_server_uses() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let own = put(&store, &[1; 10]);
        let shared = put(&store, &[2; 20]);
        store.touch("alpha", &[own, shared], 1).unwrap();
        store.touch("beta", &[shared], 1).unwrap();
        assert_eq!(store.clear_server("alpha").unwrap(), 10);
        assert!(!store.contains(&own));
        assert!(store.contains(&shared));
        assert_eq!(
            store.usage().unwrap(),
            vec![ServerUsage {
                server: "beta".into(),
                files: 1,
                bytes: 20
            }]
        );
    }

    #[test]
    fn server_ids_cannot_leave_the_index_folder() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        for bad in ["", "../x", "a/b", ".hidden", "a\\b"] {
            assert!(store.touch(bad, &[], 0).is_err(), "{bad:?}");
        }
        assert!(store.touch("play.example.org_25565", &[], 0).is_ok());
    }

    #[test]
    fn hex_round_trips() {
        let hash = sha256(b"x");
        assert_eq!(parse_hex(&hex(&hash)), Some(hash));
        assert_eq!(parse_hex(&hex(&hash).to_uppercase()), None);
        assert_eq!(parse_hex("ab"), None);
    }
}
