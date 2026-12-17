//! The Windows file and folder pickers (`IFileOpenDialog`).

use crate::call;
use crate::win::com::{Com, Guid, check, create};
use crate::win::wide;
use std::ffi::c_void;
use std::path::PathBuf;

const CLSID_FILE_OPEN_DIALOG: Guid = Guid::parse("dc1c5a9c-e88a-4dde-a5a1-60f82a20aef7");
const IID_FILE_OPEN_DIALOG: Guid = Guid::parse("d57c7288-d4ad-4768-be02-9d969532d960");
const FOS_PICKFOLDERS: u32 = 0x20;
const FOS_FORCEFILESYSTEM: u32 = 0x40;
const FOS_PATHMUSTEXIST: u32 = 0x800;
const FOS_FILEMUSTEXIST: u32 = 0x1000;
const SIGDN_FILESYSPATH: u32 = 0x8005_8000;

/// What the picker chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickKind {
    Folder,
    Picture,
    /// A `.mcworld` (or `.zip`) world file.
    World,
    /// A `.mcpack`, `.mcaddon` or `.zip` pack file.
    Pack,
    /// A `.ocmodpack` file.
    Modpack,
}

impl PickKind {
    fn options(self) -> u32 {
        match self {
            PickKind::Folder => FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST,
            PickKind::Picture | PickKind::World | PickKind::Pack | PickKind::Modpack => FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_FILEMUSTEXIST,
        }
    }

    fn filter(self) -> Option<(&'static str, &'static str)> {
        match self {
            PickKind::Folder => None,
            PickKind::Picture => Some(("Pictures", "*.jpg;*.jpeg;*.png;*.bmp;*.gif")),
            PickKind::World => Some(("Minecraft worlds", "*.mcworld;*.zip")),
            PickKind::Pack => Some(("Minecraft mods, packs and worlds", "*.mcpack;*.mcaddon;*.mcworld;*.mctemplate;*.zip")),
            PickKind::Modpack => Some(("Modpacks", "*.ocmodpack")),
        }
    }
}

#[repr(C)]
struct FilterSpec {
    name: *const u16,
    spec: *const u16,
}

/// Shows the picker over `owner` (a window handle) and waits. `None` when the person cancels or
/// the picker cannot open. It runs its own message loop, so call it on a thread of its own.
pub fn pick(owner: isize, kind: PickKind, title: &str) -> Option<PathBuf> {
    let _com = crate::win::com::init();
    let dialog = create(&CLSID_FILE_OPEN_DIALOG, &IID_FILE_OPEN_DIALOG).ok()?;
    let mut options = 0u32;
    // SAFETY: IFileDialog::GetOptions (10) and SetOptions (9).
    unsafe {
        check(call!(dialog, 10, fn(*mut u32) -> i32, &mut options), "GetOptions").ok()?;
        check(call!(dialog, 9, fn(u32) -> i32, options | kind.options()), "SetOptions").ok()?;
    }
    let title = wide(title);
    // SAFETY: IFileDialog::SetTitle, slot 17; the text lives through the call.
    unsafe { call!(dialog, 17, fn(*const u16) -> i32, title.as_ptr()) };
    if let Some((name, spec)) = kind.filter() {
        let (name, spec) = (wide(name), wide(spec));
        let filter = FilterSpec { name: name.as_ptr(), spec: spec.as_ptr() };
        // SAFETY: IFileDialog::SetFileTypes, slot 4; one filter whose strings live through the call.
        unsafe { call!(dialog, 4, fn(u32, *const FilterSpec) -> i32, 1, &filter) };
    }
    // SAFETY: IModalWindow::Show, slot 3. A cancel comes back as a failed HRESULT.
    let shown = unsafe { call!(dialog, 3, fn(isize) -> i32, owner) };
    if shown < 0 {
        return None;
    }
    let mut raw = std::ptr::null_mut();
    // SAFETY: IFileDialog::GetResult, slot 20.
    check(unsafe { call!(dialog, 20, fn(*mut *mut c_void) -> i32, &mut raw) }, "GetResult").ok()?;
    // SAFETY: the item came back owned from the successful call.
    let item = unsafe { Com::from_raw(raw) }?;
    let mut name: *mut u16 = std::ptr::null_mut();
    // SAFETY: IShellItem::GetDisplayName, slot 5; the name is freed with CoTaskMemFree below.
    check(unsafe { call!(item, 5, fn(u32, *mut *mut u16) -> i32, SIGDN_FILESYSPATH, &mut name) }, "GetDisplayName").ok()?;
    if name.is_null() {
        return None;
    }
    // SAFETY: a NUL-ended UTF-16 string from the shell; read up to its end, then freed once.
    let path = unsafe {
        let length = (0..).take_while(|i| *name.add(*i) != 0).count();
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(name, length));
        CoTaskMemFree(name.cast());
        text
    };
    Some(PathBuf::from(path))
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoTaskMemFree(memory: *mut c_void);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_kinds_build() {
        assert_eq!(PickKind::Folder.options() & (FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM), FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM);
        assert_eq!(PickKind::Folder.filter(), None);
        assert_eq!(PickKind::Picture.options() & FOS_PICKFOLDERS, 0);
        assert_eq!(PickKind::Picture.filter(), Some(("Pictures", "*.jpg;*.jpeg;*.png;*.bmp;*.gif")));
    }
}
