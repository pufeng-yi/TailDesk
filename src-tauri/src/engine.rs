use crate::{
    clients::{self, Clients},
    model::*,
    network::{self, Check, CheckState, Identity, Snapshot},
    storage::{Loaded, Store, import_preferences},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::{IpAddr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

pub trait Services: Send + Sync {
    fn discover(&self, stop: &AtomicBool) -> Clients;
    fn status(&self, clients: &Clients, stop: &AtomicBool) -> Result<Snapshot, String>;
    fn probe(&self, ip: IpAddr, policy: &Policy, stop: &AtomicBool) -> Check;
    fn launch(
        &self,
        clients: &Clients,
        ip: IpAddr,
        policy: &Policy,
        mode: ConnectionMode,
        stop: &AtomicBool,
    ) -> Result<(), String>;
}
pub struct RealServices;
pub fn probe_socket(
    address: SocketAddr,
    timeout: Duration,
    stop: &AtomicBool,
) -> std::io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let connecting=tokio::net::TcpStream::connect(address);tokio::pin!(connecting);
        let deadline=tokio::time::sleep(timeout);tokio::pin!(deadline);
        loop {tokio::select! {
            result=&mut connecting=>return result.map(drop),
            _=&mut deadline=>return Err(std::io::Error::from(std::io::ErrorKind::TimedOut)),
            _=tokio::time::sleep(Duration::from_millis(40))=>if stop.load(Ordering::Relaxed){return Err(std::io::Error::from(std::io::ErrorKind::Interrupted));}
        }}
    })
}
pub fn probe_address(address: SocketAddr, policy: &Policy, stop: &AtomicBool) -> Check {
    let start = Instant::now();
    let mut state = CheckState::Stale;
    let mut attempts = 0;
    for _ in 0..=policy.retries {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        attempts += 1;
        state = match probe_socket(address, Duration::from_millis(policy.timeout_ms), stop) {
            Ok(()) => CheckState::Reachable,
            Err(e) => match e.kind() {
                std::io::ErrorKind::ConnectionRefused => CheckState::Refused,
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => {
                    CheckState::Timeout
                }
                std::io::ErrorKind::Interrupted => CheckState::Stale,
                _ => CheckState::Failed,
            },
        };
        if matches!(state, CheckState::Reachable | CheckState::Stale) {
            break;
        }
    }
    Check {
        state,
        at: Some(SystemTime::now()),
        elapsed: start.elapsed(),
        attempts,
    }
}
impl Services for RealServices {
    fn discover(&self, stop: &AtomicBool) -> Clients {
        clients::discover(stop)
    }
    fn status(&self, c: &Clients, stop: &AtomicBool) -> Result<Snapshot, String> {
        clients::read_status(
            c.tailscale
                .as_ref()
                .ok_or("尚未找到可信的 Tailscale CLI，请在设置内选择路径或重新定位。")?,
            stop,
        )
    }
    fn probe(&self, ip: IpAddr, p: &Policy, stop: &AtomicBool) -> Check {
        if !network::is_tailscale(ip) {
            return Check::state(CheckState::Invalid);
        }
        probe_address(SocketAddr::new(ip, p.port), p, stop)
    }
    fn launch(
        &self,
        c: &Clients,
        ip: IpAddr,
        p: &Policy,
        mode: ConnectionMode,
        stop: &AtomicBool,
    ) -> Result<(), String> {
        clients::launch(
            c.rustdesk
                .as_ref()
                .ok_or("请先设置可信 RustDesk 客户端。")?,
            ip,
            p.port,
            mode,
            stop,
        )
    }
}

struct State {
    config: Configuration,
    revision: u64,
    snapshot: Option<Snapshot>,
    consent: BTreeSet<String>,
    busy: bool,
    connect_pending: bool,
    notice: String,
    error: bool,
    rounds: u64,
    last_update: Option<u64>,
    next_update: Option<u64>,
    visible: bool,
    notifications: Vec<Notice>,
    autostart_enabled: bool,
    checked_epoch: u64,
}
type ChangeCallback = Arc<dyn Fn() + Send + Sync>;
struct Inner {
    state: Mutex<State>,
    store: Store,
    services: Arc<dyn Services>,
    stop: Arc<AtomicBool>,
    exit_pending: AtomicBool,
    epoch: AtomicU64,
    cancel: Mutex<Arc<AtomicBool>>,
    pending_refresh: AtomicU8,
    callback: Mutex<Option<ChangeCallback>>,
}
enum Action {
    Discover {
        manual: bool,
    },
    Refresh,
    ProbeDevice {
        key: String,
        identity: Identity,
        epoch: u64,
    },
    Connect {
        identity: Identity,
        epoch: u64,
        mode: ConnectionMode,
    },
    Stop,
}
pub struct Backend {
    inner: Arc<Inner>,
    tx: SyncSender<Action>,
    thread: Mutex<Option<thread::JoinHandle<()>>>,
}

