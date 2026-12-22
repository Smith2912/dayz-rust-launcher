//! Reuse a successful content hash only for the same Windows file revision.
//! Open the file denying concurrent writes/deletes. If its file ID, USN or
//! timestamps can't be established, fall back to a complete byte comparison.
use super::Mapping;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs::File, os::windows::io::AsRawHandle, path::PathBuf};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        FileBasicInfo, FileIdInfo, GetFileInformationByHandleEx, FILE_BASIC_INFO, FILE_ID_INFO,
    },
    System::{
        Ioctl::{FSCTL_READ_FILE_USN_DATA, READ_FILE_USN_DATA, USN_RECORD_V2},
        IO::DeviceIoControl,
    },
};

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
    pub fn read(file: &File, m: &Mapping) -> Option<Self> {
        let h = HANDLE(file.as_raw_handle() as isize);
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
        // The fixed fields of the V2 header fit in the initialized buffer.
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
type Records = HashMap<String, Revision>;
#[derive(Default)]
pub(super) struct Index {
    path: Option<PathBuf>,
    previous: Records,
    next: Records,
}
impl Index {
    #[cfg(test)]
    pub fn next_run(self) -> Self {
        Self {
            previous: self.next,
            ..Self::default()
        }
    }
    pub fn load(manifest: u64, force: bool) -> Self {
        let path = crate::gui::session::path(&format!("verified-v1/{manifest}.json"));
        let previous = if force {
            None
        } else {
            path.as_ref()
                .and_then(|p| std::fs::read(p).ok())
                .and_then(|b| serde_json::from_slice(&b).ok())
        };
        Self {
            path,
            previous: previous.unwrap_or_default(),
            next: Records::new(),
        }
    }
    pub fn matches(&self, name: &str, r: &Revision) -> bool {
        self.previous.get(name) == Some(r)
    }
    pub fn record(&mut self, name: &str, r: Revision) {
        self.next.insert(name.into(), r);
    }
    pub fn save(self) {
        if self.previous == self.next || self.next.is_empty() {
            return;
        }
        if let Some(p) = self.path {
            if let Err(e) = crate::gui::session::store(&p, &self.next) {
                tracing::warn!("Could not persist file verification results: {e}");
            }
        }
    }
}
