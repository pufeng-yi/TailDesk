use crate::{
    clients::{Clients, migrate_legacy},
    model::{Configuration, TransferConfiguration, now_ms},
};
use serde::Serialize;
use std::{
    fs::{self, File},
    io::{self, ErrorKind, Read, Write},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use windows_sys::Win32::Storage::FileSystem::MoveFileW;

const MAX_BYTES: usize = 1024 * 1024;
const LEGACY_FILE: &str = "TailDesk.settings.json";

pub struct Store {
    pub path: PathBuf,
    read_only: bool,
}

pub struct Loaded {
    pub config: Configuration,
    pub store: Store,
    pub notice: String,
}

impl Loaded {
    fn new(path: PathBuf, config: Configuration, notice: &str) -> Self {
        Self {
            config,
            store: Store {
                path,
                read_only: false,
            },
            notice: notice.into(),
        }
    }
}

impl Store {
    pub fn load(directory: &Path, legacy: Option<&Path>) -> Loaded {
        let primary = directory.join("settings.json");
        let primary_missing = match read_configuration(&primary) {
            Ok(config) => return Loaded::new(primary, config, ""),
            Err(error) => error.kind() == ErrorKind::NotFound,
        };

        // 恢复文件也可能损坏。逐个保留原件，重启时按相同顺序找到上次写出的恢复配置。
        let mut path = directory.join("settings.recovered.json");
        let mut index = 0_u64;
        loop {
            match read_configuration(&path) {
                Ok(config) => return Loaded::new(path, config, "已读取恢复配置，保留原配置文件。"),
                Err(error) if error.kind() == ErrorKind::InvalidData => {
                    index += 1;
                    path = directory.join(format!("settings.recovered.{index}.json"));
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    if primary_missing && index == 0 {
                        break;
                    }
                    return Loaded::new(
                        path,
                        Configuration::default(),
                        "原配置不可用，已保留原件。后续更改将另存到恢复文件。",
                    );
                }
                Err(_) => {
                    let mut loaded = Loaded::new(
                        path,
                        Configuration::default(),
                        "恢复文件暂不可读，已暂停写入。请检查目录权限后重启。",
                    );
                    loaded.store.read_only = true;
                    return loaded;
                }
            }
        }

        let mut config = Configuration::default();
        let mut notice = "";
        if let Some(legacy) = legacy
            && let Ok(bytes) = read_limited(legacy)
            && let Ok(old) = serde_json::from_slice::<Clients>(&bytes)
        {
            config.clients.tailscale = old.tailscale.and_then(|c| migrate_legacy(c, "tailscale"));
            config.clients.rustdesk = old.rustdesk.and_then(|c| migrate_legacy(c, "rustdesk"));
            if config.clients.tailscale.is_some() || config.clients.rustdesk.is_some() {
                notice = "已只读迁移旧版客户端记录。未通过签名或指纹复核的路径须重新确认。";
            }
        }
        Loaded::new(primary, config, notice)
    }

    pub fn save(&self, config: &Configuration) -> Result<(), String> {
        if self.read_only {
            return Err("恢复文件暂不可读，已暂停写入。".into());
        }
        config.validate()?;
        let json = serialize_limited(config)?;
        let parent = self.path.parent().ok_or("配置目录无效。")?;
        let temp = write_temp(parent, json.as_bytes())?;
        fs::rename(&temp, &self.path).map_err(|_| "无法替换配置文件，原配置保持有效。".into())
    }

    pub fn export(&self, config: &Configuration) -> Result<(String, String), String> {
        config.validate()?;
        let data = serialize_limited(&TransferConfiguration::from(config))?;
        let directory = self.path.parent().ok_or("配置目录无效。")?.join("exports");
        let temp = write_temp(&directory, data.as_bytes())?;
        let stamp = now_ms();
        let mut path = directory.join(format!("TailProbe-preferences-{stamp}.json"));
        let mut index = 0_u64;
        loop {
            match move_new(&temp, &path) {
                Ok(()) => return Ok((path.to_string_lossy().into_owned(), data)),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    index += 1;
                    path = directory.join(format!("TailProbe-preferences-{stamp}-{index}.json"));
                }
                Err(_) => return Err("无法导出偏好，已有导出文件保持不变。".into()),
            }
        }
    }
}

pub fn import_preferences(text: &str) -> Result<TransferConfiguration, String> {
    if text.len() > MAX_BYTES {
        return Err("导入内容超过 1 MiB。".into());
    }
    let value: TransferConfiguration = serde_json::from_str(text)
        .map_err(|_| "配置格式无效。仅接受导出的偏好和设备配置，不接受凭证、客户端路径、指纹或开机启动授权。")?;
    value.validate()?;
    serialize_limited(&value)?;
    Ok(value)
}

fn serialize_limited(value: &impl Serialize) -> Result<String, String> {
    let data = serde_json::to_string_pretty(value).map_err(|_| "无法序列化配置。")?;
    if data.len() > MAX_BYTES {
        return Err("序列化后的配置超过 1 MiB，未写入文件。".into());
    }
    Ok(data)
}

fn read_limited(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES {
        return Err(io::Error::new(ErrorKind::InvalidData, "配置文件过大。"));
    }
    Ok(bytes)
}

fn read_configuration(path: &Path) -> io::Result<Configuration> {
    let config: Configuration = serde_json::from_slice(&read_limited(path)?)
        .map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?;
    config
        .validate()
        .map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?;
    Ok(config)
}

fn write_temp(parent: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    fs::create_dir_all(parent).map_err(|_| "程序目录不可写，请把便携版放入可写文件夹。")?;
    let pid = std::process::id();
    let stamp = now_ms();
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let temp = parent.join(format!(".write-{pid}-{stamp}-{n}.tmp"));
        let mut file = match File::create_new(&temp) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(_) => return Err("无法创建配置临时文件。".into()),
        };
        file.write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(|_| "无法将临时文件完整写入磁盘，原配置保持有效。")?;
        return Ok(temp);
    }
}

// 与配置替换不同，导出必须在目标已存在时由系统直接拒绝覆盖。
fn move_new(source: &Path, destination: &Path) -> io::Result<()> {
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let source = wide(source);
    let destination = wide(destination);
    // 两个缓冲区均以 NUL 结尾，并在调用完成前保持有效。
    if unsafe { MoveFileW(source.as_ptr(), destination.as_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn legacy_candidate(exe_dir: &Path) -> Option<PathBuf> {
    if !exe_dir.is_absolute() {
        return None;
    }
    let regular = |path: &Path| fs::symlink_metadata(path).is_ok_and(|m| m.is_file());
    let adjacent = exe_dir.join(LEGACY_FILE);
    if regular(&adjacent) {
        return Some(adjacent);
    }
    // 只兼容 TailProbe/TailDesk/{tauri-2/}releases/<当前版本>，不遍历上级目录。
    let releases = exe_dir.parent()?;
    if exe_dir.file_name()? != env!("CARGO_PKG_VERSION")
        || !releases.file_name()?.eq_ignore_ascii_case("releases")
    {
        return None;
    }
    let mut project = releases.parent()?;
    if project.file_name()?.eq_ignore_ascii_case("tauri-2") {
        project = project.parent()?;
    }
    let project_name = project.file_name()?;
    if !project_name.eq_ignore_ascii_case("TailProbe")
        && !project_name.eq_ignore_ascii_case("TailDesk")
    {
        return None;
    }
    let path = project.join("dist").join(LEGACY_FILE);
    regular(&path).then_some(path)
}