impl Backend {
    pub fn new(loaded: Loaded, services: Arc<dyn Services>, autostart_enabled: bool) -> Self {
        Self::new_with_visibility(loaded, services, autostart_enabled, true)
    }
    pub fn new_with_visibility(
        loaded: Loaded,
        services: Arc<dyn Services>,
        autostart_enabled: bool,
        visible: bool,
    ) -> Self {
        let inner = Arc::new(Inner {
            state: Mutex::new(State {
                config: loaded.config,
                revision: 0,
                snapshot: None,
                consent: BTreeSet::new(),
                busy: false,
                connect_pending: false,
                notice: loaded.notice,
                error: false,
                rounds: 0,
                last_update: None,
                next_update: None,
                visible,
                notifications: Vec::new(),
                autostart_enabled,
                checked_epoch: 0,
            }),
            store: loaded.store,
            services,
            stop: Arc::new(AtomicBool::new(false)),
            exit_pending: AtomicBool::new(false),
            epoch: AtomicU64::new(1),
            cancel: Mutex::new(Arc::new(AtomicBool::new(false))),
            pending_refresh: AtomicU8::new(0),
            callback: Mutex::new(None),
        });
        let (tx, rx) = mpsc::sync_channel(8);
        let actor = inner.clone();
        let worker = thread::spawn(move || actor_loop(actor, rx));
        let value = Self {
            inner,
            tx,
            thread: Mutex::new(Some(worker)),
        };
        let _ = value.tx.send(Action::Discover { manual: false });
        value
    }
    pub fn set_callback(&self, callback: ChangeCallback) {
        *self.inner.callback.lock().unwrap() = Some(callback);
    }
    pub fn view(&self) -> ViewState {
        let s = self.inner.state.lock().unwrap();
        let epoch = self.inner.epoch.load(Ordering::SeqCst);
        let devices = s
            .snapshot
            .as_ref()
            .map(|snapshot| {
                snapshot
                    .devices
                    .iter()
                    .map(|d| {
                        let mut d = d.clone();
                        if d.check.at.is_some()
                            && (s.checked_epoch != epoch
                                || !d.check.fresh_for(Duration::from_secs(
                                    s.config.preferences.policy.interval_seconds + 5,
                                )))
                        {
                            d.check.state = CheckState::Stale;
                        }
                        DeviceView::from_device(&d, &s.config, network::allowed(&d, &s.consent))
                    })
                    .collect()
            })
            .unwrap_or_default();
        ViewState {
            version: env!("CARGO_PKG_VERSION").into(),
            config_revision: s.revision,
            preferences: s.config.preferences.clone(),
            devices,
            network_name: s
                .snapshot
                .as_ref()
                .map(|v| v.network_name.clone())
                .unwrap_or_default(),
            busy: s.busy || s.connect_pending,
            notice: s.notice.clone(),
            error: s.error,
            rounds: s.rounds,
            last_update: s.last_update,
            next_update: s.next_update,
            visible: s.visible,
            tailscale: ClientView::new(&s.config.clients.tailscale),
            rustdesk: ClientView::new(&s.config.clients.rustdesk),
            notifications: s.notifications.clone(),
            autostart_enabled: s.autostart_enabled,
            config_path: self.inner.store.path.to_string_lossy().into_owned(),
        }
    }
    pub fn save_preferences(&self, prefs: Preferences, revision: u64) -> Result<ViewState, String> {
        prefs.validate()?;
        let refresh;
        {
            let mut s = self.inner.state.lock().unwrap();
            check_revision(&s, revision)?;
            refresh = s.config.preferences.policy != prefs.policy;
            let mut config = s.config.clone();
            config.preferences = prefs;
            self.commit(&mut s, config)?;
        }
        if refresh {
            let _ = self.queue_refresh(false);
        }
        self.inner.changed();
        Ok(self.view())
    }
    pub fn save_device(
        &self,
        key: String,
        value: DevicePreference,
        revision: u64,
    ) -> Result<ViewState, String> {
        value.validate()?;
        let port_changed;
        {
            let mut s = self.inner.state.lock().unwrap();
            check_revision(&s, revision)?;
            let device_identity = s
                .snapshot
                .as_ref()
                .and_then(|v| v.devices.iter().find(|d| device_key(&d.identity) == key))
                .map(|d| d.identity.clone())
                .ok_or_else(|| "设备不在当前网络中，请刷新后编辑。".to_string())?;
            let old_port = s.config.devices.get(&key).and_then(|p| p.port);
            port_changed = old_port != value.port;
            let mut c = s.config.clone();
            c.devices.insert(key, value);
            self.commit(&mut s, c)?;
            if port_changed {
                if !device_identity.own {
                    s.consent.remove(&network::consent_key(&device_identity));
                }
                self.inner.invalidate();
                mark_stale(&mut s);
            }
        }
        if port_changed {
            let _ = self.queue_refresh(false);
        }
        self.inner.changed();
        Ok(self.view())
    }
    fn commit(&self, s: &mut State, config: Configuration) -> Result<(), String> {
        let invalidate = s.config.preferences.policy != config.preferences.policy
            || s.config.clients != config.clients;
        self.inner.store.save(&config)?;
        s.config = config;
        s.revision += 1;
        if invalidate {
            s.consent.clear();
            self.inner.invalidate();
            mark_stale(s);
        }
        Ok(())
    }
    pub fn refresh(&self) -> Result<(), String> {
        self.queue_refresh(true)
    }
    fn queue_refresh(&self, manual: bool) -> Result<(), String> {
        if self.inner.stop.load(Ordering::SeqCst) || self.inner.exit_pending.load(Ordering::SeqCst)
        {
            return Err("程序正在退出。".into());
        }
        let pending = self
            .inner
            .pending_refresh
            .fetch_or(if manual { 2 } else { 1 }, Ordering::SeqCst);
        if pending != 0 {
            return Ok(());
        }
        match self.tx.try_send(Action::Refresh) {
            Ok(()) | Err(mpsc::TrySendError::Full(_)) => Ok(()),
            Err(_) => Err("后台线程已停止。".into()),
        }
    }
    pub fn discover(&self) -> Result<(), String> {
        if self.inner.stop.load(Ordering::SeqCst) || self.inner.exit_pending.load(Ordering::SeqCst)
        {
            return Err("程序正在退出。".into());
        }
        self.tx
            .try_send(Action::Discover { manual: true })
            .map_err(|_| "定位请求已排队。".into())
    }
    pub fn authorize(&self, key: &str, seen: &str, allow: bool) -> Result<ViewState, String> {
        {
            let mut s = self.inner.state.lock().unwrap();
            let d = s
                .snapshot
                .as_ref()
                .and_then(|v| v.devices.iter().find(|d| device_key(&d.identity) == key))
                .ok_or("目标设备已消失。")?;
            if identity_token(&d.identity) != seen {
                return Err("所见设备身份或地址已变化，请刷新后重新允许。".into());
            }
            let token = network::consent_key(&d.identity);
            if allow {
                s.consent.insert(token);
            } else {
                s.consent.remove(&token);
            }
            self.inner.invalidate();
            mark_stale(&mut s);
        }
        self.queue_refresh(false)?;
        Ok(self.view())
    }
    pub fn probe_device(&self, key: &str, seen: &str) -> Result<(), String> {
        if self.inner.stop.load(Ordering::SeqCst) || self.inner.exit_pending.load(Ordering::SeqCst)
        {
            return Err("程序正在退出。".into());
        }
        let (identity, epoch) = {
            let mut s = self.inner.state.lock().unwrap();
            if self.inner.stop.load(Ordering::SeqCst)
                || self.inner.exit_pending.load(Ordering::SeqCst)
            {
                return Err("程序正在退出。".into());
            }
            if s.busy || s.connect_pending {
                return Err("正在更新或连接，请稍候。".into());
            }
            let consent = s.consent.clone();
            let hidden = s.config.devices.get(key).is_some_and(|d| d.hidden);
            if hidden {
                return Err("此设备已隐藏，请先在设置中恢复。".into());
            }
            let snapshot = s
                .snapshot
                .as_mut()
                .ok_or("设备列表尚未就绪，请先刷新。")?;
            let d = snapshot
                .devices
                .iter_mut()
                .find(|d| device_key(&d.identity) == key)
                .ok_or("目标设备已消失，请刷新。")?;
            if identity_token(&d.identity) != seen {
                return Err("所见设备身份或地址已变化，请刷新后重试。".into());
            }
            if !d.online || d.identity.ip.is_none() || !network::allowed(d, &consent) {
                return Err("目标离线、地址无效或尚未单独授权检测。".into());
            }
            let identity = d.identity.clone();
            d.check = Check::state(CheckState::Checking);
            s.busy = true;
            s.error = false;
            (identity, self.inner.epoch.load(Ordering::SeqCst))
        };
        if self
            .tx
            .try_send(Action::ProbeDevice {
                key: key.to_string(),
                identity,
                epoch,
            })
            .is_err()
        {
            let mut s = self.inner.state.lock().unwrap();
            s.busy = false;
            if let Some(snapshot) = &mut s.snapshot {
                for d in &mut snapshot.devices {
                    if device_key(&d.identity) == key {
                        d.check = Check::state(CheckState::Stale);
                    }
                }
            }
            return Err("单设备检测请求未入队，请重试。".into());
        }
        self.inner.changed();
        Ok(())
    }
    pub fn report_notice(&self, notice: String, error: bool) {
        {
            let mut s = self.inner.state.lock().unwrap();
            s.notice = notice;
            s.error = error;
        }
        self.inner.changed();
    }
    pub fn connect(&self, key: &str, seen: &str, mode: ConnectionMode) -> Result<(), String> {
        if self.inner.stop.load(Ordering::SeqCst) || self.inner.exit_pending.load(Ordering::SeqCst)
        {
            return Err("程序正在退出。".into());
        }
        let (identity, epoch) = {
            let mut s = self.inner.state.lock().unwrap();
            if self.inner.stop.load(Ordering::SeqCst)
                || self.inner.exit_pending.load(Ordering::SeqCst)
            {
                return Err("程序正在退出。".into());
            }
            if s.busy || s.connect_pending {
                return Err("正在更新或连接，请稍候。".into());
            }
            let d = s
                .snapshot
                .as_ref()
                .and_then(|v| v.devices.iter().find(|d| device_key(&d.identity) == key))
                .ok_or("目标设备已消失，请刷新。")?;
            if identity_token(&d.identity) != seen {
                return Err("所见设备身份或地址已变化，请刷新后重新选择。".into());
            }
            if !d.online || d.identity.ip.is_none() || !network::allowed(d, &s.consent) {
                return Err("目标离线、地址无效或尚未单独授权检测。".into());
            }
            if s.config.devices.get(key).is_some_and(|d| d.hidden) {
                return Err("此设备已隐藏，请先在设置中恢复。".into());
            }
            let identity = d.identity.clone();
            s.connect_pending = true;
            s.notice = "正在核实网络、身份和最新配置，并现场复检…".into();
            s.error = false;
            (identity, self.inner.epoch.load(Ordering::SeqCst))
        };
        if self
            .tx
            .try_send(Action::Connect {
                identity,
                epoch,
                mode,
            })
            .is_err()
        {
            self.inner.state.lock().unwrap().connect_pending = false;
            return Err("连接请求未入队，请重试。".into());
        }
        self.inner.changed();
        Ok(())
    }
    pub fn trust_client(
        &self,
        path: String,
        tailscale: bool,
        confirmed: bool,
    ) -> Result<ViewState, String> {
        if !confirmed {
            return Err("须明确确认客户端来自可信官方来源。".into());
        }
        let client = clients::trust_selected(path.into())?;
        {
            let mut s = self.inner.state.lock().unwrap();
            let mut c = s.config.clone();
            if tailscale {
                c.clients.tailscale = Some(client);
            } else {
                c.clients.rustdesk = Some(client);
            }
            self.commit(&mut s, c)?;
        }
        self.refresh()?;
        Ok(self.view())
    }
    pub fn import(&self, text: String) -> Result<ViewState, String> {
        let transfer = import_preferences(&text)?;
        {
            let mut s = self.inner.state.lock().unwrap();
            let c = Configuration {
                version: 2,
                preferences: transfer.preferences,
                devices: transfer.devices,
                clients: s.config.clients.clone(),
            };
            self.commit(&mut s, c)?;
        }
        self.refresh()?;
        Ok(self.view())
    }
    pub fn export(&self) -> Result<(String, String), String> {
        let s = self.inner.state.lock().unwrap();
        self.inner.store.export(&s.config)
    }
    pub fn reset(&self, confirmed: bool) -> Result<ViewState, String> {
        if !confirmed {
            return Err("请先确认恢复偏好默认值。".into());
        }
        {
            let mut s = self.inner.state.lock().unwrap();
            let c = Configuration {
                clients: s.config.clients.clone(),
                ..Configuration::default()
            };
            self.commit(&mut s, c)?;
        }
        self.refresh()?;
        Ok(self.view())
    }
    pub fn set_visible(&self, visible: bool) {
        {
            let mut s = self.inner.state.lock().unwrap();
            s.visible = visible;
            if !visible && !s.config.preferences.policy.background_checks {
                self.inner.invalidate();
                self.inner.pending_refresh.fetch_and(2, Ordering::SeqCst);
                s.next_update = None;
                mark_stale(&mut s);
            }
        }
        if visible {
            let _ = self.queue_refresh(false);
        }
    }
    pub fn set_autostart_status(&self, enabled: bool) {
        self.inner.state.lock().unwrap().autostart_enabled = enabled;
        self.inner.changed();
    }
    pub fn clear_notifications(&self) {
        self.inner.state.lock().unwrap().notifications.clear();
        self.inner.changed();
    }
    pub fn prepare_exit(&self) {
        self.inner.exit_pending.store(true, Ordering::SeqCst);
        self.inner
            .cancel
            .lock()
            .unwrap()
            .store(true, Ordering::SeqCst);
        let mut s = self.inner.state.lock().unwrap();
        self.inner.invalidate();
        self.inner.pending_refresh.store(0, Ordering::SeqCst);
        s.connect_pending = false;
        s.next_update = None;
        mark_stale(&mut s);
    }
    pub fn cancel_exit(&self) {
        if self.inner.stop.load(Ordering::SeqCst) {
            return;
        }
        self.inner.exit_pending.store(false, Ordering::SeqCst);
        let _ = self.queue_refresh(false);
        self.inner.changed();
    }
    pub fn stop(&self) {
        self.inner.stop.store(true, Ordering::SeqCst);
        self.inner
            .cancel
            .lock()
            .unwrap()
            .store(true, Ordering::SeqCst);
        let _ = self.tx.try_send(Action::Stop);
    }
    pub fn shutdown(&self, timeout: Duration) -> bool {
        self.stop();
        self.inner.callback.lock().unwrap().take();
        let worker = self.thread.lock().unwrap().take();
        let Some(worker) = worker else {
            return true;
        };
        let deadline = Instant::now() + timeout;
        while !worker.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        if worker.is_finished() {
            let _ = worker.join();
            true
        } else {
            false
        }
    }
    pub fn close_behavior(&self) -> CloseBehavior {
        self.inner
            .state
            .lock()
            .unwrap()
            .config
            .preferences
            .close_behavior
    }
    pub fn launch_mode(&self) -> LaunchMode {
        self.inner
            .state
            .lock()
            .unwrap()
            .config
            .preferences
            .launch_mode
    }
}
impl Drop for Backend {
    fn drop(&mut self) {
        self.shutdown(Duration::from_secs(2));
    }
}
impl Inner {
    fn changed(&self) {
        let callback = self.callback.lock().unwrap().clone();
        if let Some(callback) = callback {
            callback();
        }
    }
    fn invalidate(&self) {
        let mut cancel = self.cancel.lock().unwrap();
        cancel.store(true, Ordering::SeqCst);
        *cancel = Arc::new(AtomicBool::new(false));
        self.epoch.fetch_add(1, Ordering::SeqCst);
    }
}
fn mark_stale(s: &mut State) {
    let consent = s.consent.clone();
    if let Some(snapshot) = &mut s.snapshot {
        for d in &mut snapshot.devices {
            if d.online && network::allowed(d, &consent) {
                d.check = Check::state(CheckState::Stale);
            } else if !d.identity.own && !network::allowed(d, &consent) && d.online {
                d.check = Check::state(CheckState::Unselected);
            }
        }
    }
}
fn check_revision(s: &State, revision: u64) -> Result<(), String> {
    if s.revision != revision {
        return Err("偏好已被其他操作更新，请重试当前更改。".into());
    }
    Ok(())
}

