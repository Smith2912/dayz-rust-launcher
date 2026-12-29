//! Reuse a successful content hash only for the same Windows file revision.
//! Open the file denying concurrent writes/deletes. If its file ID, USN or
//! timestamps can't be established, fall back to a complete byte comparison.
//!
//! All manifest revisions are consolidated in a single CRC32-protected binary
//! file (`verified-v2.bin`) with automatic read fallback from legacy v1 JSON.
use super::Mapping;
use crate::bincache;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::{fs::File, os::windows::io::AsRawHandle, path::PathBuf};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        FileBasicInfo, FileIdInfo, FileStandardInfo, GetFileInformationByHandleEx,
        FILE_BASIC_INFO, FILE_ID_INFO, FILE_STANDARD_INFO,
    },
    System::{
        Ioctl::{FSCTL_READ_FILE_USN_DATA, READ_FILE_USN_DATA, USN_RECORD_V2},
        IO::DeviceIoControl,
    },
};

const USN_MAGIC: &[u8; 8] = b"DZUSN002";
const USN_VERSION: u32 = 2;

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug)]
pub(super) struct Revision {
    volume: u64,
    file: [u8; 16],
    usn: i64,
    changed: i64,
    written: i64,
    size: u64,
    hash: [u8; 20],
}

impl Revision {
    /// Read file size directly via `FileStandardInfo` plus identity, timestamps,
    /// and USN journal revision — avoiding a redundant `metadata()` syscall.
    pub fn read_size_and_revision(file: &File, m: &Mapping) -> Option<(u64, Option<Self>)> {
        let h = HANDLE(file.as_raw_handle() as isize);
        let mut std_info = FILE_STANDARD_INFO::default();
        unsafe {
            GetFileInformationByHandleEx(
                h,
                FileStandardInfo,
                std::ptr::addr_of_mut!(std_info).cast(),
                std::mem::size_of_val(&std_info) as u32,
            )
            .ok()?;
        }
        if std_info.EndOfFile < 0 {
            return None;
        }
        let size = std_info.EndOfFile as u64;
        if size != m.size {
            return Some((size, None));
        }
        let rev = Self::read_revision_fields(h, m);
        Some((size, rev))
    }

    fn read_revision_fields(h: HANDLE, m: &Mapping) -> Option<Self> {
        let mut id = FILE_ID_INFO::default();
        let mut basic = FILE_BASIC_INFO::default();
        let req = READ_FILE_USN_DATA {
            MinMajorVersion: 2,
            MaxMajorVersion: 2,
        };
        let mut raw = [0u64; 512];
        let mut n = 0;
        // The borrowed file owns the live handle. All inputs and aligned
        // output buffers remain valid for the synchronous calls.
        unsafe {
            GetFileInformationByHandleEx(
                h,
                FileIdInfo,
                std::ptr::addr_of_mut!(id).cast(),
                std::mem::size_of_val(&id) as u32,
            )
            .ok()?;
            GetFileInformationByHandleEx(
                h,
                FileBasicInfo,
                std::ptr::addr_of_mut!(basic).cast(),
                std::mem::size_of_val(&basic) as u32,
            )
            .ok()?;
            DeviceIoControl(
                h,
                FSCTL_READ_FILE_USN_DATA,
                Some(std::ptr::addr_of!(req).cast()),
                std::mem::size_of_val(&req) as u32,
                Some(raw.as_mut_ptr().cast()),
                std::mem::size_of_val(&raw) as u32,
                Some(&mut n),
                None,
            )
            .ok()?;
        }
        if n < 60 {
            return None;
        }
        let record = unsafe { raw.as_ptr().cast::<USN_RECORD_V2>().read_unaligned() };
        if record.MajorVersion != 2
            || record.Usn <= 0
            || basic.ChangeTime <= 0
            || id.FileId.Identifier == [0; 16]
            || id.VolumeSerialNumber == 0
        {
            return None;
        }
        Some(Self {
            volume: id.VolumeSerialNumber,
            file: id.FileId.Identifier,
            usn: record.Usn,
            changed: basic.ChangeTime,
            written: basic.LastWriteTime,
            size: m.size,
            hash: m.sha.as_slice().try_into().ok()?,
        })
    }
}

