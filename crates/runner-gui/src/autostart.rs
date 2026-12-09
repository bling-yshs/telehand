//! Starting at logon, through the current user's Run key.

use anyhow::{Context, bail};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "TelehandRunnerGui";

/// The command started at logon: this exe, in the tray.
fn command() -> anyhow::Result<String> {
    let exe = std::env::current_exe().context("cannot locate this program")?;
    Ok(format!("\"{}\" --minimized", exe.display()))
}

/// The command in the Run key, if there is one.
fn get() -> Option<String> {
    let (key, value) = (crate::wide(RUN_KEY), crate::wide(VALUE));
    let mut size = 0u32;
    // SAFETY: null-terminated names; the first call only reads the size.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let mut data = vec![0u16; size as usize / 2 + 1];
    let mut size = (data.len() * 2) as u32;
    // SAFETY: `data` holds `size` bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            data.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let len = data.iter().position(|&c| c == 0).unwrap_or(data.len());
    Some(String::from_utf16_lossy(&data[..len]))
}

pub fn is_enabled() -> bool {
    get().is_some()
}

pub fn set(enabled: bool) -> anyhow::Result<()> {
    let (key, value) = (crate::wide(RUN_KEY), crate::wide(VALUE));
    if enabled {
        let data = crate::wide(&command()?);
        // SAFETY: null-terminated names; `data` holds the given byte count.
        let status = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                value.as_ptr(),
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        };
        if status != ERROR_SUCCESS {
            bail!("写入注册表失败（错误码 {status}）");
        }
    } else {
        // SAFETY: null-terminated names.
        let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) };
        if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
            bail!("删除注册表项失败（错误码 {status}）");
        }
    }
    Ok(())
}

/// Points an enabled autostart at this exe, in case it was moved.
pub fn refresh() {
    if let (Some(current), Ok(command)) = (get(), command())
        && current != command
        && let Err(e) = set(true)
    {
        tracing::warn!("cannot update the autostart entry: {e:#}");
    }
}
