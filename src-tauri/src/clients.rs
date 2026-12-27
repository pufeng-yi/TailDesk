// 签名发现、文件指纹锁与隐藏子进程，运行参数由 Rust 固定约束。
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::os::windows::{
    fs::OpenOptionsExt,
    io::{AsRawHandle, FromRawHandle, OwnedHandle},
    process::CommandExt,
};
use std::{
    fs::{File, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
pub const NO_WINDOW: u32 = 0x08000000;
pub const PENDING_TRUST: &str = "旧版路径：需重新确认来源";

fn ensure_local_path(path: &Path) -> Result<(), String> {
    let text = path.to_string_lossy();
    let path = text.strip_prefix("\\\\?\\").unwrap_or(&text);
    let bytes = path.as_bytes();
    if bytes.len() < 3
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || ![b'/', b'\\'].contains(&bytes[2])
    {
        return Err("请选择带盘符的本机绝对路径，不接受相对路径、UNC 或网络路径。".into());
    }
    let root: Vec<u16> = format!("{}:\\", bytes[0] as char)
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let drive = unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) };
    use windows_sys::Win32::System::WindowsProgramming::{
        DRIVE_NO_ROOT_DIR, DRIVE_REMOTE, DRIVE_UNKNOWN,
    };
    if [DRIVE_REMOTE, DRIVE_NO_ROOT_DIR, DRIVE_UNKNOWN].contains(&drive) {
        return Err("客户端必须位于可用的本机驱动器，不能从网络驱动器执行。".into());
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Client {
    pub path: PathBuf,
    pub sha256: String,
    pub trust: String,
}
#[derive(Clone, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Clients {
    pub tailscale: Option<Client>,
    pub rustdesk: Option<Client>,
}

pub fn home() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}
fn hash(file: &mut File) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn locked_exe(path: &Path) -> Result<File, String> {
    ensure_local_path(path)?;
    if !path.is_absolute()
        || path
            .extension()
            .is_none_or(|e| !e.eq_ignore_ascii_case("exe"))
    {
        return Err("请选择完整的本机 EXE 路径。".into());
    }
    // 在校验和启动期间禁止其他进程改写或替换文件。
    OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(path)
        .map_err(|_| "客户端文件不可读、正在更新或已被移走，请重新选择。".into())
}

pub fn trust_selected(path: PathBuf) -> Result<Client, String> {
    ensure_local_path(&path)?;
    let path = std::fs::canonicalize(path).map_err(|_| "客户端路径不存在。")?;
    let mut file = locked_exe(&path)?;
    let sha256 = hash(&mut file).map_err(|_| "无法读取客户端文件。")?;
    Ok(Client {
        path,
        sha256,
        trust: "用户明确选择并信任".into(),
    })
}

impl Client {
    pub fn guard(&self) -> Result<File, String> {
        if self.trust == PENDING_TRUST {
            return Err("旧版客户端仅保留路径；请在设置中明确重新确认来源。".into());
        }
        self.file_guard()
    }
    fn file_guard(&self) -> Result<File, String> {
        let mut file = locked_exe(&self.path)?;
        if hash(&mut file).map_err(|_| "无法校验客户端。")? != self.sha256 {
            return Err(
                "客户端文件已更新或改变，已阻止执行。请在客户端设置中重新选择并确认信任。".into(),
            );
        }
        Ok(file)
    }
}

// 每次查询独占一个不可继承的匿名作业。最后一个句柄关闭时一并终止仍在运行的后代。
fn query_job() -> Result<OwnedHandle, String> {
    use windows_sys::Win32::System::JobObjects::{
        CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if raw.is_null() {
        return Err("无法创建状态查询作业，已阻止启动。".into());
    }
    let job = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // limits 的指针及长度与 JobObjectExtendedLimitInformation 对应，仅在调用期间借用。
    let configured = unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&limits).cast(),
            size_of_val(&limits) as u32,
        )
    };
    if configured == 0 {
        return Err("无法设置状态查询作业的退出清理策略，已阻止启动。".into());
    }
    Ok(job)
}

