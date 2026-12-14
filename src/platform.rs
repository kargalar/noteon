#[cfg(target_os = "android")]
pub mod android;
pub(crate) mod ime;
#[cfg(windows)]
pub mod login_startup;
pub(crate) mod touch;

#[cfg(target_os = "android")]
pub use android::FileDialog;
#[cfg(not(target_os = "android"))]
pub use rfd::FileDialog;

pub fn finish_import(path: &std::path::Path) {
    #[cfg(target_os = "android")]
    android::finish_import(path);
    #[cfg(not(target_os = "android"))]
    let _ = path;
}

pub fn finish_export(path: &std::path::Path) -> crate::error::Result<()> {
    #[cfg(target_os = "android")]
    android::finish_export(path)?;
    #[cfg(not(target_os = "android"))]
    let _ = path;
    Ok(())
}
