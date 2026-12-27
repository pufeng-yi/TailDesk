use crate::{
    clients,
    engine::{Backend, RealServices},
    model::*,
    network::CheckState,
    storage::{Store, legacy_candidate},
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
type Shared = Arc<Backend>;
static EXIT_REQUESTED: AtomicBool = AtomicBool::new(false);
static EXIT_STARTED: AtomicBool = AtomicBool::new(false);
static EXIT_GENERATION: AtomicU64 = AtomicU64::new(0);
pub const MAX_TRAY_QUICK_DEVICES: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayQuickItem {
    pub id: String,
    pub key: String,
    pub identity_token: String,
    pub label: String,
    pub enabled: bool,
}

fn short_state(state: &CheckState) -> &'static str {
    match state {
        CheckState::Reachable => "可达",
        CheckState::Checking => "检测中",
        CheckState::Waiting => "待检",
        CheckState::Timeout => "超时",
        CheckState::Refused => "拒绝",
        CheckState::Failed => "异常",
        CheckState::Stale => "待刷新",
        CheckState::Unselected => "待授权",
        CheckState::Invalid => "无地址",
        CheckState::Offline => "离线",
    }
}

fn truncate_chars(text: &str, max: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

pub fn tray_quick_items(view: &ViewState) -> Vec<TrayQuickItem> {
    let default_port = view.preferences.policy.port;
    let mut candidates: Vec<&DeviceView> = view
        .devices
        .iter()
        .filter(|d| !d.preference.hidden && d.online && (d.preference.pinned || d.preference.favorite))
        .collect();
    fn display(d: &DeviceView) -> &str {
        let alias = d.preference.alias.trim();
        if alias.is_empty() {
            d.name.as_str()
        } else {
            alias
        }
    }
    candidates.sort_by(|a, b| {
        b.preference
            .pinned
            .cmp(&a.preference.pinned)
            .then(b.preference.favorite.cmp(&a.preference.favorite))
            .then(display(a).to_lowercase().cmp(&display(b).to_lowercase()))
    });
    candidates
        .into_iter()
        .take(MAX_TRAY_QUICK_DEVICES)
        .map(|d| {
            let name = truncate_chars(display(d), 26);
            let status = short_state(&d.state);
            let port_tag = if d.effective_port != default_port {
                format!(" · :{}", d.effective_port)
            } else {
                String::new()
            };
            TrayQuickItem {
                id: format!("quick:{}", d.key),
                key: d.key.clone(),
                identity_token: d.identity_token.clone(),
                label: format!("{name} · {status}{port_tag}"),
                enabled: d.ip.is_some() && d.authorized,
            }
        })
        .collect()
}

fn build_tray_menu(
    app: &AppHandle,
    items: &[TrayQuickItem],
) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
    let menu = Menu::new(app)?;
    if items.is_empty() {
        let empty = MenuItem::with_id(
            app,
            "quick_empty",
            "暂无置顶/收藏的在线设备",
            false,
            None::<&str>,
        )?;
        menu.append(&empty)?;
    } else {
        for item in items {
            let entry = MenuItem::with_id(app, &item.id, &item.label, item.enabled, None::<&str>)?;
            menu.append(&entry)?;
        }
    }
    let sep_top = PredefinedMenuItem::separator(app)?;
    let open = MenuItem::with_id(app, "open", "打开 TailProbe", true, None::<&str>)?;
    let refresh = MenuItem::with_id(app, "refresh", "立即刷新与预检", true, None::<&str>)?;
    let sep_bottom = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", "退出 TailProbe", true, None::<&str>)?;
    menu.append_items(&[&sep_top, &open, &refresh, &sep_bottom, &quit])?;
    Ok(menu)
}

