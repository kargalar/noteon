#![allow(unsafe_code)]

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Startup, IShellLinkW, KF_FLAG_CREATE, SHGetKnownFolderPath, SLGP_RAWPATH, ShellLink,
};
use windows::core::{Interface, PCWSTR, w};

pub const FLAG: &str = "--background-sync";
const ARGUMENT: PCWSTR = w!("--background-sync");
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

struct Apartment;

impl Apartment {
    fn enter() -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain([0]).collect()
}

fn trim(value: &[u16]) -> &[u16] {
    &value[..value
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(value.len())]
}

fn shortcut() -> Result<PathBuf> {
    unsafe {
        let directory = SHGetKnownFolderPath(&FOLDERID_Startup, KF_FLAG_CREATE, None)?;
        let path = PathBuf::from(OsString::from_wide(directory.as_wide()));
        CoTaskMemFree(Some(directory.0.cast()));
        Ok(path.join("Noteon.lnk"))
    }
}

pub fn enabled() -> Result<bool> {
    let shortcut = shortcut()?;
    if !shortcut.try_exists()? {
        return Ok(false);
    }
    let _apartment = Apartment::enter()?;
    let (link, file) = shell_link()?;
    let shortcut = wide(shortcut.as_os_str());
    let mut target = vec![0; 32768];
    let mut arguments = [0; 128];
    unsafe {
        file.Load(PCWSTR(shortcut.as_ptr()), STGM_READ)?;
        link.GetPath(&mut target, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)?;
        link.GetArguments(&mut arguments)?;
    }
    let target = PathBuf::from(OsString::from_wide(trim(&target)));
    let executable = std::env::current_exe()?;
    Ok(
        target.to_string_lossy().to_lowercase() == executable.to_string_lossy().to_lowercase()
            && String::from_utf16_lossy(trim(&arguments)) == FLAG,
    )
}

pub fn set_enabled(enabled: bool) -> Result<()> {
    let shortcut = shortcut()?;
    if !enabled {
        return match std::fs::remove_file(shortcut) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        };
    }
    let executable = std::env::current_exe()?;
    create_shortcut(&shortcut, &executable)
}

fn shell_link() -> Result<(IShellLinkW, IPersistFile)> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let file = link.cast()?;
        Ok((link, file))
    }
}

fn create_shortcut(shortcut: &Path, executable: &Path) -> Result<()> {
    let directory = executable
        .parent()
        .ok_or(crate::error::Error::DataDirectory)?;
    let _apartment = Apartment::enter()?;
    let (link, file) = shell_link()?;
    let shortcut = wide(shortcut.as_os_str());
    let directory = wide(directory.as_os_str());
    let executable = wide(executable.as_os_str());
    unsafe {
        link.SetPath(PCWSTR(executable.as_ptr()))?;
        link.SetWorkingDirectory(PCWSTR(directory.as_ptr()))?;
        link.SetArguments(ARGUMENT)?;
        file.Save(PCWSTR(shortcut.as_ptr()), true)?;
    }
    Ok(())
}
