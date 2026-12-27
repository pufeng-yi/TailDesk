use crate::{
    clients::Clients,
    engine::{Backend, Services},
    model::*,
    network::{self, Check, CheckState, Snapshot},
    storage::{Store, import_preferences},
};
use std::{
    net::IpAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};
struct Mock {
    launches: Mutex<Vec<(u16, ConnectionMode)>>,
}
fn snapshot() -> Snapshot {
    network::parse_status(serde_json::json!({"BackendState":"Running","CurrentTailnet":{"Name":"self-check.example","StableID":"test-tailnet","MagicDNSSuffix":"test.ts.net"},"Self":{"ID":"self","PublicKey":"nodekey:self","UserID":7,"TailscaleIPs":["100.90.0.1"]},"Peer":{"nodekey:work":{"ID":"work","PublicKey":"nodekey:work","HostName":"模拟工作站","DNSName":"workstation.test.ts.net.","UserID":7,"TailscaleIPs":["100.90.0.20"],"Online":true,"Active":true,"CurAddr":"100.90.0.20:41641","Relay":"sin"}}}).to_string().as_bytes()).unwrap()
}
impl Services for Mock {
    fn discover(&self, _: &AtomicBool) -> Clients {
        Clients::default()
    }
    fn status(&self, _: &Clients, stop: &AtomicBool) -> Result<Snapshot, String> {
        if stop.load(Ordering::SeqCst) {
            Err("已取消".into())
        } else {
            Ok(snapshot())
        }
    }
    fn probe(&self, _: IpAddr, _: &Policy, stop: &AtomicBool) -> Check {
        Check {
            state: if stop.load(Ordering::SeqCst) {
                CheckState::Stale
            } else {
                CheckState::Reachable
            },
            at: Some(SystemTime::now()),
            elapsed: Duration::from_millis(2),
            attempts: 1,
        }
    }
    fn launch(
        &self,
        _: &Clients,
        _: IpAddr,
        policy: &Policy,
        mode: ConnectionMode,
        stop: &AtomicBool,
    ) -> Result<(), String> {
        if stop.load(Ordering::SeqCst) {
            return Err("已取消".into());
        }
        self.launches.lock().unwrap().push((policy.port, mode));
        Ok(())
    }
}
fn wait(backend: &Backend, condition: impl Fn(&ViewState) -> bool) {
    let start = Instant::now();
    while !condition(&backend.view()) {
        assert!(start.elapsed() < Duration::from_secs(4));
        thread::sleep(Duration::from_millis(10));
    }
}
fn visible_windows() -> usize {
    unsafe extern "system" fn count(
        hwnd: windows_sys::Win32::Foundation::HWND,
        data: isize,
    ) -> i32 {
        unsafe {
            let mut pid = 0;
            windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == std::process::id()
                && windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd) != 0
            {
                *(data as *mut usize) += 1;
            }
        }
        1
    }
    let mut n = 0;
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::EnumWindows(
            Some(count),
            &mut n as *mut usize as isize,
        );
    }
    n
}
pub fn run() {
    assert_eq!(visible_windows(), 0);
    let root = crate::clients::home().join(format!("self-test-{}", now_ms()));
    let loaded = Store::load(&root, None);
    let services = Arc::new(Mock {
        launches: Mutex::new(Vec::new()),
    });
    let backend = Backend::new(loaded, services.clone(), false);
    wait(&backend, |s| s.rounds >= 1 && !s.busy);
    let first = backend.view();
    let device = &first.devices[0];
    assert_eq!(device.state, CheckState::Reachable);
    assert_eq!(device.link_mode, network::LinkMode::Direct);
    assert_eq!(device.effective_port, 21118);
    let mut custom = device.preference.clone();
    custom.port = Some(21119);
    backend
        .save_device(device.key.clone(), custom, first.config_revision)
        .unwrap();
    wait(&backend, |s| s.rounds >= 2 && !s.busy);
    let updated = backend.view();
    let device = &updated.devices[0];
    assert_eq!(device.effective_port, 21119);
    backend
        .probe_device(&device.key, &device.identity_token)
        .unwrap();
    wait(&backend, |s| !s.busy);
    for mode in [ConnectionMode::Remote, ConnectionMode::Files] {
        backend
            .connect(&device.key, &device.identity_token, mode)
            .unwrap();
        wait(&backend, |s| !s.busy);
    }
    let mut p = backend.view().preferences;
    p.font_size = 16;
    backend
        .save_preferences(p, backend.view().config_revision)
        .unwrap();
    let (_, export) = backend.export().unwrap();
    assert!(!export.contains("sha256"));
    assert!(
        import_preferences(&format!(
            "{{\"password\":\"no\",{}}}",
            &export[1..export.len() - 1]
        ))
        .is_err()
    );
    let load = Store::load(&root, None);
    assert_eq!(load.config.preferences.font_size, 16);
    assert_eq!(load.config.devices[&device.key].port, Some(21119));
    backend.stop();
    drop(backend);
    assert_eq!(
        *services.launches.lock().unwrap(),
        [(21119, ConnectionMode::Remote), (21119, ConnectionMode::Files)]
    );
    assert!(crate::desktop::verify_instance_exclusion());
    assert_eq!(visible_windows(), 0);
    let report = serde_json::json!({"version":env!("CARGO_PKG_VERSION"),"self_test":true,"native_webview_created":false,"visible_windows":0,"desktop_screenshots":0,"os_input_actions":0,"real_client_processes":0,"actual_network_probes":0,"mock_modes":["--connect","--file-transfer"],"per_device_port_verified":true,"single_device_probe_verified":true,"link_state_verified":true,"configuration_roundtrip":true,"import_credential_rejected":true,"single_instance_exclusion":true,"webview2_runtime":tauri::webview_version().ok()});
    std::fs::write(
        crate::clients::home().join("TailProbe.self-test.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
}

// 维护用静默诊断：不读取用户配置，不调用 RustDesk，只保留脱敏计数。
pub fn verify_local() {
    let stop = AtomicBool::new(false);
    let started = Instant::now();
    let clients = crate::clients::discover(&stop);
    let mut report = serde_json::json!({"version":env!("CARGO_PKG_VERSION"),"mode":"read-only official CLI and own online single-port TCP checks","webview2_runtime":tauri::webview_version().ok(),"tailscale_official_found":clients.tailscale.is_some(),"rustdesk_official_found":clients.rustdesk.is_some(),"native_windows_created":0,"remote_sessions_started":0,"authentication_requests_sent":0,"device_identifiers_recorded":false,"port":21118});
    if let Some(client) = &clients.tailscale {
        match crate::clients::read_status(client, &stop) {
            Ok(snapshot) => {
                let eligible: Vec<_> = snapshot
                    .devices
                    .iter()
                    .filter(|d| d.identity.own && d.online && d.identity.ip.is_some())
                    .collect();
                let mut checks = Vec::new();
                for device in &eligible {
                    let current = crate::clients::read_status(client, &stop);
                    let check = match current {
                        Ok(current)
                            if crate::network::confirm(
                                &current,
                                &device.identity,
                                &Default::default(),
                            )
                            .is_ok() =>
                        {
                            crate::engine::RealServices
                                .probe(device.identity.ip.unwrap(), &Policy::default(), &stop)
                                .state
                        }
                        _ => CheckState::Stale,
                    };
                    checks.push(format!("{check:?}"));
                }
                report["status_read"] = true.into();
                report["visible_other_devices"] = snapshot.devices.len().into();
                report["own_online_eligible"] = eligible.len().into();
                report["checks"] = serde_json::json!(checks);
                report["non_owned_nodes_probed"] = 0.into();
            }
            Err(error) => {
                report["status_read"] = false.into();
                report["status_error"] = error.into();
            }
        }
    }
    report["elapsed_ms"] = (started.elapsed().as_millis() as u64).into();
    report["visible_windows"] = visible_windows().into();
    let _ = std::fs::write(
        crate::clients::home().join("TailProbe.local-verification.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    );
}