async fn blocking<T: Send + 'static>(
    job: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(job)
        .await
        .map_err(|_| "本机后台任务异常。".to_string())?
}
#[tauri::command]
fn get_state(backend: State<'_, Shared>) -> ViewState {
    backend.view()
}
#[tauri::command]
async fn save_preferences(
    backend: State<'_, Shared>,
    app: AppHandle,
    preferences: Preferences,
    revision: u64,
) -> Result<ViewState, String> {
    let b = backend.inner().clone();
    let state = blocking(move || b.save_preferences(preferences, revision)).await?;
    apply_theme(&app, state.preferences.theme);
    Ok(state)
}
#[tauri::command]
async fn save_device(
    backend: State<'_, Shared>,
    key: String,
    preference: DevicePreference,
    revision: u64,
) -> Result<ViewState, String> {
    let b = backend.inner().clone();
    blocking(move || b.save_device(key, preference, revision)).await
}
#[tauri::command]
async fn authorize_device(
    backend: State<'_, Shared>,
    key: String,
    identity_token: String,
    allow: bool,
) -> Result<ViewState, String> {
    let b = backend.inner().clone();
    blocking(move || b.authorize(&key, &identity_token, allow)).await
}
#[tauri::command]
fn refresh(backend: State<'_, Shared>) -> Result<(), String> {
    backend.refresh()
}
#[tauri::command]
fn probe_device(
    backend: State<'_, Shared>,
    key: String,
    identity_token: String,
) -> Result<(), String> {
    backend.probe_device(&key, &identity_token)
}
#[tauri::command]
fn connect_device(
    backend: State<'_, Shared>,
    key: String,
    identity_token: String,
    mode: ConnectionMode,
) -> Result<(), String> {
    backend.connect(&key, &identity_token, mode)
}
#[tauri::command]
fn discover_clients(backend: State<'_, Shared>) -> Result<(), String> {
    backend.discover()
}
#[tauri::command]
async fn trust_client(
    backend: State<'_, Shared>,
    path: String,
    tailscale: bool,
    confirmed: bool,
) -> Result<ViewState, String> {
    let b = backend.inner().clone();
    blocking(move || b.trust_client(path, tailscale, confirmed)).await
}
#[tauri::command]
async fn import_preferences(
    backend: State<'_, Shared>,
    app: AppHandle,
    text: String,
) -> Result<ViewState, String> {
    let b = backend.inner().clone();
    let state = blocking(move || b.import(text)).await?;
    apply_theme(&app, state.preferences.theme);
    Ok(state)
}
#[tauri::command]
async fn export_preferences(backend: State<'_, Shared>) -> Result<(String, String), String> {
    let b = backend.inner().clone();
    blocking(move || b.export()).await
}
#[tauri::command]
async fn reset_preferences(
    backend: State<'_, Shared>,
    app: AppHandle,
    confirmed: bool,
) -> Result<ViewState, String> {
    let b = backend.inner().clone();
    let state = blocking(move || b.reset(confirmed)).await?;
    apply_theme(&app, state.preferences.theme);
    Ok(state)
}
#[tauri::command]
async fn set_autostart(
    backend: State<'_, Shared>,
    enabled: bool,
    confirmed: bool,
) -> Result<(), String> {
    let b = backend.inner().clone();
    blocking(move || {
        crate::startup::set(
            enabled,
            confirmed,
            &std::env::current_exe().map_err(|_| "无法确认当前程序路径。")?,
        )?;
        b.set_autostart_status(enabled);
        Ok(())
    })
    .await
}
#[tauri::command]
fn clear_notifications(backend: State<'_, Shared>) {
    backend.clear_notifications();
}
#[tauri::command]
fn window_action(backend: State<'_, Shared>, app: AppHandle, action: String) -> Result<(), String> {
    match action.as_str() {
        "hide" => {
            if let Some(w) = app.get_webview_window("main") {
                w.hide().map_err(|_| "无法隐藏主窗。")?;
            }
            backend.set_visible(false);
            Ok(())
        }
        "quit" => {
            clean_exit(&app);
            Ok(())
        }
        "cancel-exit" => {
            if !EXIT_STARTED.load(Ordering::SeqCst) {
                EXIT_REQUESTED.store(false, Ordering::SeqCst);
                backend.cancel_exit();
            }
            Ok(())
        }
        _ => Err("不支持的窗口操作。".into()),
    }
}
fn apply_theme(app: &AppHandle, mode: ThemeMode) {
    app.set_theme(match mode {
        ThemeMode::System => None,
        ThemeMode::Light => Some(tauri::Theme::Light),
        ThemeMode::Dark => Some(tauri::Theme::Dark),
    });
}

struct Instance(windows_sys::Win32::Foundation::HANDLE);
impl Instance {
    fn acquire() -> Option<Self> {
        use windows_sys::Win32::{
            Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError},
            System::Threading::CreateMutexW,
        };
        let hash = Sha256::digest(clients::home().to_string_lossy().as_bytes());
        let name: Vec<u16> = format!("Local\\TailProbeTauri2-{:x}", hash)
            .encode_utf16()
            .chain(Some(0))
            .collect();
        unsafe {
            let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            if handle.is_null() {
                return None;
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(handle);
                return None;
            }
            Some(Self(handle))
        }
    }
}
impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}
pub(crate) fn verify_instance_exclusion() -> bool {
    let first = Instance::acquire();
    first.is_some() && Instance::acquire().is_none()
}