// 先挂起再绑定，避免在作业生效前派生子进程。稳定版 Child 只公开进程句柄，
// 仅恢复本次创建的子进程的唯一初始线程，无法确认归属时拒绝执行。
fn start_query(
    job: &OwnedHandle,
    child: &std::process::Child,
    stop: &AtomicBool,
) -> Result<(), String> {
    use windows_sys::Win32::{
        Foundation::{ERROR_NO_MORE_FILES, GetLastError, INVALID_HANDLE_VALUE},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First,
                Thread32Next,
            },
            JobObjects::AssignProcessToJobObject,
            Threading::{
                GetProcessIdOfThread, OpenThread, ResumeThread, THREAD_QUERY_LIMITED_INFORMATION,
                THREAD_SUSPEND_RESUME,
            },
        },
    };
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
        return Err("无法隔离状态查询进程，已阻止执行。".into());
    }
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err("无法定位状态查询进程的初始线程。".into());
    }
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let mut id = None;
    let mut present = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) };
    while present != 0 {
        if entry.th32OwnerProcessID == child.id() && id.replace(entry.th32ThreadID).is_some() {
            return Err("状态查询进程的初始线程不唯一，已阻止执行。".into());
        }
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        present = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) };
    }
    if unsafe { GetLastError() } != ERROR_NO_MORE_FILES {
        return Err("无法完整确认状态查询线程，已阻止执行。".into());
    }
    let id = id.ok_or("状态查询进程缺少初始线程。")?;
    let raw = unsafe {
        OpenThread(
            THREAD_SUSPEND_RESUME | THREAD_QUERY_LIMITED_INFORMATION,
            0,
            id,
        )
    };
    if raw.is_null() {
        return Err("无法打开状态查询进程的初始线程。".into());
    }
    let thread = unsafe { OwnedHandle::from_raw_handle(raw) };
    if stop.load(Ordering::SeqCst) {
        return Err("操作已取消。".into());
    }
    if unsafe { GetProcessIdOfThread(thread.as_raw_handle()) } != child.id()
        || unsafe { ResumeThread(thread.as_raw_handle()) } != 1
    {
        return Err("无法安全启动状态查询线程。".into());
    }
    Ok(())
}

fn finish_reader(reader: thread::JoinHandle<Vec<u8>>, cancel: bool) -> Result<Vec<u8>, String> {
    let until = Instant::now() + Duration::from_millis(if cancel { 0 } else { 200 });
    while !reader.is_finished() && Instant::now() < until {
        thread::sleep(Duration::from_millis(5));
    }
    let inherited_pipe = !reader.is_finished();
    if inherited_pipe {
        unsafe {
            windows_sys::Win32::System::IO::CancelSynchronousIo(reader.as_raw_handle() as _);
        }
        let deadline = Instant::now() + Duration::from_millis(300);
        while !reader.is_finished() && Instant::now() < deadline {
            unsafe {
                windows_sys::Win32::System::IO::CancelSynchronousIo(reader.as_raw_handle() as _);
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
    if !reader.is_finished() {
        return Err("客户端输出管道未及时关闭，已停止等待。".into());
    }
    let bytes = reader.join().map_err(|_| "读取客户端输出失败。")?;
    if inherited_pipe && !cancel {
        return Err("客户端退出后输出管道仍被占用，已取消读取。".into());
    }
    Ok(bytes)
}

pub fn command_output(
    mut command: Command,
    stop: &AtomicBool,
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    if stop.load(Ordering::Relaxed) {
        return Err("操作已取消。".into());
    }
    let job = query_job()?;
    let mut child = command
        .creation_flags(NO_WINDOW | windows_sys::Win32::System::Threading::CREATE_SUSPENDED)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "无法启动本机客户端，请检查路径和权限。")?;
    if let Err(error) = start_query(&job, &child, stop) {
        // 绑定本身也可能失败，此时关闭作业尚不足以终止刚创建的挂起进程。
        let _ = child.kill();
        drop(job);
        let _ = child.wait();
        return Err(error);
    }
    let stdout = child.stdout.take().unwrap();
    // 同步排空管道，避免较大的设备列表堵塞子进程；同时限制可接受输出。
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.take(8 * 1024 * 1024).read_to_end(&mut bytes);
        bytes
    });
    let start = Instant::now();
    let result = loop {
        if stop.load(Ordering::Relaxed) || start.elapsed() > timeout {
            break Err(if stop.load(Ordering::Relaxed) {
                "操作已取消。"
            } else {
                "读取客户端状态超时，请确认 Tailscale 服务已运行后重试。"
            });
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => thread::sleep(Duration::from_millis(25)),
            Err(_) => break Err("无法读取客户端状态。"),
        }
    };
    // 即使查询进程正常退出，也先关闭作业，避免后代继续持有标准输出。
    drop(job);
    if result.is_err() {
        let _ = child.wait();
    }
    let output = finish_reader(reader, result.is_err());
    if !result?.success() {
        return Err("客户端返回失败，请检查 Tailscale 是否安装、登录且已连接。".into());
    }
    let bytes = output?;
    if bytes.len() >= 8 * 1024 * 1024 {
        return Err("客户端输出过大，已停止解析。".into());
    }
    Ok(bytes)
}

