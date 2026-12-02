use crate::identity::{APP_NAME, IS_RELEASE};
use std::{
    ffi::{OsStr, OsString},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Storage::EnhancedStorage::PKEY_AppUserModel_ID,
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize, IPersistFile,
                StructuredStorage::{PROPVARIANT, PVCHF_DEFAULT, PropVariantChangeType},
            },
            Variant::VT_LPWSTR,
        },
        UI::Shell::{
            FOLDERID_Programs, IShellLinkW, KF_FLAG_CREATE, PropertiesSystem::IPropertyStore,
            SHGetKnownFolderPath, SetCurrentProcessExplicitAppUserModelID, ShellLink,
        },
    },
    core::{Interface, PCWSTR},
};

const SHELL_APP_ID: &str = if IS_RELEASE {
    "Mag7ster.Gramwave"
} else {
    "Mag7ster.Gramwave.Dev"
};

pub(crate) fn register() -> Result<(), Box<dyn std::error::Error>> {
    let exe = std::env::current_exe()?;
    let _apartment = ComApartment::enter()?;
    // SAFETY: the shell returns a NUL-terminated path allocated by CoTaskMemAlloc.
    let programs = unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_Programs, KF_FLAG_CREATE, None)?;
        let programs = PathBuf::from(OsString::from_wide(path.as_wide()));
        CoTaskMemFree(Some(path.0.cast()));
        programs
    };
    let folder = programs.join(APP_NAME);
    std::fs::create_dir_all(&folder)?;
    let link_name = format!("{APP_NAME}.lnk");
    // Write the replacement first so an interrupted update leaves the previous shortcut intact.
    let temp = tempfile::tempdir_in(&folder)?;
    let shortcut = temp.path().join(&link_name);
    save_shortcut(&shortcut, &exe)?;
    std::fs::rename(shortcut, folder.join(link_name))?;
    let app_id = wide(OsStr::new(SHELL_APP_ID));
    // SAFETY: app_id is NUL-terminated and lives for the duration of the call.
    unsafe { SetCurrentProcessExplicitAppUserModelID(PCWSTR(app_id.as_ptr()))? };
    Ok(())
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

struct ComApartment;

impl ComApartment {
    fn enter() -> windows::core::Result<Self> {
        // SAFETY: this initializes COM for the current thread only.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        Ok(Self)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        // SAFETY: this balances the successful call to CoInitializeEx on this thread.
        unsafe { CoUninitialize() };
    }
}

fn save_shortcut(path: &Path, exe: &Path) -> windows::core::Result<()> {
    let path = wide(path.as_os_str());
    let exe = wide(exe.as_os_str());
    // SAFETY: the caller initialized COM. Both paths are NUL-terminated and outlive the calls.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(PCWSTR(exe.as_ptr()))?;
        let properties: IPropertyStore = link.cast()?;
        let mut id = PROPVARIANT::default();
        PropVariantChangeType(&mut id, &SHELL_APP_ID.into(), PVCHF_DEFAULT, VT_LPWSTR)?;
        properties.SetValue(&PKEY_AppUserModel_ID, &id)?;
        properties.Commit()?;
        link.cast::<IPersistFile>()?
            .Save(PCWSTR(path.as_ptr()), true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::{Win32::System::Com::STGM_READ, core::BSTR};

    #[test]
    fn media_shortcut_persists_the_shell_app_id() {
        let _apartment = ComApartment::enter().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let shortcut = temp.path().join("Gramwave.lnk");
        save_shortcut(&shortcut, &std::env::current_exe().unwrap()).unwrap();

        let path = wide(shortcut.as_os_str());
        // SAFETY: COM is initialized and path is NUL-terminated.
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.cast::<IPersistFile>()
                .unwrap()
                .Load(PCWSTR(path.as_ptr()), STGM_READ)
                .unwrap();
            let properties: IPropertyStore = link.cast().unwrap();
            let id = properties.GetValue(&PKEY_AppUserModel_ID).unwrap();
            assert_eq!(id.vt(), VT_LPWSTR);
            assert_eq!(BSTR::try_from(&id).unwrap().to_string(), SHELL_APP_ID);
        }
    }
}