fn icon(badge: bool) -> tauri::image::Image<'static> {
    let mut rgba = Vec::with_capacity(32 * 32 * 4);
    for y in 0..32_i32 {
        for x in 0..32_i32 {
            let dot = [(9, 9), (23, 9), (9, 23), (23, 23)]
                .iter()
                .any(|(a, b)| (x - a).pow(2) + (y - b).pow(2) < 11);
            let mark = badge && (x - 26).pow(2) + (y - 5).pow(2) < 24;
            rgba.extend(if mark {
                [246, 166, 48, 255]
            } else if dot {
                [255, 255, 255, 255]
            } else {
                [37, 99, 235, 255]
            });
        }
    }
    tauri::image::Image::new_owned(rgba, 32, 32)
}
fn open_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
    app.state::<Shared>().set_visible(true);
}
fn clean_exit(app: &AppHandle) {
    if EXIT_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let backend = app.state::<Shared>().inner().clone();
    backend.stop();
    let handle = app.clone();
    // 不阻塞主事件循环；清除回调、回收本次查询后才终止事件循环。
    std::thread::spawn(move || {
        backend.shutdown(Duration::from_secs(2));
        handle.exit(0);
    });
}
fn request_exit(app: &AppHandle) {
    if EXIT_REQUESTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let generation = EXIT_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let backend = app.state::<Shared>();
    backend.prepare_exit();
    let _ = app.emit_to("main", "flush-before-exit", ());
    // 页面无响应时仍可退出；页面报告保存失败会取消此回退并保留未保存草稿。
    let fallback = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(5));
        if EXIT_REQUESTED.load(Ordering::SeqCst)
            && EXIT_GENERATION.load(Ordering::SeqCst) == generation
        {
            clean_exit(&fallback);
        }
    });
}

