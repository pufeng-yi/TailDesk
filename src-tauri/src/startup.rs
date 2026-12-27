use std::path::Path;
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE},
};
const KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALUE: &str = "TailDeskTauri2";
pub fn enabled() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(KEY, KEY_READ)
        .ok()
        .and_then(|key| key.get_value::<String, _>(VALUE).ok())
        .is_some()
}
pub fn set(enabled: bool, confirmed: bool, exe: &Path) -> Result<(), String> {
    if !confirmed {
        return Err("必须由你在设置中明确确认开机启动变更。".into());
    }
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey_with_flags(KEY, KEY_WRITE)
        .map_err(|_| "无法修改本应用的当前用户开机启动项。")?;
    if enabled {
        key.set_value(VALUE, &format!("\"{}\" --background", exe.display()))
            .map_err(|_| "无法保存开机启动项。".into())
    } else {
        match key.delete_value(VALUE) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err("无法移除本应用的开机启动项。".into()),
        }
    }
}
