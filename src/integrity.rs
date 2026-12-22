//! Verify installed content against the Steam client's own installed manifest.
//! Workshop files are read-only. Never repair by deleting user files.
mod revisions;
use anyhow::{ensure, Context, Result};
use prost::Message;
use revisions::{Index, Revision};
use ring::digest;
use std::os::windows::fs::OpenOptionsExt;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};

#[derive(Message, Clone, PartialEq)]
struct Payload {
    #[prost(message, repeated, tag = "1")]
    files: Vec<Mapping>,
}
#[derive(Message, Clone, PartialEq)]
struct Mapping {
    #[prost(string, tag = "1")]
    name: String,
    #[prost(uint64, tag = "2")]
    size: u64,
    #[prost(uint32, tag = "3")]
    flags: u32,
    #[prost(bytes, tag = "5")]
    sha: Vec<u8>,
}
#[derive(Message, Clone, PartialEq)]
struct Metadata {
    #[prost(uint32, tag = "1")]
    app: u32,
    #[prost(uint64, tag = "2")]
    id: u64,
    #[prost(bool, tag = "4")]
    encrypted: bool,
}
fn section<'a>(buf: &mut &'a [u8], magic: u32) -> Result<&'a [u8]> {
    let header = buf.get(..8).context("Short Steam manifest header")?;
    ensure!(
        header[..4] == magic.to_le_bytes(),
        "Unknown Steam manifest format"
    );
    let n = u32::from_le_bytes(header[4..].try_into()?) as usize;
    let data = buf.get(8..8 + n).context("Short Steam manifest section")?;
    *buf = &buf[8 + n..];
    Ok(data)
}
fn payload(bytes: &[u8], id: u64) -> Result<Payload> {
    let mut buf = bytes;
    let data = section(&mut buf, 0x71f617d0)?;
    let meta = Metadata::decode(section(&mut buf, 0x1f4812be)?)?;
    ensure!(
        meta.app == 221100 && meta.id == id && !meta.encrypted,
        "Wrong or unreadable DayZ manifest"
    );
    Ok(Payload::decode(data)?)
}
// Steam writes this section as a flat list of item IDs with one block each.
// Do not use WorkshopItemDetails, which can describe a pending update.
// Steam may replace the ACF between callbacks while committing another
// item. Wait briefly for publication, never relax checks on the resulting data.
fn retry_index<T>(root: &Path, mut read: impl FnMut() -> Result<T>) -> Result<T> {
    let start = std::time::Instant::now();
    loop {
        match read() {
            Ok(v) => return Ok(v),
            Err(e) if start.elapsed() >= std::time::Duration::from_secs(3) => {
                return Err(e).with_context(|| {
                    format!("Cannot read installed Workshop index in {}", root.display())
                })
            }
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    }
}
fn installed(root: &Path) -> Result<HashMap<u64, u64>> {
    let input = fs::read_to_string(root.join("appworkshop_221100.acf"))?;
    let body = input
        .split_once("\"WorkshopItemsInstalled\"")
        .context("Steam install index unavailable")?
        .1;
    let mut ids = HashMap::new();
    let (mut depth, mut id) = (0, None);
    for l in body.lines().map(str::trim) {
        match l {
            "{" => depth += 1,
            "}" => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ if depth == 1 => id = l.trim_matches('"').parse::<u64>().ok(),
            _ if depth == 2 && l.starts_with("\"manifest\"") => {
                let m = l
                    .split('"')
                    .nth(3)
                    .context("Unreadable Workshop manifest ID")?
                    .parse()?;
                ids.insert(id.context("Invalid Workshop ID")?, m);
            }
            _ => {}
        }
    }
    ensure!(depth == 0, "Incomplete Steam install index");
    Ok(ids)
}
fn depot() -> Option<PathBuf> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Valve\Steam")
        .ok()?;
    Some(PathBuf::from(key.get_value::<String, _>("SteamPath").ok()?).join("depotcache"))
}
fn check_file(
    path: &Path,
    m: &Mapping,
    buf: &mut [u8],
    cancel: &AtomicBool,
    index: &mut Index,
) -> Result<bool> {
    ensure!(!cancel.load(Ordering::Relaxed), "Cancelled");
    // FILE_SHARE_READ keeps the revision stable through the digest check.
    let mut f = fs::OpenOptions::new().read(true).share_mode(1).open(path)?;
    ensure!(f.metadata()?.len() == m.size, "Size mismatch");
    // Steam records an all-zero digest for some empty files. Size was checked above.
    if m.size == 0 && m.sha == [0; 20] {
        return Ok(false);
    }
    let revision = Revision::read(&f, m);
    if let Some(r) = revision {
        if index.matches(&m.name, &r) {
            index.record(&m.name, r);
            return Ok(true);
        }
    }
    let mut hash = digest::Context::new(&digest::SHA1_FOR_LEGACY_USE_ONLY);
    loop {
        ensure!(!cancel.load(Ordering::Relaxed), "Cancelled");
        let n = f.read(buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    ensure!(hash.finish().as_ref() == m.sha, "Content mismatch");
    if let Some(r) = revision {
        index.record(&m.name, r);
    }
    Ok(false)
}
#[derive(Default)]
struct Stats {
    reused: AtomicUsize,
    hashed: AtomicUsize,
    bytes: AtomicU64,
}
// Local DayZ packages carry a trailing NUL and the SHA-1 of the PBO body.
// This catches damaged local packages. It does not establish publisher identity.
fn check_local(path: &Path, buf: &mut [u8], cancel: &AtomicBool) -> Result<()> {
    let mut file = fs::File::open(path)?;
    let len = file.metadata()?.len();
    ensure!(len >= 42, "Truncated local PBO");
    let mut body = (&mut file).take(len - 21);
    let mut hash = digest::Context::new(&digest::SHA1_FOR_LEGACY_USE_ONLY);
    loop {
        ensure!(!cancel.load(Ordering::Relaxed), "Cancelled");
        let n = body.read(buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    let mut tail = [0; 21];
    file.read_exact(&mut tail)?;
    ensure!(
        tail[0] == 0 && hash.finish().as_ref() == &tail[1..],
        "Missing or invalid local PBO checksum"
    );
    Ok(())
}
fn check_dir(
    dir: &Path,
    manifest: Option<&Path>,
    id: Option<u64>,
    force: bool,
    stats: &Stats,
    buf: &mut [u8],
    cancel: &AtomicBool,
) -> Result<()> {
    let mut expected = HashSet::new();
    let mut save = None;
    if let Some(file) = manifest {
        let bytes = fs::read(file)
            .with_context(|| format!("Steam manifest missing at {}", file.display()))?;
        let mid = id.context("Missing manifest ID")?;
        let data = payload(&bytes, mid)?;
        let mut index = Index::load(mid, force);
        for m in data.files {
            if m.flags & 64 != 0 {
                continue;
            }
            let name = Path::new(&m.name);
            ensure!(
                !m.name.contains(':')
                    && name.components().all(|c| matches!(c, Component::Normal(_))),
                "Unsafe manifest path"
            );
            let path = dir.join(name);
            if check_file(&path, &m, buf, cancel, &mut index).with_context(|| m.name.clone())? {
                stats.reused.fetch_add(1, Ordering::Relaxed);
            } else {
                stats.hashed.fetch_add(1, Ordering::Relaxed);
                stats.bytes.fetch_add(m.size, Ordering::Relaxed);
            }
            expected.insert(m.name.replace('/', "\\").to_lowercase());
        }
        ensure!(!expected.is_empty(), "Empty manifest");
        save = Some(index);
    }
    let mut count = 0;
    for entry in fs::read_dir(dir.join("addons")).context("Missing addons folder")? {
        let path = entry?.path();
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pbo"))
        {
            if manifest.is_some() {
                ensure!(
                    expected.contains(&path.strip_prefix(dir)?.to_string_lossy().to_lowercase()),
                    "Unexpected addon {}",
                    path.display()
                );
            } else {
                check_local(&path, buf, cancel).with_context(|| path.display().to_string())?;
            }
            count += 1;
        }
    }
    ensure!(count != 0, "No addon PBOs found");
    if let Some(index) = save {
        index.save();
    }
    Ok(())
}
#[derive(Debug)]
pub struct FailedWorkshop(pub Vec<u64>);
impl std::fmt::Display for FailedWorkshop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Workshop verification failed for {} item(s), first ID {}",
            self.0.len(),
            self.0[0]
        )
    }
}
impl std::error::Error for FailedWorkshop {}

pub struct Item {
    pub folder: PathBuf,
    pub workshop: Option<u64>,
}
// Steam downloads and bounded hash workers overlap. No launch result is
// returned until all workers finish and the installed manifest IDs still match.
pub fn verify(
    count: usize,
    cancel: &AtomicBool,
    done: &AtomicUsize,
    force: bool,
    produce: impl FnOnce(&mut dyn FnMut(Item) -> Result<()>) -> Result<()>,
) -> Result<()> {
    use std::sync::{mpsc, Mutex};
    let mut indices: HashMap<PathBuf, (std::time::SystemTime, HashMap<u64, u64>)> = HashMap::new();
    let mut used: HashMap<PathBuf, Vec<(u64, u64)>> = HashMap::new();
    let depot = depot();
    let stats = Stats::default();
    let (tx, rx) = mpsc::sync_channel::<(Item, Option<(PathBuf, u64)>)>(16);
    let rx = Mutex::new(rx);
    // Finish the pass to request all damaged Workshop items together. Never
    // classify cancellations, local files or failed transfers as repairable.
    let failed = Mutex::new(Vec::new());
    std::thread::scope(|scope| -> Result<()> {
        let mut workers = vec![];
        for _ in 0..count.min(4) {
            workers.push(scope.spawn(|| -> Result<()> {
                let mut buf = vec![0; 512 * 1024];
                loop {
                    let next = { rx.lock().unwrap().recv() };
                    let Ok((item, m)) = next else { break };
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let result = check_dir(
                        &item.folder,
                        m.as_ref().map(|x| x.0.as_path()),
                        m.as_ref().map(|x| x.1),
                        force,
                        &stats,
                        &mut buf,
                        cancel,
                    );
                    if let Err(e) = result {
                        if let Some(id) = item.workshop {
                            failed.lock().unwrap().push((id, e));
                            continue;
                        }
                        if cancel.swap(true, Ordering::Relaxed) {
                            break;
                        }
                        return Err(e).with_context(|| {
                            format!("Verification failed for {}", item.folder.display())
                        });
                    }
                    done.fetch_add(1, Ordering::Relaxed);
                }
                Ok(())
            }));
        }
        let result = produce(&mut |item| {
            ensure!(!cancel.load(Ordering::Relaxed), "Cancelled");
            let manifest = if let Some(id) = item.workshop {
                let root = item
                    .folder
                    .ancestors()
                    .nth(3)
                    .context("Invalid Workshop path")?;
                let mid = retry_index(root, || {
                    let time = fs::metadata(root.join("appworkshop_221100.acf"))?.modified()?;
                    if indices
                        .get(root)
                        .is_none_or(|(t, ids)| *t != time || !ids.contains_key(&id))
                    {
                        indices.insert(root.to_owned(), (time, installed(root)?));
                    }
                    indices[root]
                        .1
                        .get(&id)
                        .copied()
                        .with_context(|| format!("Missing Steam manifest for item {id}"))
                })?;
                used.entry(root.to_owned()).or_default().push((id, mid));
                let filename = format!("221100_{mid}.manifest");
                let local = root
                    .ancestors()
                    .nth(2)
                    .context("Missing Steam root")?
                    .join("depotcache")
                    .join(&filename);
                let path = if local.exists() {
                    local
                } else {
                    depot
                        .as_ref()
                        .context("Missing Steam depot cache")?
                        .join(filename)
                };
                Some((path, mid))
            } else {
                None
            };

            let mut task = (item, manifest);
            loop {
                match tx.try_send(task) {
                    Ok(()) => return Ok(()),
                    Err(mpsc::TrySendError::Full(t)) => {
                        ensure!(!cancel.load(Ordering::Relaxed), "Cancelled");
                        task = t;
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(_) => anyhow::bail!("Verification queue closed"),
                }
            }
        });
        drop(tx);
        if result.is_err() {
            cancel.store(true, Ordering::Relaxed);
        }
        for worker in workers {
            worker
                .join()
                .map_err(|_| anyhow::anyhow!("Verification worker failed"))??;
        }
        result
    })?;
    let failed = failed.into_inner().unwrap();
    if !cancel.load(Ordering::Relaxed) && !failed.is_empty() {
        let ids = failed.iter().map(|(id, _)| *id).collect();
        return Err(failed
            .into_iter()
            .next()
            .unwrap()
            .1
            .context(FailedWorkshop(ids)));
    }
    ensure!(
        !cancel.load(Ordering::Relaxed) && done.load(Ordering::Relaxed) == count,
        "Verification interrupted"
    );
    for (root, ids) in used {
        let after = retry_index(&root, || installed(&root))?;
        for (id, mid) in ids {
            ensure!(
                after.get(&id) == Some(&mid),
                "Workshop item {id} changed during verification. Retry."
            );
        }
    }
    let report = format!(
        "Workshop verification: {} unchanged files, fresh checks: {} ({} bytes)",
        stats.reused.load(Ordering::Relaxed),
        stats.hashed.load(Ordering::Relaxed),
        stats.bytes.load(Ordering::Relaxed)
    );
    tracing::info!("{report}");
    #[cfg(test)]
    println!("{report}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handles_brief_index_replacement() {
        let mut attempts = 0;
        let value = retry_index(Path::new("."), || {
            attempts += 1;
            if attempts == 1 {
                return Err(std::io::Error::from(std::io::ErrorKind::NotFound).into());
            }
            Ok(42)
        })
        .unwrap();
        assert_eq!(value, 42);
        assert_eq!(attempts, 2);
    }
    #[test]
    fn local_pbo_damage_is_rejected() {
        let path = std::env::temp_dir().join(format!("local-dayz-{}.pbo", std::process::id()));
        let mut data = vec![1; 64];
        let hash = digest::digest(&digest::SHA1_FOR_LEGACY_USE_ONLY, &data);
        data.push(0);
        data.extend_from_slice(hash.as_ref());
        std::fs::write(&path, &data).unwrap();
        let check = || check_local(&path, &mut [0; 16], &AtomicBool::new(false));
        check().unwrap();
        data[25] ^= 1;
        std::fs::write(&path, &data).unwrap();
        assert!(check().is_err());
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn same_length_corruption_fails() {
        let path = std::env::temp_dir().join(format!("dayz-check-{}.test", std::process::id()));
        let m = Mapping {
            size: 5,
            sha: digest::digest(&digest::SHA1_FOR_LEGACY_USE_ONLY, b"valid")
                .as_ref()
                .to_vec(),
            ..Default::default()
        };
        let check = |index: &mut Index, m: &Mapping| {
            check_file(&path, m, &mut [0; 1024], &AtomicBool::new(false), index)
        };
        fs::write(&path, b"valid").unwrap();
        let time = fs::metadata(&path).unwrap().modified().unwrap();
        let mut index = Index::default();
        assert!(!check(&mut index, &m).unwrap());
        let mut index = index.next_run();
        // A volume without usable USNs must always fall back to hashing.
        let supports_revision = Revision::read(&fs::File::open(&path).unwrap(), &m).is_some();
        assert_eq!(check(&mut index, &m).unwrap(), supports_revision);
        let other = Mapping {
            sha: vec![1; 20],
            ..m.clone()
        };
        assert!(check(&mut index, &other).is_err());
        fs::write(&path, b"wrong").unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(time)
            .unwrap();
        assert!(check(&mut index, &m).is_err());
        fs::remove_file(&path).unwrap();
        assert!(check(&mut index, &m).is_err());
        fs::write(&path, b"other").unwrap();
        assert!(check(&mut index, &m).is_err());
        fs::remove_file(&path).unwrap();
    }
    #[test]
    #[ignore = "Reads every local DayZ Workshop file"]
    fn entire_installed_library() -> Result<()> {
        let game = crate::locator::GamePaths::locate()?.game_dir;
        let root = game.ancestors().nth(2).unwrap().join("workshop");
        let items: Vec<_> = installed(&root)?
            .keys()
            .map(|id| Item {
                folder: root.join("content/221100").join(id.to_string()),
                workshop: Some(*id),
            })
            .collect();
        let start = std::time::Instant::now();
        let done = AtomicUsize::new(0);
        ensure!(!items.is_empty(), "No Workshop items");
        let count = items.len();
        verify(count, &AtomicBool::new(false), &done, true, |push| {
            items.into_iter().try_for_each(push)
        })?;
        println!(
            "Verified {} installed Workshop mods in {:?}",
            count,
            start.elapsed()
        );
        Ok(())
    }
}
