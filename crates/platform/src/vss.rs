//! Volume snapshots of Windows (VSS, SDD §11.7, RF-59): a copy of the files of a local source
//! reads them from a non-persistent snapshot of their volume, so files open in another
//! program are copied too. The snapshot is released when the [`VolumeSnapshot`] is dropped
//! (`Cleanup`). Without administrator rights VSS refuses: the copy goes on without it and
//! locked files are warnings.
//!
//! The path helpers are pure and tested everywhere; the snapshot itself only exists on
//! Windows (`IVssBackupComponents` through its vtable: the `windows` crate does not bind it)
//! and could only be checked by hand there.

/// Why a snapshot could not be taken.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VssError {
    /// VSS needs administrator rights.
    #[error("administrator rights are needed")]
    NotAdmin,
    /// Not on this system, or not for this path (a network share).
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("failed: {0}")]
    Failed(String),
}

/// The root of the local volume of `path`, as VSS wants it (`C:\`). Accepts native paths
/// (`C:\data`), the Arka form (`/C:/data`) and `\\?\C:\data`; `None` for shares and
/// anything else.
#[must_use]
pub fn volume_root(path: &str) -> Option<String> {
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let path = path.strip_prefix('/').unwrap_or(path);
    let bytes = path.as_bytes();
    match bytes {
        [letter, b':', rest @ ..]
            if letter.is_ascii_alphabetic()
                && matches!(rest.first(), None | Some(b'\\' | b'/')) =>
        {
            Some(format!("{}:\\", char::from(*letter).to_ascii_uppercase()))
        }
        _ => None,
    }
}