fn actor_loop(inner: Arc<Inner>, rx: Receiver<Action>) {
    let mut due = Instant::now();
    let mut cooldown = BTreeMap::<String, Instant>::new();
    loop {
        if inner.stop.load(Ordering::SeqCst) {
            break;
        }
        let action = match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(v) => v,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if Instant::now() < due && inner.pending_refresh.load(Ordering::SeqCst) == 0 {
                    continue;
                }
                Action::Refresh
            }
        };
        if inner.exit_pending.load(Ordering::SeqCst) && !matches!(action, Action::Stop) {
            continue;
        }
        match action {
            Action::Stop => break,
            Action::Discover { manual } => {
                {
                    inner.state.lock().unwrap().busy = true;
                }
                inner.changed();
                let found = inner.services.discover(&inner.stop);
                if inner.stop.load(Ordering::SeqCst) {
                    break;
                }
                let mut s = inner.state.lock().unwrap();
                let mut c = s.config.clone();
                if manual {
                    if c.clients
                        .tailscale
                        .as_ref()
                        .is_none_or(|v| v.guard().is_err())
                    {
                        c.clients.tailscale = found.tailscale.or(c.clients.tailscale);
                    }
                    if c.clients
                        .rustdesk
                        .as_ref()
                        .is_none_or(|v| v.guard().is_err())
                    {
                        c.clients.rustdesk = found.rustdesk.or(c.clients.rustdesk);
                    }
                } else {
                    c.clients.tailscale = c.clients.tailscale.or(found.tailscale);
                    c.clients.rustdesk = c.clients.rustdesk.or(found.rustdesk);
                }
                if c.clients != s.config.clients {
                    if let Err(error) = inner.store.save(&c) {
                        s.notice = error;
                        s.error = true;
                        s.busy = false;
                        drop(s);
                        inner.changed();
                        due = next_due(&inner);
                        continue;
                    }
                    s.config = c;
                    s.revision += 1;
                    inner.invalidate();
                    mark_stale(&mut s);
                }
                let paused = !s.visible && !s.config.preferences.policy.background_checks;
                s.busy = false;
                drop(s);
                if !paused {
                    let result = refresh_inner(&inner, false);
                    finish(&inner, result);
                }
                due = next_due(&inner);
            }
            Action::Refresh => {
                let pending = inner.pending_refresh.swap(0, Ordering::SeqCst);
                if pending == 0 && Instant::now() < due {
                    continue;
                }
                let paused = {
                    let s = inner.state.lock().unwrap();
                    !s.visible && !s.config.preferences.policy.background_checks
                };
                if paused && pending & 2 == 0 {
                    due = next_due(&inner);
                    continue;
                }
                let result = refresh_inner(&inner, pending & 2 != 0);
                finish(&inner, result);
                due = next_due(&inner);
            }
            Action::ProbeDevice {
                key,
                identity,
                epoch,
            } => {
                let result = probe_device_inner(&inner, &key, &identity, epoch);
                let mut s = inner.state.lock().unwrap();
                s.busy = false;
                if let Err(error) = result {
                    s.notice = error;
                    s.error = true;
                    if let Some(snapshot) = &mut s.snapshot {
                        for d in &mut snapshot.devices {
                            if device_key(&d.identity) == key {
                                d.check = Check::state(CheckState::Stale);
                            }
                        }
                    }
                }
                drop(s);
                inner.changed();
            }
            Action::Connect {
                identity,
                epoch,
                mode,
            } => {
                let key = format!("{}:{}", device_key(&identity), mode.flag());
                let result = if cooldown
                    .get(&key)
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(10))
                {
                    Err("刚刚已启动此操作，请查看 RustDesk；10 秒内不重复启动。".into())
                } else {
                    connect_inner(&inner, &identity, epoch, mode)
                };
                if result.is_ok() {
                    cooldown.insert(key, Instant::now());
                }
                let mut s = inner.state.lock().unwrap();
                s.busy = false;
                s.connect_pending = false;
                match result {
                    Ok(()) => {
                        s.notice="已唤起 RustDesk；密码和授权在客户端中完成。端口通过不代表认证或远控成功。".into();
                        s.error = false;
                    }
                    Err(error) => {
                        s.notice = error;
                        s.error = true;
                        if let Some(snapshot) = &mut s.snapshot {
                            for d in &mut snapshot.devices {
                                if device_key(&d.identity) == device_key(&identity) {
                                    d.check = Check::state(CheckState::Stale);
                                }
                            }
                        }
                        inner.pending_refresh.fetch_or(1, Ordering::SeqCst);
                    }
                }
                drop(s);
                inner.changed();
            }
        }
    }
}
fn next_due(inner: &Inner) -> Instant {
    let mut s = inner.state.lock().unwrap();
    let interval = s.config.preferences.policy.interval_seconds;
    s.next_update = if inner.exit_pending.load(Ordering::SeqCst)
        || !s.visible && !s.config.preferences.policy.background_checks
    {
        None
    } else {
        Some(now_ms() + interval * 1000)
    };
    Instant::now() + Duration::from_secs(interval)
}
fn finish(inner: &Inner, result: Result<(), String>) {
    let mut s = inner.state.lock().unwrap();
    s.busy = false;
    if let Err(error) = result {
        s.notice = error;
        s.error = true;
        mark_stale(&mut s);
    }
    drop(s);
    inner.changed();
}
fn refresh_inner(inner: &Inner, manual: bool) -> Result<(), String> {
    let (config, consent, previous, epoch, cancel) = {
        let mut s = inner.state.lock().unwrap();
        if !manual && !s.visible && !s.config.preferences.policy.background_checks {
            return Ok(());
        }
        s.busy = true;
        (
            s.config.clone(),
            s.consent.clone(),
            s.snapshot.clone(),
            inner.epoch.load(Ordering::SeqCst),
            inner.cancel.lock().unwrap().clone(),
        )
    };
    inner.changed();
    ensure_round(inner, epoch, &cancel)?;
    let mut snapshot = inner.services.status(&config.clients, &cancel)?;
    ensure_round(inner, epoch, &cancel)?;
    let network_changed = previous
        .as_ref()
        .is_some_and(|p| p.network != snapshot.network);
    let consent = if network_changed {
        BTreeSet::new()
    } else {
        consent
    };
    for d in &mut snapshot.devices {
        if d.online && d.identity.ip.is_some() && network::allowed(d, &consent) {
            d.check = Check::state(CheckState::Checking);
        }
    }
    {
        let mut s = inner.state.lock().unwrap();
        if inner.epoch.load(Ordering::SeqCst) != epoch {
            return Err("设置已更改，本轮结果失效。".into());
        }
        s.snapshot = Some(snapshot.clone());
        if network_changed {
            s.consent.clear();
        }
    }
    inner.changed();
    let targets: Vec<_> = snapshot
        .devices
        .iter()
        .filter(|d| d.check.state == CheckState::Checking)
        .collect();
    let checks = Mutex::new(BTreeMap::<String, Check>::new());
    for (index, batch) in targets.chunks(4).enumerate() {
        ensure_round(inner, epoch, &cancel)?;
        if index > 0 {
            let fresh = inner.services.status(&config.clients, &cancel)?;
            ensure_round(inner, epoch, &cancel)?;
            if fresh.network != snapshot.network {
                clear_consent(inner);
                return Err("检测期间网络已切换，已停止后续设备检查。".into());
            }
            for device in batch {
                network::confirm(&fresh, &device.identity, &consent)?;
            }
        }
        thread::scope(|scope| {
            for device in batch {
                let checks = &checks;
                let policy = config.effective_policy(&device_key(&device.identity));
                let cancel = &cancel;
                scope.spawn(move || {
                    if ensure_round(inner, epoch, cancel).is_err() {
                        return;
                    }
                    let check = inner
                        .services
                        .probe(device.identity.ip.unwrap(), &policy, cancel);
                    checks
                        .lock()
                        .unwrap()
                        .insert(network::consent_key(&device.identity), check);
                });
            }
        });
    }
    ensure_round(inner, epoch, &cancel)?;
    let mut latest = inner.services.status(&config.clients, &cancel)?;
    ensure_round(inner, epoch, &cancel)?;
    if latest.network != snapshot.network {
        clear_consent(inner);
        return Err("检测期间网络已切换，旧结果已丢弃，请刷新。".into());
    }
    let checks = checks.into_inner().unwrap();
    for d in &mut latest.devices {
        if d.online
            && network::allowed(d, &consent)
            && let Some(check) = checks.get(&network::consent_key(&d.identity))
        {
            d.check = check.clone();
        }
    }
    let mut s = inner.state.lock().unwrap();
    if inner.epoch.load(Ordering::SeqCst) != epoch || inner.stop.load(Ordering::SeqCst) {
        return Err("设置已改变或正在退出，本轮结果已丢弃。".into());
    }
    let notification_settings = s.config.preferences.notifications.clone();
    if !notification_settings.do_not_disturb
        && let Some(old) = previous
        && old.network == latest.network
    {
        for device in &latest.devices {
            if let Some(prior) = old
                .devices
                .iter()
                .find(|d| d.identity.id == device.identity.id)
                && prior.online != device.online
                && ((device.online && notification_settings.online)
                    || (!device.online && notification_settings.offline))
            {
                s.notifications.push(Notice {
                    at: now_ms(),
                    text: format!(
                        "{} 已{}",
                        device.name,
                        if device.online { "上线" } else { "离线" }
                    ),
                });
            }
        }
        if s.notifications.len() > 50 {
            let drop_count = s.notifications.len() - 50;
            s.notifications.drain(0..drop_count);
        }
    }
    if s.snapshot
        .as_ref()
        .is_some_and(|old| old.network != latest.network)
    {
        s.consent.clear();
    }
    s.snapshot = Some(latest);
    s.checked_epoch = epoch;
    s.rounds += 1;
    s.last_update = Some(now_ms());
    s.error = false;
    Ok(())
}
fn probe_device_inner(
    inner: &Inner,
    key: &str,
    identity: &Identity,
    epoch: u64,
) -> Result<(), String> {
    let (config, consent, cancel) = {
        let s = inner.state.lock().unwrap();
        (
            s.config.clone(),
            s.consent.clone(),
            inner.cancel.lock().unwrap().clone(),
        )
    };
    ensure_round(inner, epoch, &cancel)?;
    config.validate()?;
    let snapshot = inner.services.status(&config.clients, &cancel)?;
    ensure_round(inner, epoch, &cancel)?;
    if snapshot.network != identity.network {
        clear_consent(inner);
        return Err("检测期间网络或账户已变化，已清除本次共享许可，请刷新。".into());
    }
    let device = network::confirm(&snapshot, identity, &consent)?;
    let ip = device.identity.ip.unwrap();
    let policy = config.effective_policy(key);
    ensure_round(inner, epoch, &cancel)?;
    let check = inner.services.probe(ip, &policy, &cancel);
    ensure_round(inner, epoch, &cancel)?;
    let latest = inner.services.status(&config.clients, &cancel)?;
    ensure_round(inner, epoch, &cancel)?;
    if latest.network != identity.network {
        clear_consent(inner);
        return Err("检测期间网络或账户已变化，旧结果已丢弃，请刷新。".into());
    }
    let confirmed = network::confirm(&latest, identity, &consent)?;
    let mut s = inner.state.lock().unwrap();
    ensure_epoch(inner, epoch)?;
    if s.config.devices.get(key).is_some_and(|p| p.hidden) {
        return Err("目标已被隐藏，单设备检测结果已丢弃。".into());
    }
    if let Some(current) = &mut s.snapshot
        && let Some(target) = current
            .devices
            .iter_mut()
            .find(|d| device_key(&d.identity) == key)
    {
        target.name = confirmed.name.clone();
        target.dns_name = confirmed.dns_name.clone();
        target.os = confirmed.os.clone();
        target.online = confirmed.online;
        target.link_mode = confirmed.link_mode;
        target.relay = confirmed.relay.clone();
        target.last_seen = confirmed.last_seen.clone();
        target.check = check;
    }
    s.checked_epoch = epoch;
    s.last_update = Some(now_ms());
    s.error = false;
    Ok(())
}
fn connect_inner(
    inner: &Inner,
    identity: &Identity,
    epoch: u64,
    mode: ConnectionMode,
) -> Result<(), String> {
    let (config, consent, cached, cancel) = {
        let s = inner.state.lock().unwrap();
        let cached = s
            .snapshot
            .as_ref()
            .and_then(|v| v.devices.iter().find(|d| d.identity == *identity))
            .map(|d| d.check.clone());
        (
            s.config.clone(),
            s.consent.clone(),
            if s.checked_epoch == epoch {
                cached
            } else {
                None
            },
            inner.cancel.lock().unwrap().clone(),
        )
    };
    ensure_epoch(inner, epoch)?;
    config.validate()?;
    ensure_round(inner, epoch, &cancel)?;
    let snapshot = inner.services.status(&config.clients, &cancel)?;
    ensure_round(inner, epoch, &cancel)?;
    if snapshot.network != identity.network {
        clear_consent(inner);
        return Err("当前网络或账户已变化，已清除本次共享许可并阻止连接。".into());
    }
    let device = network::confirm(&snapshot, identity, &consent)?;
    let ip = device.identity.ip.unwrap();
    let key = device_key(identity);
    let policy = config.effective_policy(&key);
    let use_cache = !policy.recheck_before_connect
        && cached.as_ref().is_some_and(|c| {
            c.state == CheckState::Reachable
                && c.fresh_for(Duration::from_secs(policy.interval_seconds.min(15)))
        });
    if !use_cache {
        ensure_round(inner, epoch, &cancel)?;
        let check = inner.services.probe(ip, &policy, &cancel);
        ensure_round(inner, epoch, &cancel)?;
        if check.state != CheckState::Reachable {
            return Err(format!(
                "现场复检：{}，已阻止调用。请检查远端直接 IP 访问、TCP {} 和网络访问规则。",
                check.state.label(),
                policy.port
            ));
        }
    }
    ensure_round(inner, epoch, &cancel)?;
    let final_snapshot = inner.services.status(&config.clients, &cancel)?;
    ensure_round(inner, epoch, &cancel)?;
    if final_snapshot.network != identity.network {
        clear_consent(inner);
        return Err("复检期间网络或账户变化，已清除本次共享许可并阻止连接。".into());
    }
    network::confirm(&final_snapshot, identity, &consent)?;
    // 与设置保存互斥，保证最终检查和启动使用同一份最新策略及可信客户端。
    let current = inner.state.lock().unwrap();
    ensure_epoch(inner, epoch)?;
    if current
        .config
        .devices
        .get(&key)
        .is_some_and(|p| p.hidden)
    {
        return Err("目标已被隐藏，已阻止连接。".into());
    }
    if current.config.effective_port(&key) != policy.port {
        return Err("目标端口配置已变化，已阻止连接，请重试。".into());
    }
    inner
        .services
        .launch(&config.clients, ip, &policy, mode, &cancel)
}
fn ensure_epoch(inner: &Inner, epoch: u64) -> Result<(), String> {
    if inner.stop.load(Ordering::SeqCst)
        || inner.exit_pending.load(Ordering::SeqCst)
        || inner.epoch.load(Ordering::SeqCst) != epoch
    {
        return Err("配置已改变或正在退出，已阻止连接，请重新选择。".into());
    }
    Ok(())
}
fn ensure_round(inner: &Inner, epoch: u64, cancel: &AtomicBool) -> Result<(), String> {
    ensure_epoch(inner, epoch)?;
    if cancel.load(Ordering::SeqCst) {
        return Err("本轮已取消，旧状态不会继续检测或覆盖。".into());
    }
    Ok(())
}
fn clear_consent(inner: &Inner) {
    let mut s = inner.state.lock().unwrap();
    s.consent.clear();
    inner.invalidate();
    mark_stale(&mut s);
}
