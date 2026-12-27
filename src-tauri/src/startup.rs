use std::path::Path;
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE},
};
const KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALUE: &str = "TailProbe";
const LEGACY_VALUES: &[&str] = &["TailDeskTauri2", "TailDesk"];

pub fn enabled() -> bool {
    enabled_in(&RegKey::predef(HKEY_CURRENT_USER), KEY)
}

pub(crate) fn enabled_in(root: &RegKey, subkey: &str) -> bool {
    root.open_subkey_with_flags(subkey, KEY_READ)
        .ok()
        .and_then(|key| key.get_value::<String, _>(VALUE).ok())
        .is_some()
}

fn delete_if_exists(key: &RegKey, name: &str) -> Result<(), String> {
    match key.delete_value(name) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("无法移除本应用的开机启动项。".into()),
    }
}

pub(crate) fn set_in(
    root: &RegKey,
    subkey: &str,
    enabled: bool,
    confirmed: bool,
    exe: &Path,
) -> Result<(), String> {
    if !confirmed {
        return Err("必须由你在设置中明确确认开机启动变更。".into());
    }
    let (key, _) = root
        .create_subkey_with_flags(subkey, KEY_WRITE)
        .map_err(|_| "无法修改本应用的当前用户开机启动项。")?;
    if enabled {
        key.set_value(VALUE, &format!("\"{}\" --background", exe.display()))
            .map_err(|_| "无法保存开机启动项。")?;
        for legacy in LEGACY_VALUES {
            let _ = delete_if_exists(&key, legacy);
        }
        Ok(())
    } else {
        delete_if_exists(&key, VALUE)?;
        for legacy in LEGACY_VALUES {
            let _ = delete_if_exists(&key, legacy);
        }
        Ok(())
    }
}

pub fn set(enabled: bool, confirmed: bool, exe: &Path) -> Result<(), String> {
    set_in(&RegKey::predef(HKEY_CURRENT_USER), KEY, enabled, confirmed, exe)
}