/// `path` (on `volume`, e.g. `C:\`) inside the snapshot whose device is `device`
/// (`\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy3`). `None` if `path` is not on it.
#[must_use]
pub fn in_snapshot(device: &str, volume: &str, path: &str) -> Option<String> {
    let native = path.strip_prefix(r"\\?\").unwrap_or(path);
    let native = native
        .strip_prefix('/')
        .unwrap_or(native)
        .replace('/', "\\");
    if volume_root(&native)?.as_str() != volume {
        return None;
    }
    let rest = native.get(3..).unwrap_or("");
    let device = device.trim_end_matches('\\');
    Some(if rest.is_empty() {
        format!("{device}\\")
    } else {
        format!("{device}\\{rest}")
    })
}

/// A snapshot of a local volume, alive until dropped.
#[derive(Debug)]
pub struct VolumeSnapshot {
    volume: String,
    device: String,
    #[cfg(target_os = "windows")]
    _inner: imp::Snapshot,
}

impl VolumeSnapshot {
    /// Takes a snapshot of `volume` (`C:\`). Blocking (seconds): call it off the runtime.
    pub fn take(volume: &str) -> Result<Self, VssError> {
        #[cfg(target_os = "windows")]
        {
            let (inner, device) = imp::Snapshot::take(volume)?;
            Ok(Self {
                volume: volume.to_owned(),
                device,
                _inner: inner,
            })
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = volume;
            Err(VssError::Unsupported(
                "VSS only exists on Windows".to_owned(),
            ))
        }
    }

    #[must_use]
    pub fn volume(&self) -> &str {
        &self.volume
    }

    /// `\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopyN`.
    #[must_use]
    pub fn device(&self) -> &str {
        &self.device
    }

    /// Where `path` is read inside the snapshot.
    #[must_use]
    pub fn translate(&self, path: &str) -> Option<String> {
        in_snapshot(&self.device, &self.volume, path)
    }
}

#[cfg(target_os = "windows")]
mod imp {
    //! `IVssBackupComponents` by vtable index (vsbackup.h order, after `IUnknown`).

    use std::ffi::c_void;

    use windows::Win32::Storage::Vss::{
        IVssAsync, VSS_BT_COPY, VSS_CTX_FILE_SHARE_BACKUP, VSS_SNAPSHOT_PROP,
    };
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree};
    use windows::core::{GUID, HRESULT, Interface};

    use super::VssError;

    #[link(name = "vssapi", kind = "raw-dylib")]
    unsafe extern "system" {
        fn CreateVssBackupComponentsInternal(components: *mut *mut c_void) -> HRESULT;
    }

    /// Indexes in the vtable (0..=2 are `IUnknown`).
    const RELEASE: usize = 2;
    const INITIALIZE_FOR_BACKUP: usize = 3 + 2;
    const SET_BACKUP_STATE: usize = 3 + 3;
    const PREPARE_FOR_BACKUP: usize = 3 + 11;
    const SET_CONTEXT: usize = 3 + 32;
    const START_SNAPSHOT_SET: usize = 3 + 33;
    const ADD_TO_SNAPSHOT_SET: usize = 3 + 34;
    const DO_SNAPSHOT_SET: usize = 3 + 35;
    const GET_SNAPSHOT_PROPERTIES: usize = 3 + 39;

    const E_ACCESSDENIED: i32 = 0x8007_0005_u32.cast_signed();

    type InitFn = unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT;
    type StateFn = unsafe extern "system" fn(*mut c_void, bool, bool, i32, bool) -> HRESULT;
    type AsyncFn = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT;
    type ContextFn = unsafe extern "system" fn(*mut c_void, i32) -> HRESULT;
    type StartFn = unsafe extern "system" fn(*mut c_void, *mut GUID) -> HRESULT;
    type AddFn = unsafe extern "system" fn(*mut c_void, *const u16, GUID, *mut GUID) -> HRESULT;
    type PropsFn = unsafe extern "system" fn(*mut c_void, GUID, *mut VSS_SNAPSHOT_PROP) -> HRESULT;
    type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;

    /// The components object; releasing it deletes the non-persistent snapshot.
    #[derive(Debug)]
    pub(super) struct Snapshot(*mut c_void);

    // SAFETY: an MTA COM object may be released from any MTA thread.
    unsafe impl Send for Snapshot {}
    // SAFETY: no method is called through a shared reference.
    unsafe impl Sync for Snapshot {}

    impl Drop for Snapshot {
        fn drop(&mut self) {
            // SAFETY: COM is initialised (MTA) for this thread; Release once.
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let release: ReleaseFn = std::mem::transmute(slot(self.0, RELEASE));
                release(self.0);
            }
        }
    }

    /// The function pointer at `index` of the vtable of `this`.
    ///
    /// # Safety
    /// `this` must be a live `IVssBackupComponents`.
    unsafe fn slot(this: *mut c_void, index: usize) -> *const c_void {
        // SAFETY: a COM object starts with a pointer to its vtable of function pointers.
        unsafe { *(*(this as *mut *const *const c_void)).add(index) }
    }

    fn check(hr: HRESULT, what: &str) -> Result<(), VssError> {
        if hr.is_ok() {
            Ok(())
        } else if hr.0 == E_ACCESSDENIED {
            Err(VssError::NotAdmin)
        } else {
            Err(VssError::Failed(format!("{what}: {:#x}", hr.0)))
        }
    }

    /// Waits for an `IVssAsync` answer.
    ///
    /// # Safety
    /// `raw` must be an owned `IVssAsync` pointer (or null).
    unsafe fn wait(raw: *mut c_void, what: &str) -> Result<(), VssError> {
        if raw.is_null() {
            return Ok(());
        }
        // SAFETY: takes ownership of the returned interface.
        let job = unsafe { IVssAsync::from_raw(raw) };
        // SAFETY: valid interface.
        unsafe { job.Wait(u32::MAX) }.map_err(|e| VssError::Failed(format!("{what}: {e}")))?;
        let mut status = HRESULT(0);
        // SAFETY: valid out pointer.
        unsafe { job.QueryStatus(&mut status, std::ptr::null_mut()) }
            .map_err(|e| VssError::Failed(format!("{what}: {e}")))?;
        check(status, what)
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    impl Snapshot {
        pub(super) fn take(volume: &str) -> Result<(Self, String), VssError> {
            // SAFETY: every call below follows the documented VSS sequence for a backup
            // without writers; pointers are valid for each call and the components object
            // is owned by `Snapshot` (released on drop).
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let mut this: *mut c_void = std::ptr::null_mut();
                check(CreateVssBackupComponentsInternal(&mut this), "create")?;
                let snapshot = Self(this);
                let init: InitFn = std::mem::transmute(slot(this, INITIALIZE_FOR_BACKUP));
                check(init(this, std::ptr::null()), "InitializeForBackup")?;
                let context: ContextFn = std::mem::transmute(slot(this, SET_CONTEXT));
                check(context(this, VSS_CTX_FILE_SHARE_BACKUP.0), "SetContext")?;
                let state: StateFn = std::mem::transmute(slot(this, SET_BACKUP_STATE));
                check(
                    state(this, false, false, VSS_BT_COPY.0, false),
                    "SetBackupState",
                )?;
                let start: StartFn = std::mem::transmute(slot(this, START_SNAPSHOT_SET));
                let mut set = GUID::zeroed();
                check(start(this, &mut set), "StartSnapshotSet")?;
                let add: AddFn = std::mem::transmute(slot(this, ADD_TO_SNAPSHOT_SET));
                let name = wide(volume);
                let mut id = GUID::zeroed();
                check(
                    add(this, name.as_ptr(), GUID::zeroed(), &mut id),
                    "AddToSnapshotSet",
                )?;
                let prepare: AsyncFn = std::mem::transmute(slot(this, PREPARE_FOR_BACKUP));
                let mut job = std::ptr::null_mut();
                if prepare(this, &mut job).is_ok() {
                    wait(job, "PrepareForBackup")?;
                }
                let run: AsyncFn = std::mem::transmute(slot(this, DO_SNAPSHOT_SET));
                let mut job = std::ptr::null_mut();
                check(run(this, &mut job), "DoSnapshotSet")?;
                wait(job, "DoSnapshotSet")?;
                let props: PropsFn = std::mem::transmute(slot(this, GET_SNAPSHOT_PROPERTIES));
                let mut prop = VSS_SNAPSHOT_PROP::default();
                check(props(this, id, &mut prop), "GetSnapshotProperties")?;
                let device = if prop.m_pwszSnapshotDeviceObject.is_null() {
                    String::new()
                } else {
                    let mut len = 0;
                    while *prop.m_pwszSnapshotDeviceObject.add(len) != 0 {
                        len += 1;
                    }
                    String::from_utf16_lossy(std::slice::from_raw_parts(
                        prop.m_pwszSnapshotDeviceObject,
                        len,
                    ))
                };
                for field in [
                    prop.m_pwszSnapshotDeviceObject,
                    prop.m_pwszOriginalVolumeName,
                    prop.m_pwszOriginatingMachine,
                    prop.m_pwszServiceMachine,
                    prop.m_pwszExposedName,
                    prop.m_pwszExposedPath,
                ] {
                    if !field.is_null() {
                        CoTaskMemFree(Some(field as *const c_void));
                    }
                }
                if device.is_empty() {
                    return Err(VssError::Failed("no snapshot device".to_owned()));
                }
                Ok((snapshot, device))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_roots() {
        assert_eq!(volume_root(r"C:\Users\ana").as_deref(), Some(r"C:\"));
        assert_eq!(volume_root("/d:/data").as_deref(), Some(r"D:\"));
        assert_eq!(volume_root(r"\\?\E:\x").as_deref(), Some(r"E:\"));
        assert_eq!(volume_root("C:").as_deref(), Some(r"C:\"));
        assert_eq!(volume_root(r"\\nas\share\x"), None);
        assert_eq!(volume_root("/Users/ana"), None);
        assert_eq!(volume_root("CC:/x"), None);
    }

    #[test]
    fn paths_inside_the_snapshot() {
        let device = r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy3";
        assert_eq!(
            in_snapshot(device, r"C:\", "/C:/Users/ana/doc.docx").as_deref(),
            Some(r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy3\Users\ana\doc.docx")
        );
        assert_eq!(
            in_snapshot(device, r"C:\", r"C:\").as_deref(),
            Some(r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy3\")
        );
        assert_eq!(in_snapshot(device, r"C:\", r"D:\x"), None, "another volume");
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn elsewhere_there_is_no_vss() {
        assert!(matches!(
            VolumeSnapshot::take(r"C:\"),
            Err(VssError::Unsupported(_))
        ));
    }
}