pub fn read_status(client: &Client, stop: &AtomicBool) -> Result<crate::network::Snapshot, String> {
    if stop.load(Ordering::Relaxed) {
        return Err("操作已取消。".into());
    }
    let _guard = client.guard()?;
    let mut cmd = Command::new(&client.path);
    cmd.args(["status", "--json"]);
    crate::network::parse_status(&command_output(cmd, stop, Duration::from_secs(8))?)
}

pub fn format_endpoint(ip: std::net::IpAddr, port: u16) -> String {
    std::net::SocketAddr::new(ip, port).to_string()
}

pub fn launch(
    client: &Client,
    ip: std::net::IpAddr,
    port: u16,
    mode: crate::model::ConnectionMode,
    stop: &AtomicBool,
) -> Result<(), String> {
    let _guard = client.guard()?;
    if stop.load(Ordering::Relaxed) {
        return Err("操作已取消。".into());
    }
    Command::new(&client.path)
        .creation_flags(NO_WINDOW)
        .arg(mode.flag())
        .arg(format_endpoint(ip, port))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|mut child| {
            thread::spawn(move || {
                let _ = child.wait();
            });
        })
        .map_err(|_| "RustDesk 启动失败，请检查路径后重试。".into())
}

fn powershell(script: &str) -> Command {
    let root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:/Windows"));
    let mut cmd = Command::new(root.join("System32/WindowsPowerShell/v1.0/powershell.exe"));
    cmd.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        &format!("[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false); {script}"),
    ]);
    cmd
}

// 仅自动接受官方证书使用的简单 X.500 属性。复杂转义、复合 RDN、重复 CN
// 均需人工确认，避免从组织名或其他字段中的文本误认发布者。
fn signer_common_name(subject: &str) -> Option<&str> {
    if subject.contains(['"', '\\', '+', ';']) || subject.chars().any(char::is_control) {
        return None;
    }
    let mut common_name = None;
    for attribute in subject.split(',') {
        let (key, value) = attribute.trim_start().split_once('=')?;
        if key.eq_ignore_ascii_case("CN") && common_name.replace(value).is_some() {
            return None;
        }
    }
    common_name
}

fn official_signature(kind: &str, valid: bool, product: &str, subject: &str) -> bool {
    if !valid {
        return false;
    }
    let Some(name) = signer_common_name(subject) else {
        return false;
    };
    match (kind, product) {
        ("tailscale", "Tailscale") => matches!(name, "Tailscale Inc" | "Tailscale Inc."),
        ("rustdesk", "RustDesk") => matches!(
            name,
            "Purslane" | "Purslane Ltd" | "Purslane Ltd." | "RustDesk"
        ),
        _ => false,
    }
}

pub fn verify_official(client: &Client, kind: &str, stop: &AtomicBool) -> bool {
    if !["tailscale", "rustdesk"].contains(&kind) {
        return false;
    }
    let Ok(_guard) = client.file_guard() else {
        return false;
    };
    let mut command = powershell(
        r#"$ErrorActionPreference='Stop'; $s=Get-AuthenticodeSignature -LiteralPath $env:TAILPROBE_CLIENT; $p=(Get-Item -LiteralPath $env:TAILPROBE_CLIENT).VersionInfo.ProductName; @{Valid=($s.Status -eq 'Valid');Subject=$s.SignerCertificate.Subject;Product=$p} | ConvertTo-Json -Compress"#,
    );
    command.env("TAILPROBE_CLIENT", &client.path);
    let Ok(bytes) = command_output(command, stop, Duration::from_secs(10)) else {
        return false;
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return false;
    };
    official_signature(
        kind,
        v["Valid"] == true,
        v["Product"].as_str().unwrap_or_default(),
        v["Subject"].as_str().unwrap_or_default(),
    )
}

pub fn migrate_legacy(mut client: Client, kind: &str) -> Option<Client> {
    if ensure_local_path(&client.path).is_err() {
        return None;
    }
    client.trust = if verify_official(&client, kind, &AtomicBool::new(false)) {
        "迁移时已重新验证官方数字签名".into()
    } else {
        PENDING_TRUST.into()
    };
    Some(client)
}