pub(super) type Records = FxHashMap<String, Revision>;

/// Consolidated binary database storing all manifest file revisions in one file.
#[derive(Default)]
pub(super) struct VerifiedDb {
    path: Option<PathBuf>,
    manifests: FxHashMap<u64, Records>,
    dirty: bool,
}

impl VerifiedDb {
    pub fn load(force: bool) -> Self {
        let path = crate::gui::session::path("verified-v2.bin");
        if force {
            return Self {
                path,
                manifests: FxHashMap::default(),
                dirty: false,
            };
        }
        let manifests = path
            .as_ref()
            .and_then(|p| bincache::load(p, USN_MAGIC, USN_VERSION, 64 << 20))
            .and_then(|b| decode_db(&b))
            .unwrap_or_default();
        Self {
            path,
            manifests,
            dirty: false,
        }
    }

    pub fn records_for(&mut self, manifest: u64, force: bool) -> Option<&Records> {
        if force {
            return None;
        }
        if let std::collections::hash_map::Entry::Vacant(e) = self.manifests.entry(manifest) {
            // One-time read fallback from legacy per-manifest JSON (`verified-v1/{mid}.json`).
            if let Some(legacy) = crate::gui::session::path(&format!("verified-v1/{manifest}.json"))
                .and_then(|p| std::fs::read(p).ok())
                .and_then(|b| {
                    serde_json::from_slice::<std::collections::HashMap<String, Revision>>(&b).ok()
                })
            {
                let mut map =
                    FxHashMap::with_capacity_and_hasher(legacy.len(), Default::default());
                for (k, v) in legacy {
                    map.insert(k, v);
                }
                e.insert(map);
                self.dirty = true;
            }
        }
        self.manifests.get(&manifest)
    }

    pub fn update_manifest(&mut self, manifest: u64, next: Records) {
        if next.is_empty() {
            return;
        }
        if self.manifests.get(&manifest) == Some(&next) {
            return;
        }
        self.manifests.insert(manifest, next);
        self.dirty = true;
    }

    pub fn save_if_dirty(&self) {
        if !self.dirty {
            return;
        }
        let Some(ref path) = self.path else {
            return;
        };
        let payload = encode_db(&self.manifests);
        if let Err(e) = bincache::save(path, USN_MAGIC, USN_VERSION, &payload) {
            tracing::warn!("Could not persist verified-v2.bin: {e}");
        }
    }
}

fn encode_db(db: &FxHashMap<u64, Records>) -> Vec<u8> {
    let mut w = bincache::Writer::with_capacity(db.len() * 1024 + 16);
    w.u32(db.len() as u32);
    for (&mid, recs) in db {
        w.u64(mid);
        w.u32(recs.len() as u32);
        for (name, r) in recs {
            w.str(name);
            w.u64(r.volume);
            w.raw(&r.file);
            w.i64(r.usn);
            w.i64(r.changed);
            w.i64(r.written);
            w.u64(r.size);
            w.raw(&r.hash);
        }
    }
    w.into_bytes()
}

fn decode_db(bytes: &[u8]) -> Option<FxHashMap<u64, Records>> {
    let mut r = bincache::Reader::new(bytes);
    let mcount = r.u32()? as usize;
    if mcount > 100_000 {
        return None;
    }
    let mut db = FxHashMap::with_capacity_and_hasher(mcount, Default::default());
    for _ in 0..mcount {
        let mid = r.u64()?;
        let rcount = r.u32()? as usize;
        if rcount > 100_000 {
            return None;
        }
        let mut recs = FxHashMap::with_capacity_and_hasher(rcount, Default::default());
        for _ in 0..rcount {
            let name = r.str()?;
            let volume = r.u64()?;
            let file: [u8; 16] = r.raw(16)?.try_into().ok()?;
            let usn = r.i64()?;
            let changed = r.i64()?;
            let written = r.i64()?;
            let size = r.u64()?;
            let hash: [u8; 20] = r.raw(20)?.try_into().ok()?;
            recs.insert(
                name,
                Revision {
                    volume,
                    file,
                    usn,
                    changed,
                    written,
                    size,
                    hash,
                },
            );
        }
        db.insert(mid, recs);
    }
    Some(db)
}