pub fn run() {
    if std::env::args().any(|v| v == "--self-test") {
        crate::self_check::run();
        return;
    }
    if std::env::args().any(|v| v == "--verify-local") {
        crate::self_check::verify_local();
        return;
    }
    let Some(_instance) = Instance::acquire() else {
        return;
    };
    if tauri::webview_version().is_err() {
        let _ = std::fs::write(
            clients::home().join("TailProbe-startup-error.txt"),
            "缺少可用的 WebView2 Runtime。程序未创建窗口，也不会自动下载或安装运行时。\n",
        );
        return;
    }
    let silent = std::env::args().any(|v| v == "--background");
    let navigation = tauri::plugin::Builder::<tauri::Wry>::new("local-navigation")
        .on_navigation(|_, url| {
            url.username().is_empty()
                && url.password().is_none()
                && url.port().is_none()
                && matches!(url.path(), "/" | "/index.html")
                && ((url.scheme() == "tauri" && url.host_str() == Some("localhost"))
                    || (url.scheme() == "http" && url.host_str() == Some("tauri.localhost")))
        })
        .build();
    let result = tauri::Builder::default()
        .plugin(navigation)
        .invoke_handler(tauri::generate_handler![
            get_state,
            save_preferences,
            save_device,
            authorize_device,
            refresh,
            probe_device,
            connect_device,
            discover_clients,
            trust_client,
            import_preferences,
            export_preferences,
            reset_preferences,
            set_autostart,
            clear_notifications,
            window_action
        ])
        .setup(move |app| {
            let setup_result = (|| -> Result<(), Box<dyn std::error::Error>> {
                let directory = clients::home();
                let legacy = legacy_candidate(&directory);
                let loaded = Store::load(&directory.join("data"), legacy.as_deref());
                let visible =
                    !silent && loaded.config.preferences.launch_mode == LaunchMode::Window;
                let backend = Arc::new(Backend::new_with_visibility(
                    loaded,
                    Arc::new(RealServices),
                    crate::startup::enabled(),
                    visible,
                ));
                app.manage(backend.clone());
                use tauri::tray::{MouseButton, TrayIconBuilder, TrayIconEvent};
                let initial_items = tray_quick_items(&backend.view());
                let tray_targets: Arc<Mutex<BTreeMap<String, (String, String)>>> =
                    Arc::new(Mutex::new(
                        initial_items
                            .iter()
                            .map(|item| {
                                (
                                    item.id.clone(),
                                    (item.key.clone(), item.identity_token.clone()),
                                )
                            })
                            .collect(),
                    ));
                let last_sig: Arc<Mutex<Vec<(String, String, bool)>>> = Arc::new(Mutex::new(
                    initial_items
                        .iter()
                        .map(|i| (i.id.clone(), i.label.clone(), i.enabled))
                        .collect(),
                ));
                let menu = build_tray_menu(app.handle(), &initial_items)?;
                let event_targets = tray_targets.clone();
                TrayIconBuilder::with_id("tailprobe")
                    .icon(icon(false))
                    .tooltip("TailProbe · 静默预检")
                    .menu(&menu)
                    .show_menu_on_left_click(false)
                    .on_menu_event(move |app, event| match event.id.as_ref() {
                        "open" => open_main(app),
                        "refresh" => {
                            let _ = app.state::<Shared>().refresh();
                        }
                        "quit" => request_exit(app),
                        id if id.starts_with("quick:") => {
                            let target = event_targets.lock().unwrap().get(id).cloned();
                            if let Some((key, token)) = target {
                                let backend = app.state::<Shared>();
                                if let Err(error) =
                                    backend.connect(&key, &token, ConnectionMode::Remote)
                                {
                                    backend.report_notice(error, true);
                                }
                            }
                        }
                        _ => {}
                    })
                    .on_tray_icon_event(|tray, event| {
                        if matches!(
                            event,
                            TrayIconEvent::DoubleClick {
                                button: MouseButton::Left,
                                ..
                            }
                        ) {
                            open_main(tray.app_handle());
                        }
                    })
                    .build(app)?;
                let handle = app.handle().clone();
                let weak = Arc::downgrade(&backend);
                backend.set_callback(Arc::new(move || {
                    let _ = handle.emit("state-changed", ());
                    if let Some(b) = weak.upgrade() {
                        let view = b.view();
                        let count = view.notifications.len();
                        let items = tray_quick_items(&view);
                        {
                            let mut map = tray_targets.lock().unwrap();
                            map.clear();
                            for item in &items {
                                map.insert(
                                    item.id.clone(),
                                    (item.key.clone(), item.identity_token.clone()),
                                );
                            }
                        }
                        let sig: Vec<(String, String, bool)> = items
                            .iter()
                            .map(|i| (i.id.clone(), i.label.clone(), i.enabled))
                            .collect();
                        let menu_changed = {
                            let mut prev = last_sig.lock().unwrap();
                            if *prev != sig {
                                *prev = sig;
                                true
                            } else {
                                false
                            }
                        };
                        let target = handle.clone();
                        let _ = handle.run_on_main_thread(move || {
                            if EXIT_STARTED.load(Ordering::SeqCst) {
                                return;
                            }
                            if let Some(tray) = target.tray_by_id("tailprobe") {
                                if menu_changed
                                    && let Ok(menu) = build_tray_menu(&target, &items)
                                {
                                    let _ = tray.set_menu(Some(menu));
                                }
                                let _ = tray.set_tooltip(Some(if count > 0 {
                                    format!("TailProbe · {count} 条应用内提醒")
                                } else {
                                    "TailProbe · 静默预检".into()
                                }));
                                let _ = tray.set_icon(Some(icon(count > 0)));
                            }
                        });
                    }
                }));
                apply_theme(app.handle(), backend.view().preferences.theme);
                if visible && let Some(w) = app.get_webview_window("main") {
                    w.show()?;
                }
                Ok(())
            })();
            if let Err(error) = setup_result {
                let _ = std::fs::write(
                    clients::home().join("TailProbe-startup-error.txt"),
                    format!("程序初始化失败：{error}\n未自动安装组件或修改系统设置。"),
                );
                if app.try_state::<Shared>().is_some() {
                    clean_exit(app.handle());
                } else {
                    app.handle().exit(1);
                }
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let app = window.app_handle();
                let b = app.state::<Shared>();
                if b.close_behavior() == CloseBehavior::Tray
                    && !EXIT_REQUESTED.load(Ordering::SeqCst)
                {
                    let _ = window.hide();
                    b.set_visible(false);
                } else {
                    request_exit(app);
                }
            }
        })
        .build(tauri::generate_context!());
    match result {
        Ok(app) => app.run(|handle, event| {
            if matches!(
                event,
                tauri::RunEvent::Exit | tauri::RunEvent::ExitRequested { .. }
            ) && let Some(backend) = handle.try_state::<Shared>()
            {
                backend.stop();
            }
        }),
        Err(error) => {
            let _ = std::fs::write(
                clients::home().join("TailProbe-startup-error.txt"),
                format!("程序未能初始化：{error}\n未自动安装组件或修改系统设置。"),
            );
        }
    }
}