pub fn discover(stop: &AtomicBool) -> Clients {
    // 仅查询固定安装位置、PATH、应用注册表和已运行进程；不递归搜索磁盘。
    let script = r#"$ErrorActionPreference='SilentlyContinue'; $list=New-Object 'System.Collections.Generic.List[string]'; foreach($n in @('tailscale','rustdesk')) { foreach($base in @($env:ProgramFiles,${env:ProgramFiles(x86)},$env:LOCALAPPDATA)) { if($base){ $list.Add((Join-Path $base "$n\$n.exe")); $list.Add((Join-Path $base "Programs\$n\$n.exe")) } }; $c=Get-Command "$n.exe" -CommandType Application; if($c){$list.Add($c.Source)}; foreach($hive in @('HKCU:','HKLM:')) { $v=(Get-ItemProperty "$hive\Software\Microsoft\Windows\CurrentVersion\App Paths\$n.exe").'(default)'; if($v){$list.Add($v)} }; Get-CimInstance Win32_Process -Filter "Name='$n.exe'" | ForEach-Object { if($_.ExecutablePath){$list.Add($_.ExecutablePath)} } }; @($list | Select-Object -Unique) | ConvertTo-Json -Compress"#;
    let bytes =
        command_output(powershell(script), stop, Duration::from_secs(12)).unwrap_or_default();
    let mut candidates: Vec<PathBuf> = serde_json::from_slice::<Vec<String>>(&bytes)
        .unwrap_or_default()
        .into_iter()
        .map(PathBuf::from)
        .collect();
    // 固定位置和 PATH 的发现不依赖 PowerShell/CIM 是否成功。
    for variable in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Some(base) = std::env::var_os(variable) {
            let base = PathBuf::from(base);
            for name in ["Tailscale", "RustDesk"] {
                candidates.push(base.join(name).join(format!("{name}.exe")));
                candidates.push(base.join("Programs").join(name).join(format!("{name}.exe")));
            }
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for folder in std::env::split_paths(&path) {
            if folder.is_absolute() {
                candidates.push(folder.join("tailscale.exe"));
                candidates.push(folder.join("rustdesk.exe"));
            }
        }
    }
    for rel in [
        "tailscale.exe",
        "rustdesk.exe",
        "clients/Tailscale/tailscale.exe",
        "clients/RustDesk/rustdesk.exe",
        "Tailscale/tailscale.exe",
        "RustDesk/rustdesk.exe",
    ] {
        candidates.push(home().join(rel));
    }
    let mut result = Clients::default();
    for path in candidates {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if ensure_local_path(&path).is_err() || !path.is_file() {
            continue;
        }
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        let kind = if name == "tailscale.exe" && result.tailscale.is_none() {
            "tailscale"
        } else if name == "rustdesk.exe" && result.rustdesk.is_none() {
            "rustdesk"
        } else {
            continue;
        };
        let Ok(mut client) = trust_selected(path) else {
            continue;
        };
        // 签名检查锁定刚记录指纹的同一个文件，绝不通过拼接路径执行命令。
        if verify_official(&client, kind, stop) {
            client.trust = "已验证官方数字签名".into();
            if kind == "tailscale" {
                result.tailscale = Some(client);
            } else {
                result.rustdesk = Some(client);
            }
        }
    }
    result
}

#[cfg(test)]
mod signature_tests {
    use super::official_signature;

    #[test]
    fn hidden_metadata_output_preserves_chinese_paths_as_utf8() {
        let command = super::powershell(
            "@{Path='E:/便携客户端/Tailscale.exe';Label='中文检查'} | ConvertTo-Json -Compress",
        );
        let bytes = super::command_output(
            command,
            &std::sync::atomic::AtomicBool::new(false),
            std::time::Duration::from_secs(10),
        )
        .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["Path"], "E:/便携客户端/Tailscale.exe");
        assert_eq!(value["Label"], "中文检查");
    }

    #[test]
    fn valid_signature_needs_exact_product_and_unambiguous_official_cn() {
        let signed = |subject| official_signature("tailscale", true, "Tailscale", subject);
        assert!(signed("CN=Tailscale Inc., O=Tailscale Inc., C=CA"));
        assert!(signed("C=CA, CN=Tailscale Inc"));
        assert!(official_signature(
            "rustdesk",
            true,
            "RustDesk",
            "CN=Purslane, O=Purslane, C=SG"
        ));
        for subject in [
            "O=Tailscale Inc., C=CA",
            "CN=Other, O=CN=Tailscale Inc., C=CA",
            r#"O="Other, CN=Tailscale Inc., C=CA""#,
            r"O=Other\, CN=Tailscale Inc., C=CA",
            "CN=Tailscale Inc. Labs, C=CA",
            "CN=Tailscale Inc., CN=Other",
        ] {
            assert!(!signed(subject), "{subject}");
        }
        assert!(!official_signature(
            "tailscale",
            false,
            "Tailscale",
            "CN=Tailscale Inc."
        ));
        assert!(!official_signature(
            "tailscale",
            true,
            "Tailscale Helper",
            "CN=Tailscale Inc."
        ));
        assert!(!official_signature(
            "rustdesk",
            true,
            "RustDesk",
            "CN=Purslane Ltd Test"
        ));
    }
}
