//! 仅在测试独占的证据目录运行，永不建立网络连接或调用外部客户端。
use serde_json::json;
use std::{
    env, fs,
    io::{self, Write},
    net::SocketAddr,
    os::windows::process::CommandExt,
    path::Path,
    process::{self, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::{
    Console::{
        GetConsoleMode, GetConsoleWindow, GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
        STD_OUTPUT_HANDLE,
    },
    Threading::CREATE_NO_WINDOW,
};

fn record(dir: &Path, role: &str, args: &[String], child: Option<u32>) -> io::Result<()> {
    // 无窗口进程仍可能报告系统代码页，直接核对窗口和标准流是否指向控制台。
    let console_streams = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE].map(|kind| {
        let mut mode = 0;
        unsafe { GetConsoleMode(GetStdHandle(kind), &mut mode) != 0 }
    });
    let data = json!({
        "role": role, "pid": process::id(), "child": child, "argv": args,
        "consoleWindow": unsafe { !GetConsoleWindow().is_null() },
        "consoleStreams": console_streams,
    });
    let temp = dir.join(format!("{role}.tmp"));
    fs::write(&temp, serde_json::to_vec_pretty(&data)?)?;
    fs::rename(temp, dir.join(format!("{role}.json")))
}

fn main() -> io::Result<()> {
    let exe = env::current_exe()?.canonicalize()?;
    let dir = exe.parent().unwrap();
    let evidence = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("evidence")
        .canonicalize()?;
    if dir.parent() != Some(evidence.as_path())
        || !dir
            .file_name()
            .is_some_and(|s| s.to_string_lossy().starts_with("backend-"))
    {
        return Err(io::Error::other("仅允许在测试目录运行"));
    }
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [mode, address]
            if matches!(mode.as_str(), "--connect" | "--file-transfer")
                && address
                    .parse::<SocketAddr>()
                    .is_ok_and(|a| a.ip().is_loopback()) =>
        {
            record(dir, "launch", &args, None)
        }
        [mode] if mode == "--tree" => {
            let mut child = Command::new(&exe)
                .creation_flags(CREATE_NO_WINDOW)
                .arg("--pipe-holder")
                .stdin(Stdio::null())
                .stdout(Stdio::inherit())
                .stderr(Stdio::null())
                .spawn()?;
            record(dir, "parent", &args, Some(child.id()))?;
            let start = Instant::now();
            while !dir.join("finish").exists() {
                if child.try_wait()?.is_some() || start.elapsed() > Duration::from_secs(12) {
                    return Err(io::Error::other("测试未按时释放查询进程"));
                }
                thread::sleep(Duration::from_millis(5));
            }
            // 故意让后代继续持有管道，验证查询作业在正常退出时也会清理。
            Ok(())
        }
        [mode] if mode == "--pipe-holder" => {
            io::stdout().write_all(b"fixture descendant ready\n")?;
            io::stdout().flush()?;
            record(dir, "descendant", &args, None)?;
            thread::sleep(Duration::from_secs(15));
            Ok(())
        }
        _ => Err(io::Error::other("未知测试参数")),
    }
}
