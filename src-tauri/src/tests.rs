use crate::{
    clients::{Client, Clients},
    engine::{Backend, Services, probe_address},
    model::{
        ConnectionMode, DevicePreference, Policy, Preferences, TransferConfiguration, ViewState,
        device_key,
    },
    network::{Check, CheckState, Snapshot, parse_status},
    storage::Store,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs,
    net::{IpAddr, TcpListener},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

// 每个测试独占新目录，保留运行证据，不触碰用户配置或旧版目录。
fn test_dir() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("evidence");
    fs::create_dir_all(&root).unwrap();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = root.join(format!(
        "backend-{}-{stamp}-{}",
        std::process::id(),
        NEXT.fetch_add(1, SeqCst)
    ));
    fs::create_dir(&dir).unwrap();
    dir
}

fn status_json(count: usize) -> Value {
    let mut raw = json!({
        "BackendState": "Running",
        "Self": {"ID": "local", "UserID": 7, "TailscaleIPs": ["100.64.0.1"]},
        "CurrentTailnet": {"Name": "lab", "StableID": "net-A", "MagicDNSSuffix": "lab.test"},
        "Peer": {}
    });
    for i in 1..=count {
        raw["Peer"][format!("peer-{i}")] = json!({
            "ID": format!("node-{i}"), "PublicKey": format!("nodekey:{i:064x}"), "UserID": 7,
            "Online": true, "HostName": format!("host-{i}"), "OS": "windows",
            "TailscaleIPs": [format!("100.64.1.{i}")]
        });
    }
    raw
}

fn parse(raw: &Value) -> Snapshot {
    parse_status(&serde_json::to_vec(raw).unwrap()).unwrap()
}

// 所有设备地址仅作参数传递。状态、端口结果及启动请求都在进程内模拟。
struct Fake {
    snapshot: Snapshot,
    replies: Mutex<VecDeque<Snapshot>>,
    status_at_probe_count: Mutex<Vec<usize>>,
    probes: Mutex<Vec<(IpAddr, Policy, Instant)>>,
    launches: Mutex<Vec<(IpAddr, Policy, ConnectionMode)>>,
    result: Mutex<(CheckState, Duration)>,
    discoveries: AtomicUsize,
    hold: AtomicBool,
    active: AtomicUsize,
    peak: AtomicUsize,
}

impl Fake {
    fn new(raw: &Value) -> Arc<Self> {
        Arc::new(Self {
            snapshot: parse(raw),
            replies: Mutex::default(),
            status_at_probe_count: Mutex::default(),
            probes: Mutex::default(),
            launches: Mutex::default(),
            result: Mutex::new((CheckState::Reachable, Duration::ZERO)),
            discoveries: AtomicUsize::new(0),
            hold: AtomicBool::new(false),
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
        })
    }

    fn probe_count(&self) -> usize {
        self.probes.lock().unwrap().len()
    }

    fn reply_twice(&self, snapshot: Snapshot) {
        self.replies
            .lock()
            .unwrap()
            .extend([snapshot.clone(), snapshot]);
    }
}

impl Services for Fake {
    fn discover(&self, _: &AtomicBool) -> Clients {
        self.discoveries.fetch_add(1, SeqCst);
        Clients::default()
    }

    fn status(&self, _: &Clients, _: &AtomicBool) -> Result<Snapshot, String> {
        self.status_at_probe_count
            .lock()
            .unwrap()
            .push(self.probe_count());
        Ok(self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| self.snapshot.clone()))
    }

    fn probe(&self, ip: IpAddr, policy: &Policy, stop: &AtomicBool) -> Check {
        // 即使取消时得到成功结果，后端也必须丢弃旧策略下的结果。
        let (state, age) = self.result.lock().unwrap().clone();
        self.probes
            .lock()
            .unwrap()
            .push((ip, policy.clone(), Instant::now()));
        let active = self.active.fetch_add(1, SeqCst) + 1;
        self.peak.fetch_max(active, SeqCst);
        let start = Instant::now();
        while self.hold.load(SeqCst)
            && !stop.load(SeqCst)
            && start.elapsed() < Duration::from_secs(10)
        {
            thread::sleep(Duration::from_millis(2));
        }
        self.active.fetch_sub(1, SeqCst);
        Check {
            state,
            at: Some(SystemTime::now() - age),
            elapsed: start.elapsed(),
            attempts: 1,
        }
    }

    fn launch(
        &self,
        _: &Clients,
        ip: IpAddr,
        policy: &Policy,
        mode: ConnectionMode,
        _: &AtomicBool,
    ) -> Result<(), String> {
        self.launches
            .lock()
            .unwrap()
            .push((ip, policy.clone(), mode));
        Ok(())
    }
}

fn wait_for(mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < Duration::from_secs(5), "等待后台任务超时");
        thread::sleep(Duration::from_millis(3));
    }
}

fn round(backend: &Backend, expected: u64) -> ViewState {
    wait_for(|| {
        let v = backend.view();
        v.rounds >= expected && !v.busy
    });
    backend.view()
}

fn start(fake: &Arc<Fake>, policy: Policy) -> Backend {
    let mut loaded = Store::load(&test_dir(), None);
    loaded.config.preferences.policy = policy;
    Backend::new(loaded, fake.clone(), false)
}

fn ready(fake: &Arc<Fake>) -> Backend {
    let backend = start(fake, Policy::default());
    round(&backend, 1);
    backend
}

fn connect(backend: &Backend, mode: ConnectionMode) -> ViewState {
    let target = &backend.view().devices[0];
    backend
        .connect(&target.key, &target.identity_token, mode)
        .unwrap();
    wait_for(|| !backend.view().busy);
    backend.view()
}

#[test]
fn policy_and_preferences_enforce_both_boundaries() {
    let policy = Policy::default();
    assert_eq!(
        (
            policy.interval_seconds,
            policy.timeout_ms,
            policy.retries,
            policy.port
        ),
        (30, 1500, 1, 21118)
    );
    assert!(policy.recheck_before_connect);
    for (field, low, high) in [
        ("intervalSeconds", 5, 3600),
        ("timeoutMs", 200, 10000),
        ("retries", 0, 2),
        ("port", 1, 65535),
        ("radius", 0, 24),
        ("fontSize", 12, 20),
        ("panelOpacity", 86, 100),
    ] {
        for n in [low - 1, low, high, high + 1] {
            let mut prefs = serde_json::to_value(Preferences::default()).unwrap();
            if prefs["policy"].get(field).is_some() {
                prefs["policy"][field] = json!(n);
            } else {
                prefs[field] = json!(n);
            }
            let valid =
                serde_json::from_value::<Preferences>(prefs).is_ok_and(|p| p.validate().is_ok());
            assert_eq!(valid, (low..=high).contains(&n), "{field}={n}");
        }
    }
    for color in ["1234567", "#123", "#zzzzzz", "#12345678"] {
        assert!(
            Preferences {
                accent: color.into(),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
    }
    assert!(
        Preferences {
            preset: "unknown".into(),
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    for pref in [
        DevicePreference {
            alias: "字".repeat(81),
            ..Default::default()
        },
        DevicePreference {
            group: "组".repeat(33),
            ..Default::default()
        },
        DevicePreference {
            alias: "换\n行".into(),
            ..Default::default()
        },
        DevicePreference {
            icon: "path.exe".into(),
            ..Default::default()
        },
    ] {
        assert!(pref.validate().is_err());
    }
}

#[test]
fn edits_survive_restart_and_stale_revisions_cannot_clobber_them() {
    let dir = test_dir();
    let fake = Fake::new(&status_json(1));
    let backend = Backend::new(Store::load(&dir, None), fake.clone(), false);
    let initial = round(&backend, 1);
    let key = initial.devices[0].key.clone();
    let device = DevicePreference {
        alias: "工作站".into(),
        group: "实验室".into(),
        icon: "desktop".into(),
        favorite: true,
        pinned: true,
        hidden: true,
        port: None,
    };
    let edited = backend
        .save_device(key.clone(), device.clone(), initial.config_revision)
        .unwrap();
    assert!(
        backend
            .save_preferences(Preferences::default(), initial.config_revision)
            .is_err()
    );
    assert!(
        backend
            .save_device("v2:unknown".into(), device.clone(), edited.config_revision)
            .is_err()
    );
    let mut prefs = edited.preferences;
    prefs.accent = "#8a43c1".into();
    prefs.fields.ip = false;
    prefs.notifications.online = true;
    backend
        .save_preferences(prefs.clone(), edited.config_revision)
        .unwrap();
    assert!(
        backend
            .connect(
                &key,
                &initial.devices[0].identity_token,
                ConnectionMode::Remote
            )
            .is_err()
    );
    drop(backend);

    let mut renewed = status_json(1);
    renewed["Peer"]["peer-1"]["TailscaleIPs"] = json!(["100.64.2.1"]);
    renewed["Peer"]["peer-1"]["PublicKey"] = json!("new-key");
    let backend = Backend::new(Store::load(&dir, None), Fake::new(&renewed), false);
    let restored = round(&backend, 1);
    assert_eq!(restored.preferences, prefs);
    assert_eq!(restored.devices[0].key, key);
    assert_eq!(restored.devices[0].preference, device);
}

#[test]
fn corrupt_original_is_preserved_across_recovery_and_restart() {
    let dir = test_dir();
    let primary = dir.join("settings.json");
    let corrupt = b"{\"preferences\":";
    fs::write(&primary, corrupt).unwrap();
    let loaded = Store::load(&dir, None);
    assert!(!loaded.notice.is_empty());
    assert_eq!(loaded.store.path, dir.join("settings.recovered.json"));
    let backend = Backend::new(loaded, Fake::new(&status_json(0)), false);
    let mut view = round(&backend, 1);
    view.preferences.radius = 19;
    backend
        .save_preferences(view.preferences, view.config_revision)
        .unwrap();
    drop(backend);
    assert_eq!(fs::read(&primary).unwrap(), corrupt);
    assert_eq!(Store::load(&dir, None).config.preferences.radius, 19);
}

fn fixture_client(dir: &Path, file_name: &str) -> Client {
    let path = dir.join(file_name);
    let bytes = b"TailProbe test data only - not an executable";
    fs::write(&path, bytes).unwrap();
    Client {
        path,
        sha256: format!("{:x}", Sha256::digest(bytes)),
        trust: "用户明确选择并信任".into(),
    }
}

#[test]
fn legacy_migration_checks_fingerprints_but_never_writes_to_legacy() {
    let dir = test_dir();
    let legacy = dir.join("TailDesk.settings.json");
    let clients = Clients {
        tailscale: Some(fixture_client(&dir, "test-tailscale.exe")),
        rustdesk: Some(fixture_client(&dir, "test-rustdesk.exe")),
    };
    let original = serde_json::to_vec_pretty(&clients).unwrap();
    fs::write(&legacy, &original).unwrap();
    let assert_pending = |migrated: &Clients| {
        for (old, new) in [
            (&clients.tailscale, &migrated.tailscale),
            (&clients.rustdesk, &migrated.rustdesk),
        ] {
            let old = old.as_ref().unwrap();
            let new = new.as_ref().unwrap();
            assert_eq!(new.path, old.path);
            assert_eq!(new.sha256, old.sha256);
            assert_ne!(new.trust, old.trust);
            assert!(new.guard().is_err());
        }
    };
    let unsigned = Store::load(&dir, Some(&legacy));
    assert_pending(&unsigned.config.clients);
    assert!(!unsigned.store.path.exists());
    fs::write(&clients.rustdesk.as_ref().unwrap().path, b"changed").unwrap();
    let changed = Store::load(&dir, Some(&legacy));
    assert_pending(&changed.config.clients);
    changed.store.save(&changed.config).unwrap();
    assert_pending(&Store::load(&dir, None).config.clients);
    assert_eq!(fs::read(&legacy).unwrap(), original);
}

#[test]
fn transfer_rejects_sensitive_or_unknown_fields_and_preserves_local_trust() {
    let dir = test_dir();
    let mut loaded = Store::load(&dir, None);
    let client = fixture_client(&dir, "local-only.exe");
    loaded.config.clients.rustdesk = Some(client.clone());
    let fake = Fake::new(&status_json(1));
    let backend = Backend::new(loaded, fake, true);
    let v = round(&backend, 1);
    let key = &v.devices[0].key;
    let saved = backend
        .save_device(
            key.clone(),
            DevicePreference {
                alias: "测试设备".into(),
                ..Default::default()
            },
            v.config_revision,
        )
        .unwrap();
    let (path, exported) = backend.export().unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), exported);
    assert!(!exported.contains("local-only.exe"));
    assert!(!exported.contains(&client.sha256));
    let mut data: Value = serde_json::from_str(&exported).unwrap();
    assert_eq!(data.as_object().unwrap().len(), 3);
    assert_eq!(data["version"], 2);
    assert_eq!(data["devices"][key]["alias"], "测试设备");
    for field in [
        "credentials",
        "password",
        "clients",
        "path",
        "hash",
        "sha256",
        "autostart",
        "autostartEnabled",
    ] {
        assert!(!exported.contains(&format!("\"{field}\"")));
        for location in [
            "",
            "/preferences",
            "/preferences/policy",
            &format!("/devices/{key}"),
        ] {
            let mut invalid = data.clone();
            invalid.pointer_mut(location).unwrap()[field] = json!(true);
            assert!(
                backend.import(invalid.to_string()).is_err(),
                "{location}/{field}"
            );
        }
    }
    for (path, value) in [
        ("/version", json!(1)),
        ("/preferences/policy/port", json!(0)),
        ("/devices", json!({"v2:short": {}})),
        ("/devices", json!({(format!("v2:{}", "A".repeat(64))): {}})),
    ] {
        let mut invalid = data.clone();
        *invalid.pointer_mut(path).unwrap() = value;
        assert!(backend.import(invalid.to_string()).is_err());
    }
    assert!(
        backend
            .import(format!("{exported}{}", " ".repeat(1024 * 1024)))
            .is_err()
    );
    assert_eq!(backend.view().config_revision, saved.config_revision);
    data["preferences"]["fontSize"] = json!(18);
    let imported = backend.import(data.to_string()).unwrap();
    assert_eq!(imported.preferences.font_size, 18);
    assert!(imported.autostart_enabled);
    assert_eq!(
        Store::load(&dir, None).config.clients.rustdesk,
        Some(client)
    );
}

#[test]
fn oversized_pretty_output_never_replaces_a_readable_configuration() {
    const MIB: usize = 1024 * 1024;
    let dir = test_dir();
    let mut loaded = Store::load(&dir, None);
    let mut merged = loaded.config.clone();
    let device = DevicePreference {
        alias: "🖥".repeat(80),
        group: "📂".repeat(32),
        ..Default::default()
    };
    for i in 0..1000 {
        merged
            .devices
            .insert(format!("v2:{i:064x}"), device.clone());
    }
    let transfer = TransferConfiguration::from(&merged);
    transfer.validate().unwrap();
    let input = serde_json::to_string(&transfer).unwrap();
    assert!(input.len() < MIB);
    // 仅用合法的设备键不够填满 1 MiB，用本地客户端元数据把合并结果推到边界。
    let mut client = fixture_client(&dir, "size-test.exe");
    client.trust = "x".repeat(MIB - serde_json::to_vec(&merged).unwrap().len() - 2048);
    loaded.config.clients.tailscale = Some(client);
    merged.clients = loaded.config.clients.clone();
    assert!(serde_json::to_vec(&merged).unwrap().len() <= MIB);
    assert!(serde_json::to_vec_pretty(&merged).unwrap().len() > MIB);
    loaded.store.save(&loaded.config).unwrap();
    let path = loaded.store.path.clone();
    let original = fs::read(&path).unwrap();
    assert!(loaded.store.save(&merged).is_err());
    assert_eq!(fs::read(&path).unwrap(), original);
    let backend = Backend::new(loaded, Fake::new(&status_json(0)), false);
    let before = round(&backend, 1);
    assert!(backend.import(input).is_err());
    assert_eq!(backend.view().config_revision, before.config_revision);
    drop(backend);
    assert_eq!(fs::read(&path).unwrap(), original);
    let restored = Store::load(&dir, None);
    assert_eq!(restored.store.path, path);
    assert!(restored.config.devices.is_empty());
}

#[test]
fn device_key_partitions_network_node_and_owner_but_not_ephemeral_attributes() {
    let key = |raw: &Value| device_key(&parse(raw).devices[0].identity);
    let original = status_json(1);
    for (path, value, same_key) in [
        ("/CurrentTailnet/StableID", json!("net-B"), false),
        ("/Peer/peer-1/ID", json!("node-2"), false),
        ("/Peer/peer-1/UserID", json!(99), false),
        ("/CurrentTailnet/Name", json!("renamed"), true),
        ("/Peer/peer-1/TailscaleIPs", json!(["100.64.2.2"]), true),
        ("/Peer/peer-1/PublicKey", json!("rotated"), true),
        ("/Peer/peer-1/HostName", json!("renamed"), true),
    ] {
        let mut changed = original.clone();
        *changed.pointer_mut(path).unwrap() = value;
        assert_eq!(key(&original) == key(&changed), same_key, "{path}");
    }
}

#[test]
fn conflicting_ownership_keys_and_address_claims_are_never_probed() {
    let mut raw = status_json(6);
    raw["Peer"]["conflicting-tags"] = raw["Peer"]["peer-1"].clone();
    raw["Peer"]["conflicting-tags"]["Tags"] = json!(["tag:shared"]);
    raw["Peer"]["conflicting-sharer"] = raw["Peer"]["peer-2"].clone();
    raw["Peer"]["conflicting-sharer"]["AltSharerUserID"] = json!(8);
    raw["Peer"]["peer-4"]["PublicKey"] = raw["Peer"]["peer-3"]["PublicKey"].clone();
    raw["Peer"]["peer-6"]["Online"] = json!(false);
    raw["Peer"]["peer-6"]["TailscaleIPs"] = json!(["100.64.1.6", "100.64.1.5"]);
    let fake = Fake::new(&raw);
    let backend = ready(&fake);
    let view = backend.view();
    assert_eq!(fake.probe_count(), 0);
    assert!(view.devices.iter().all(|d| !d.online || d.ip.is_none()));
}

#[test]
fn only_explicitly_approved_shared_nodes_are_checked_and_policy_changes_revoke_consent() {
    let mut raw = status_json(6);
    raw["Peer"]["peer-1"]["UserID"] = json!(42);
    raw["Peer"]["peer-2"]["Tags"] = json!(["tag:lab"]);
    raw["Peer"]["peer-3"]["AltSharerUserID"] = json!(55);
    raw["Peer"]["peer-4"]["Online"] = json!(false);
    raw["Peer"]["peer-5"]["TailscaleIPs"] = json!(["192.168.0.1"]);
    raw["Peer"]["peer-6"]["TailscaleIPs"] = json!(["100.64.0.1"]);
    let fake = Fake::new(&raw);
    let backend = ready(&fake);
    let first = backend.view();
    assert_eq!(first.devices.len(), 5);
    assert_eq!(
        first
            .devices
            .iter()
            .filter(|d| d.state == CheckState::Unselected)
            .count(),
        3
    );
    assert_eq!(fake.probe_count(), 0);
    for d in &first.devices {
        assert!(
            backend
                .connect(&d.key, &d.identity_token, ConnectionMode::Remote)
                .is_err()
        );
    }
    let target = &first.devices[0];
    backend
        .authorize(&target.key, &target.identity_token, true)
        .unwrap();
    let authorized = round(&backend, 2);
    assert_eq!(authorized.devices[0].state, CheckState::Reachable);
    assert!(authorized.devices[0].authorized);
    assert_eq!(fake.probe_count(), 1);
    assert_eq!(fake.probes.lock().unwrap()[0].0.to_string(), "100.64.1.1");
    let mut prefs = authorized.preferences;
    prefs.policy.port = 30123;
    backend
        .save_preferences(prefs, authorized.config_revision)
        .unwrap();
    let revoked = round(&backend, 3);
    assert!(!revoked.devices[0].authorized);
    assert_eq!(revoked.devices[0].state, CheckState::Unselected);
    assert_eq!(fake.probe_count(), 1);
    assert!(fake.launches.lock().unwrap().is_empty());
}

#[test]
fn old_view_token_cannot_grant_access_or_connect_after_identity_changes() {
    let mut original = status_json(1);
    original["Peer"]["peer-1"]["UserID"] = json!(22);
    for (field, replacement) in [
        ("TailscaleIPs", json!(["100.64.2.1"])),
        ("PublicKey", json!("rotated")),
        ("AltSharerUserID", json!(91)),
        ("Tags", json!(["tag:shared"])),
    ] {
        let mut changed = original.clone();
        changed["Peer"]["peer-1"][field] = replacement;
        let fake = Fake::new(&changed);
        fake.reply_twice(parse(&original));
        fake.reply_twice(parse(&original));
        let backend = ready(&fake);
        let old = &backend.view().devices[0];
        backend
            .authorize(&old.key, &old.identity_token, true)
            .unwrap();
        assert!(round(&backend, 2).devices[0].authorized);
        backend.refresh().unwrap();
        let new = &round(&backend, 3).devices[0];
        assert_eq!(old.key, new.key);
        assert_ne!(old.identity_token, new.identity_token);
        assert!(!new.authorized);
        assert_eq!(fake.probe_count(), 1);
        assert!(
            backend
                .authorize(&old.key, &old.identity_token, true)
                .is_err()
        );
        backend
            .authorize(&new.key, &new.identity_token, true)
            .unwrap();
        assert!(round(&backend, 4).devices[0].authorized);
        assert!(
            backend
                .connect(&old.key, &old.identity_token, ConnectionMode::Remote)
                .is_err()
        );
        assert!(!connect(&backend, ConnectionMode::Remote).error);
        assert_eq!(fake.launches.lock().unwrap().len(), 1);
    }
}

#[test]
fn revoking_consent_cancels_in_flight_probe_and_discards_its_result() {
    let mut raw = status_json(1);
    raw["Peer"]["peer-1"]["UserID"] = json!(42);
    let fake = Fake::new(&raw);
    let backend = ready(&fake);
    let target = &backend.view().devices[0];
    fake.hold.store(true, SeqCst);
    backend
        .authorize(&target.key, &target.identity_token, true)
        .unwrap();
    wait_for(|| fake.active.load(SeqCst) == 1);
    backend
        .authorize(&target.key, &target.identity_token, false)
        .unwrap();
    wait_for(|| fake.active.load(SeqCst) == 0);
    let view = round(&backend, 2);
    assert!(!view.devices[0].authorized);
    assert_eq!(view.devices[0].state, CheckState::Unselected);
    assert_eq!(fake.probe_count(), 1);
    assert_eq!(*fake.status_at_probe_count.lock().unwrap(), [0, 0, 0, 1, 1]);
}

#[test]
fn either_identity_read_can_veto_launch_even_after_a_successful_probe() {
    let original = status_json(1);
    let fake = Fake::new(&original);
    let backend = ready(&fake);
    for (path, value) in [
        ("/CurrentTailnet/StableID", json!("net-B")),
        ("/Peer/peer-1/ID", json!("replacement")),
        ("/Peer/peer-1/TailscaleIPs", json!(["100.64.2.2"])),
        ("/Peer/peer-1/PublicKey", json!("rotated")),
        ("/Peer/peer-1/UserID", json!(99)),
        ("/Peer/peer-1/Online", json!(false)),
        ("/Peer", json!({})),
    ] {
        let mut changed = original.clone();
        *changed.pointer_mut(path).unwrap() = value;
        for after_probe in [false, true] {
            let before = fake.probe_count();
            if after_probe {
                fake.replies
                    .lock()
                    .unwrap()
                    .push_back(fake.snapshot.clone());
            }
            fake.replies.lock().unwrap().push_back(parse(&changed));
            let result = connect(&backend, ConnectionMode::Remote);
            assert!(result.error, "{path}, after_probe={after_probe}");
            assert_eq!(
                fake.probe_count(),
                before + usize::from(after_probe),
                "{path}"
            );
            assert!(fake.launches.lock().unwrap().is_empty());
        }
    }
}

#[test]
fn latest_policy_reaches_probe_and_both_launch_modes_with_per_mode_cooldown() {
    let fake = Fake::new(&status_json(1));
    let backend = ready(&fake);
    let mut v = backend.view();
    let policy = Policy {
        port: 30567,
        timeout_ms: 800,
        retries: 2,
        interval_seconds: 120,
        ..Default::default()
    };
    v.preferences.policy = policy.clone();
    backend
        .save_preferences(v.preferences, v.config_revision)
        .unwrap();
    round(&backend, 2);
    assert_eq!(ConnectionMode::Remote.flag(), "--connect");
    assert_eq!(ConnectionMode::Files.flag(), "--file-transfer");
    for mode in [ConnectionMode::Remote, ConnectionMode::Files] {
        assert!(!connect(&backend, mode).error);
        assert!(connect(&backend, mode).error);
    }
    let ip: IpAddr = "100.64.1.1".parse().unwrap();
    let probes = fake.probes.lock().unwrap();
    assert_eq!(probes.len(), 4);
    assert!(
        probes[1..]
            .iter()
            .all(|(target, p, _)| *target == ip && *p == policy)
    );
    assert_eq!(
        *fake.launches.lock().unwrap(),
        [
            (ip, policy.clone(), ConnectionMode::Remote),
            (ip, policy, ConnectionMode::Files),
        ]
    );
}

#[test]
fn failed_live_check_invalidates_only_its_target_before_automatic_refresh() {
    let fake = Fake::new(&status_json(2));
    let backend = Arc::new(ready(&fake));
    let initial = backend.view();
    assert!(
        initial
            .devices
            .iter()
            .all(|d| d.state == CheckState::Reachable)
    );
    // 在连接失败的事件中取快照，避免随后自动预检覆盖失败现场。
    let weak = Arc::downgrade(&backend);
    let (tx, rx) = std::sync::mpsc::channel();
    backend.set_callback(Arc::new(move || {
        if let Some(view) = weak.upgrade().map(|b| b.view())
            && view.error
            && !view.busy
        {
            let _ = tx.send(view);
        }
    }));
    *fake.result.lock().unwrap() = (CheckState::Refused, Duration::ZERO);
    let target = &initial.devices[0];
    backend
        .connect(&target.key, &target.identity_token, ConnectionMode::Remote)
        .unwrap();
    let failed = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(failed.rounds, initial.rounds);
    assert_eq!(failed.devices[0].state, CheckState::Stale);
    assert_eq!(failed.devices[1].state, CheckState::Reachable);
    assert!(fake.launches.lock().unwrap().is_empty());
}

#[test]
fn failed_live_check_blocks_both_modes_without_starting_cooldown() {
    let fake = Fake::new(&status_json(1));
    let backend = ready(&fake);
    for state in [CheckState::Refused, CheckState::Timeout, CheckState::Failed] {
        *fake.result.lock().unwrap() = (state, Duration::ZERO);
        for mode in [ConnectionMode::Remote, ConnectionMode::Files] {
            assert!(connect(&backend, mode).error);
        }
    }
    assert_eq!(fake.probe_count(), 7);
    assert!(fake.launches.lock().unwrap().is_empty());
    println!("模拟现场复检：Refused、Timeout、Failed 均阻止远控与文件传输");
    *fake.result.lock().unwrap() = (CheckState::Reachable, Duration::ZERO);
    assert!(!connect(&backend, ConnectionMode::Remote).error);
}

#[test]
fn optional_cache_reuses_only_recent_successes_and_always_rechecks_identity() {
    for (interval, age, state, use_cache) in [
        (30, 1, CheckState::Reachable, true),
        (30, 16, CheckState::Reachable, false),
        (5, 6, CheckState::Reachable, false),
        (30, 1, CheckState::Refused, false),
    ] {
        let fake = Fake::new(&status_json(1));
        *fake.result.lock().unwrap() = (state, Duration::from_secs(age));
        let backend = start(
            &fake,
            Policy {
                interval_seconds: interval,
                recheck_before_connect: false,
                ..Default::default()
            },
        );
        round(&backend, 1);
        *fake.result.lock().unwrap() = (CheckState::Reachable, Duration::ZERO);
        assert!(!connect(&backend, ConnectionMode::Remote).error);
        assert_eq!(fake.probe_count(), if use_cache { 1 } else { 2 });
        assert_eq!(fake.status_at_probe_count.lock().unwrap().len(), 4);
        assert_eq!(fake.launches.lock().unwrap().len(), 1);
    }
}

#[test]
fn policy_save_survives_refresh_burst_and_cancels_old_port_connection() {
    let fake = Fake::new(&status_json(1));
    let backend = ready(&fake);
    let mut first = backend.view();
    let target = &first.devices[0];
    fake.hold.store(true, SeqCst);
    backend
        .connect(&target.key, &target.identity_token, ConnectionMode::Remote)
        .unwrap();
    wait_for(|| fake.active.load(SeqCst) == 1);
    // 连接仍在探测，队列尚不能消费这些刷新请求。
    for _ in 0..64 {
        backend.refresh().unwrap();
    }
    first.preferences.policy.port = 30150;
    first.preferences.policy.recheck_before_connect = false;
    *fake.result.lock().unwrap() = (CheckState::Refused, Duration::ZERO);
    let pending = backend
        .save_preferences(first.preferences, first.config_revision)
        .unwrap();
    assert_ne!(pending.devices[0].state, CheckState::Reachable);
    // 阻塞未解除时，新端口预检只有在旧连接探测被主动取消后才能开始。
    wait_for(|| fake.probe_count() == 3);
    fake.hold.store(false, SeqCst);
    let updated = round(&backend, 2);
    assert_eq!(updated.rounds, 2);
    assert_eq!(fake.probe_count(), 3);
    assert_eq!(updated.preferences.policy.port, 30150);
    assert_eq!(updated.devices[0].state, CheckState::Refused);
    assert!(connect(&backend, ConnectionMode::Remote).error);
    assert_eq!(fake.probes.lock().unwrap().last().unwrap().1.port, 30150);
    assert!(fake.launches.lock().unwrap().is_empty());
}

#[test]
fn simulated_offline_and_missing_device_recovers_preferences_without_intermediate_probes() {
    let fake = Fake::new(&status_json(1));
    let backend = ready(&fake);
    let initial = backend.view();
    let device = &initial.devices[0];
    assert_eq!(device.state, CheckState::Reachable);
    let preference = DevicePreference {
        alias: "测试工作站".into(),
        group: "实验室".into(),
        favorite: true,
        ..Default::default()
    };
    backend
        .save_device(
            device.key.clone(),
            preference.clone(),
            initial.config_revision,
        )
        .unwrap();
    assert_eq!(fake.probe_count(), 1);

    let mut offline = status_json(1);
    offline["Peer"]["peer-1"]["Online"] = json!(false);
    fake.reply_twice(parse(&offline));
    backend.refresh().unwrap();
    let down = round(&backend, 2);
    assert_eq!(down.devices[0].state, CheckState::Offline);
    assert!(!down.devices[0].online);
    assert_eq!(fake.probe_count(), 1);

    fake.reply_twice(parse(&status_json(0)));
    backend.refresh().unwrap();
    assert!(round(&backend, 3).devices.is_empty());
    assert_eq!(fake.probe_count(), 1);

    backend.refresh().unwrap();
    let restored = round(&backend, 4);
    assert_eq!(restored.devices.len(), 1);
    assert_eq!(restored.devices[0].key, device.key);
    assert_eq!(restored.devices[0].state, CheckState::Reachable);
    assert_eq!(restored.devices[0].preference, preference);
    assert_eq!(fake.probe_count(), 2);
    println!("模拟设备状态：可达 → 离线 → 消失 → 可达，累计探测次数 1/1/1/2，偏好保留");
}

#[test]
fn notification_and_visual_edits_apply_mid_check_without_restarting_it() {
    for muted in [false, true] {
        let fake = Fake::new(&status_json(1));
        let mut offline = status_json(1);
        offline["Peer"]["peer-1"]["Online"] = json!(false);
        fake.reply_twice(parse(&offline));
        let mut loaded = Store::load(&test_dir(), None);
        loaded.config.preferences.notifications.online = true;
        loaded.config.preferences.notifications.do_not_disturb = false;
        let backend = Backend::new(loaded, fake.clone(), false);
        let mut initial = round(&backend, 1);
        assert!(!initial.devices[0].online);
        fake.hold.store(true, SeqCst);
        backend.refresh().unwrap();
        wait_for(|| fake.active.load(SeqCst) == 1);
        initial.preferences.notifications.do_not_disturb = muted;
        initial.preferences.font_size = 16;
        backend
            .save_preferences(initial.preferences, initial.config_revision)
            .unwrap();
        fake.hold.store(false, SeqCst);
        let online = round(&backend, 2);
        assert_eq!(online.devices[0].state, CheckState::Reachable);
        assert_eq!(online.notifications.len(), usize::from(!muted));
        assert_eq!(fake.probe_count(), 1);
    }
}

#[test]
fn tray_pause_cancels_active_and_queued_automatic_checks_but_allows_manual_refresh() {
    let fake = Fake::new(&status_json(1));
    fake.hold.store(true, SeqCst);
    let backend = start(
        &fake,
        Policy {
            background_checks: false,
            ..Default::default()
        },
    );
    wait_for(|| fake.active.load(SeqCst) == 1);
    backend.set_visible(true);
    backend.set_visible(false);
    // 在隐藏状态排入一次模拟定位，等它执行即可确认之前的自动刷新已处理。
    backend.discover().unwrap();
    wait_for(|| fake.discoveries.load(SeqCst) == 2 && !backend.view().busy);
    let paused = backend.view();
    assert!(!paused.visible);
    assert_eq!(paused.next_update, None);
    assert_eq!(paused.rounds, 0);
    assert_eq!(fake.probe_count(), 1);
    assert_eq!(fake.status_at_probe_count.lock().unwrap().len(), 1);
    fake.hold.store(false, SeqCst);
    backend.refresh().unwrap();
    let manual = round(&backend, 1);
    assert!(!manual.visible);
    assert_eq!(manual.next_update, None);
    assert_eq!(manual.devices[0].state, CheckState::Reachable);
    assert_eq!(fake.probe_count(), 2);
}

#[test]
fn refresh_rounds_do_not_overlap_and_use_at_most_four_workers() {
    let fake = Fake::new(&status_json(9));
    fake.hold.store(true, SeqCst);
    let backend = start(&fake, Policy::default());
    wait_for(|| fake.active.load(SeqCst) == 4);
    backend.refresh().unwrap();
    fake.hold.store(false, SeqCst);
    round(&backend, 2);
    assert_eq!(fake.peak.load(SeqCst), 4);
    assert_eq!(fake.probe_count(), 18);
    assert_eq!(
        *fake.status_at_probe_count.lock().unwrap(),
        [0, 4, 8, 9, 9, 13, 17, 18]
    );
}

#[test]
fn changed_identity_before_next_batch_prevents_probing_that_address() {
    let original = status_json(5);
    let mut changed = original.clone();
    changed["Peer"]["peer-5"]["PublicKey"] = json!("rotated-key");
    let fake = Fake::new(&changed);
    fake.replies.lock().unwrap().push_back(parse(&original));
    let backend = start(&fake, Policy::default());
    wait_for(|| {
        let v = backend.view();
        !v.busy && (v.error || v.rounds > 0)
    });
    assert_eq!(fake.probe_count(), 4);
    assert!(
        fake.probes
            .lock()
            .unwrap()
            .iter()
            .all(|(ip, _, _)| *ip != "100.64.1.5".parse::<IpAddr>().unwrap())
    );
}

#[test]
fn stop_aborts_in_flight_checks_and_discards_pending_refresh() {
    let fake = Fake::new(&status_json(4));
    fake.hold.store(true, SeqCst);
    let backend = start(&fake, Policy::default());
    wait_for(|| fake.active.load(SeqCst) == 4);
    backend.refresh().unwrap();
    backend.stop();
    wait_for(|| fake.active.load(SeqCst) == 0);
    drop(backend);
    assert_eq!(fake.probe_count(), 4);
    assert_eq!(*fake.status_at_probe_count.lock().unwrap(), [0]);
    assert!(fake.launches.lock().unwrap().is_empty());
}

#[test]
fn prepare_exit_stops_work_preserves_edits_and_cancel_exit_resumes_checks() {
    let fake = Fake::new(&status_json(1));
    let dir = test_dir();
    let backend = Backend::new(Store::load(&dir, None), fake.clone(), false);
    let mut first = round(&backend, 1);
    let target = &first.devices[0];
    fake.hold.store(true, SeqCst);
    backend.refresh().unwrap();
    wait_for(|| fake.active.load(SeqCst) == 1);
    backend.refresh().unwrap();
    backend.prepare_exit();
    wait_for(|| !backend.view().busy && fake.active.load(SeqCst) == 0);
    assert!(backend.refresh().is_err());
    assert!(
        backend
            .connect(&target.key, &target.identity_token, ConnectionMode::Remote)
            .is_err()
    );
    first.preferences.policy.port = 31821;
    backend
        .save_preferences(first.preferences, first.config_revision)
        .unwrap();
    assert_eq!(
        Store::load(&dir, None).config.preferences.policy.port,
        31821
    );
    let paused = backend.view();
    assert!(paused.next_update.is_none());
    assert_eq!(paused.rounds, 1);
    assert_eq!(paused.devices[0].state, CheckState::Stale);
    assert_eq!(fake.probe_count(), 2);
    fake.hold.store(false, SeqCst);
    backend.cancel_exit();
    assert_eq!(round(&backend, 2).devices[0].state, CheckState::Reachable);
    assert_eq!(fake.probes.lock().unwrap().last().unwrap().1.port, 31821);
    fake.hold.store(true, SeqCst);
    backend
        .connect(&target.key, &target.identity_token, ConnectionMode::Remote)
        .unwrap();
    wait_for(|| fake.active.load(SeqCst) == 1);
    let start = Instant::now();
    assert!(backend.shutdown(Duration::from_secs(2)));
    assert!(start.elapsed() < Duration::from_secs(3));
    assert_eq!(fake.active.load(SeqCst), 0);
    assert!(fake.launches.lock().unwrap().is_empty());
}

#[test]
fn real_tcp_loopback_endpoint_is_reachable_then_refused_then_reachable_again() {
    use std::io::Read;
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let policy = Policy {
        port: addr.port(),
        retries: 2,
        // 给 Windows 充分时间返回明确的拒绝结果，超时由替身单独覆盖。
        timeout_ms: 10000,
        ..Default::default()
    };
    let healthy = probe_address(addr, &policy, &AtomicBool::new(false));
    assert_eq!(healthy.state, CheckState::Reachable);
    assert_eq!(healthy.attempts, 1);
    // 等客户端先关闭，保证服务端能在同一端口重新监听。
    let (mut accepted, peer) = listener.accept().unwrap();
    assert!(peer.ip().is_loopback());
    accepted
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    assert_eq!(accepted.read(&mut [0u8; 1]).unwrap(), 0);
    drop(accepted);
    drop(listener);
    let refused = probe_address(addr, &policy, &AtomicBool::new(false));
    assert_eq!(refused.state, CheckState::Refused);
    assert_eq!(refused.attempts, 3);
    let rebound = TcpListener::bind(addr).unwrap();
    assert_eq!(rebound.local_addr().unwrap(), addr);
    let restored = probe_address(addr, &policy, &AtomicBool::new(false));
    assert_eq!(restored.state, CheckState::Reachable);
    assert_eq!(restored.attempts, 1);
    let stopped = probe_address(addr, &policy, &AtomicBool::new(true));
    assert_eq!(stopped.attempts, 0);
    assert_eq!(stopped.state, CheckState::Stale);
    println!(
        "真实 TCP {addr}：可达 1 次 → 拒绝 3 次（含 2 次重试）→ 重绑恢复可达 1 次 → 取消后 0 次"
    );
}

mod fixture_process {
    use super::*;
    use crate::clients;
    use std::{
        os::windows::{
            io::{AsRawHandle, FromRawHandle, OwnedHandle},
            process::CommandExt,
        },
        process::Command,
    };
    use windows_sys::Win32::{
        Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::{
            Console::GetConsoleWindow,
            Threading::{CREATE_NO_WINDOW, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
        },
    };

    fn fixture() -> (PathBuf, Client) {
        assert!(
            unsafe { GetConsoleWindow().is_null() },
            "测试进程必须隐藏运行"
        );
        let source = PathBuf::from(std::env::var_os("TAILPROBE_TEST_FIXTURE").unwrap());
        assert_eq!(source.file_name().unwrap(), "fixture-client.exe");
        let dir = test_dir();
        let exe = dir.join("fixture-client.exe");
        fs::copy(source, &exe).unwrap();
        let client = clients::trust_selected(exe).unwrap();
        assert_eq!(
            client.sha256,
            std::env::var("TAILPROBE_TEST_SHA256").unwrap()
        );
        (dir, client)
    }

    fn evidence(dir: &Path, role: &str) -> Value {
        let file = dir.join(format!("{role}.json"));
        wait_for(|| file.is_file());
        let data: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
        assert_eq!(data["role"], role);
        assert_eq!(data["consoleWindow"], false);
        assert_eq!(data["consoleStreams"], json!([false, false, false]));
        data
    }

    #[test]
    #[ignore = "由 tools/verify_rust.py 构建并校验专用测试程序后隐藏运行"]
    fn launcher_passes_exact_mode_and_loopback_endpoint_without_a_console() {
        for (mode, flag) in [
            (ConnectionMode::Remote, "--connect"),
            (ConnectionMode::Files, "--file-transfer"),
        ] {
            for (ip, port, endpoint) in [
                ("127.0.0.1", Policy::default().port, "127.0.0.1:21118"),
                ("::1", 31023, "[::1]:31023"),
            ] {
                let (dir, client) = fixture();
                clients::launch(
                    &client,
                    ip.parse().unwrap(),
                    port,
                    mode,
                    &AtomicBool::new(false),
                )
                .unwrap();
                let data = evidence(&dir, "launch");
                assert_eq!(data["argv"], json!([flag, endpoint]));
                println!("隐藏启动证据 {data}");
            }
        }
    }

    fn process_handle(pid: &Value) -> OwnedHandle {
        let id = u32::try_from(pid.as_u64().unwrap()).unwrap();
        // 在释放父进程前同时取得两个只可等待的句柄，避免事后按 PID 判断造成误报。
        let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, id) };
        assert!(!raw.is_null(), "进程未就绪");
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        assert_eq!(
            unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) },
            WAIT_TIMEOUT
        );
        handle
    }

    #[test]
    #[ignore = "由 tools/verify_rust.py 构建并校验专用测试程序后隐藏运行"]
    fn query_job_reaps_stdout_holder_on_success_timeout_and_cancellation() {
        for case in ["success", "timeout", "cancel"] {
            let (dir, client) = fixture();
            let _guard = client.guard().unwrap();
            let mut command = Command::new(&client.path);
            command.creation_flags(CREATE_NO_WINDOW).arg("--tree");
            let timeout = Duration::from_secs(if case == "timeout" { 3 } else { 9 });
            let stop = AtomicBool::new(false);
            let start = Instant::now();
            thread::scope(|scope| {
                let worker = scope.spawn(|| clients::command_output(command, &stop, timeout));
                let parent = evidence(&dir, "parent");
                let child = evidence(&dir, "descendant");
                assert_eq!(parent["child"], child["pid"]);
                let handles = [
                    process_handle(&parent["pid"]),
                    process_handle(&child["pid"]),
                ];
                let release = Instant::now();
                match case {
                    "success" => fs::write(dir.join("finish"), b"exit").unwrap(),
                    "cancel" => stop.store(true, SeqCst),
                    _ => {}
                }
                let result = worker.join().unwrap();
                for handle in handles {
                    assert_eq!(
                        unsafe { WaitForSingleObject(handle.as_raw_handle(), 1000) },
                        WAIT_OBJECT_0
                    );
                }
                if case == "timeout" {
                    assert!(
                        start.elapsed() >= timeout
                            && start.elapsed() < timeout + Duration::from_secs(3)
                    );
                } else {
                    assert!(release.elapsed() < Duration::from_secs(3));
                }
                match case {
                    "success" => assert_eq!(result.unwrap(), b"fixture descendant ready\n"),
                    "cancel" => assert!(result.unwrap_err().contains("取消")),
                    _ => assert!(result.unwrap_err().contains("超时")),
                }
                let report = json!({
                    "case": case, "elapsedMs": start.elapsed().as_millis(), "parent": parent["pid"],
                    "descendant": child["pid"], "bothExited": true, "consoleWindow": false,
                });
                fs::write(
                    dir.join("result.json"),
                    serde_json::to_vec_pretty(&report).unwrap(),
                )
                .unwrap();
                println!("查询作业证据 {report}");
            });
        }
    }
}

#[test]
#[ignore = "实测启动后的两个默认 30 秒预检周期，约需 60 秒"]
fn default_scheduler_runs_two_thirty_second_intervals() {
    let fake = Fake::new(&status_json(1));
    let backend = ready(&fake);
    let start = Instant::now();
    while backend.view().rounds < 3 {
        assert!(
            start.elapsed() < Duration::from_secs(75),
            "未完成两轮定时预检"
        );
        thread::sleep(Duration::from_millis(100));
    }
    backend.stop();
    drop(backend);
    let probes = fake.probes.lock().unwrap();
    assert_eq!(probes.len(), 3);
    for pair in probes.windows(2) {
        let elapsed = pair[1].2.duration_since(pair[0].2);
        println!("定时预检实际间隔 {elapsed:?}");
        assert!((Duration::from_secs(30)..Duration::from_secs(37)).contains(&elapsed));
    }
}

#[test]
fn per_device_custom_port_overrides_global_policy_and_formats_ipv4_ipv6() {
    use crate::clients::format_endpoint;
    assert_eq!(
        format_endpoint("100.64.1.10".parse().unwrap(), 21118),
        "100.64.1.10:21118"
    );
    assert_eq!(
        format_endpoint("100.64.1.10".parse().unwrap(), 21119),
        "100.64.1.10:21119"
    );
    assert_eq!(
        format_endpoint("fd7a:115c:a1e0::1".parse().unwrap(), 21118),
        "[fd7a:115c:a1e0::1]:21118"
    );
    assert_eq!(
        format_endpoint("fd7a:115c:a1e0::1".parse().unwrap(), 31023),
        "[fd7a:115c:a1e0::1]:31023"
    );
    assert!(
        DevicePreference {
            port: Some(0),
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        DevicePreference {
            port: Some(1),
            ..Default::default()
        }
        .validate()
        .is_ok()
    );
    assert!(
        DevicePreference {
            port: Some(65535),
            ..Default::default()
        }
        .validate()
        .is_ok()
    );

    // 兼容旧版 v2.0.0 配置（不含 device.port 与 fields.link / fields.port）
    let v2_json = json!({
        "version": 2,
        "preferences": {
            "fields": {"ip": true, "os": true, "latency": true, "checkedAt": false, "group": true}
        },
        "devices": {
            (format!("v2:{}", "1".repeat(64))): {"alias": "旧设备", "group": "常用"}
        }
    });
    let transfer: TransferConfiguration = serde_json::from_value(v2_json).unwrap();
    transfer.validate().unwrap();
    assert!(transfer.preferences.fields.link);
    assert!(transfer.preferences.fields.port);
    assert_eq!(
        transfer.devices[&format!("v2:{}", "1".repeat(64))].port,
        None
    );

    let fake = Fake::new(&status_json(2));
    let backend = ready(&fake);
    let initial = backend.view();
    assert_eq!(initial.devices[0].effective_port, 21118);
    assert_eq!(initial.devices[1].effective_port, 21118);
    let key0 = initial.devices[0].key.clone();
    backend
        .save_device(
            key0.clone(),
            DevicePreference {
                port: Some(21119),
                ..Default::default()
            },
            initial.config_revision,
        )
        .unwrap();
    let updated = round(&backend, 2);
    assert_eq!(updated.devices[0].effective_port, 21119);
    assert_eq!(updated.devices[1].effective_port, 21118);

    // 确认单设备连接（远控与文件传输）均使用设备自定义端口
    for mode in [ConnectionMode::Remote, ConnectionMode::Files] {
        assert!(!connect(&backend, mode).error);
    }
    let launches = fake.launches.lock().unwrap();
    assert_eq!(launches.len(), 2);
    assert_eq!(launches[0].1.port, 21119);
    assert_eq!(launches[1].1.port, 21119);

    // 清空自定义端口后回退全局默认端口
    let current = backend.view();
    backend
        .save_device(
            key0,
            DevicePreference {
                port: None,
                ..Default::default()
            },
            current.config_revision,
        )
        .unwrap();
    let fallback = round(&backend, 3);
    assert_eq!(fallback.devices[0].effective_port, 21118);
}

#[test]
fn tailscale_link_state_strictly_distinguishes_direct_relay_idle_and_offline() {
    use crate::network::LinkMode;
    let raw = json!({
        "BackendState": "Running",
        "Self": {"ID": "local", "UserID": 7, "TailscaleIPs": ["100.64.0.1"]},
        "CurrentTailnet": {"Name": "lab", "StableID": "net-A", "MagicDNSSuffix": "test.ts.net"},
        "Peer": {
            "peer-direct": {
                "ID": "n-direct", "PublicKey": format!("nodekey:{:064x}", 1), "UserID": 7,
                "Online": true, "Active": true, "CurAddr": "100.64.9.1:41641", "Relay": "sin",
                "DNSName": "direct-pc.test.ts.net.", "HostName": "direct-pc", "OS": "windows",
                "TailscaleIPs": ["100.64.1.1"], "LastSeen": "0001-01-01T00:00:00Z"
            },
            "peer-relay": {
                "ID": "n-relay", "PublicKey": format!("nodekey:{:064x}", 2), "UserID": 7,
                "Online": true, "Active": true, "CurAddr": "", "Relay": "hkg",
                "DNSName": "relay-mac.test.ts.net.", "HostName": "relay-mac", "OS": "macOS",
                "TailscaleIPs": ["100.64.1.2"]
            },
            "peer-idle": {
                "ID": "n-idle", "PublicKey": format!("nodekey:{:064x}", 3), "UserID": 7,
                "Online": true, "Active": false, "CurAddr": "", "Relay": "tok",
                "DNSName": "idle-box.test.ts.net.", "HostName": "idle-box", "OS": "linux",
                "TailscaleIPs": ["100.64.1.3"], "Tags": ["tag:lab"]
            },
            "peer-offline": {
                "ID": "n-offline", "PublicKey": format!("nodekey:{:064x}", 4), "UserID": 7,
                "Online": false, "Active": false, "CurAddr": "", "Relay": "sin",
                "DNSName": "off-box.test.ts.net.", "HostName": "off-box", "OS": "linux",
                "TailscaleIPs": ["100.64.1.4"], "LastSeen": "2026-12-27T10:15:00Z"
            }
        }
    });
    let snap = parse(&raw);
    let by_id = |id: &str| snap.devices.iter().find(|d| d.identity.id == id).unwrap();
    let direct = by_id("n-direct");
    assert_eq!(direct.link_mode, LinkMode::Direct);
    assert_eq!(direct.link_mode.label(direct.relay.as_deref()), "直连 (P2P)");
    assert_eq!(direct.dns_name.as_deref(), Some("direct-pc.test.ts.net"));
    assert_eq!(direct.last_seen, None);

    let relay = by_id("n-relay");
    assert_eq!(relay.link_mode, LinkMode::Relay);
    assert_eq!(relay.relay.as_deref(), Some("HKG"));
    assert_eq!(
        relay.link_mode.label(relay.relay.as_deref()),
        "中继 (DERP: HKG)"
    );

    let idle = by_id("n-idle");
    assert_eq!(idle.link_mode, LinkMode::Idle);
    assert_eq!(idle.relay, None);
    assert_eq!(idle.link_mode.label(idle.relay.as_deref()), "空闲 / 待建连");
    assert_eq!(idle.identity.tags, vec!["tag:lab".to_string()]);

    let offline = by_id("n-offline");
    assert_eq!(offline.link_mode, LinkMode::Offline);
    assert_eq!(offline.last_seen.as_deref(), Some("2026-12-27T10:15:00Z"));
}

#[test]
fn single_device_probe_checks_only_target_and_enforces_guards() {
    let mut raw = status_json(3);
    raw["Peer"]["peer-3"]["UserID"] = json!(99); // 未授权共享节点
    let fake = Fake::new(&raw);
    let backend = ready(&fake);
    let initial = backend.view();
    assert_eq!(fake.probe_count(), 2);

    // 给设备 0 设置自定义端口
    let dev0 = &initial.devices[0];
    backend
        .save_device(
            dev0.key.clone(),
            DevicePreference {
                port: Some(22118),
                ..Default::default()
            },
            initial.config_revision,
        )
        .unwrap();
    let after_save = round(&backend, 2);
    let before = fake.probe_count();

    // 共享未授权节点被拒绝单设备检测
    let shared = after_save.devices.iter().find(|d| !d.own).unwrap();
    assert!(
        backend
            .probe_device(&shared.key, &shared.identity_token)
            .is_err()
    );
    // 过期的 identity_token 被拒绝
    assert!(
        backend
            .probe_device(&after_save.devices[0].key, "wrong-token")
            .is_err()
    );

    // 单设备检测只探测目标设备并使用其自定义端口，不触发全量检测
    *fake.result.lock().unwrap() = (CheckState::Refused, Duration::ZERO);
    backend
        .probe_device(
            &after_save.devices[0].key,
            &after_save.devices[0].identity_token,
        )
        .unwrap();
    wait_for(|| !backend.view().busy);
    let after_probe = backend.view();
    assert_eq!(fake.probe_count(), before + 1);
    assert_eq!(fake.probes.lock().unwrap().last().unwrap().1.port, 22118);
    assert_eq!(after_probe.devices[0].state, CheckState::Refused);
    assert_eq!(after_probe.devices[1].state, CheckState::Reachable);
}

#[test]
fn tray_quick_menu_orders_caps_formats_and_handles_empty() {
    use crate::desktop::{MAX_TRAY_QUICK_DEVICES, tray_quick_items};
    let fake = Fake::new(&status_json(11));
    let backend = ready(&fake);
    let mut view = backend.view();
    assert!(tray_quick_items(&view).is_empty());

    // 标记 10 台在线设备为收藏，其中 2 台置顶，1 台隐藏，1 台自定义端口
    for (idx, d) in view.devices.iter_mut().enumerate() {
        if idx < 10 {
            d.preference.favorite = true;
        }
        if idx == 5 || idx == 8 {
            d.preference.pinned = true;
        }
        if idx == 9 {
            d.preference.hidden = true;
        }
        if idx == 5 {
            d.preference.alias = "A-常用主控".into();
            d.preference.port = Some(21119);
            d.effective_port = 21119;
        }
        if idx == 8 {
            d.authorized = false;
        }
    }
    let items = tray_quick_items(&view);
    assert_eq!(items.len(), MAX_TRAY_QUICK_DEVICES);
    assert!(items[0].label.contains("A-常用主控"));
    assert!(items[0].label.contains("可达"));
    assert!(items[0].label.contains(":21119"));
    assert!(items[0].enabled);
    assert_eq!(items[1].key, view.devices[8].key);
    assert!(!items[1].enabled);
    assert!(items.iter().all(|item| item.key != view.devices[9].key));
}

#[test]
fn startup_migration_writes_tailprobe_and_cleans_legacy_entries() {
    use winreg::{
        RegKey,
        enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE},
    };
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let subkey = format!(
        "Software\\TailProbeTest-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    struct Guard(String);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(&self.0);
        }
    }
    let _guard = Guard(subkey.clone());
    let (key, _) = hkcu.create_subkey_with_flags(&subkey, KEY_WRITE).unwrap();
    key.set_value("TailDeskTauri2", &"\"TailDesk.exe\" --background")
        .unwrap();
    key.set_value("TailDesk", &"\"TailDesk.exe\" --background")
        .unwrap();

    let exe = Path::new("TailProbe.exe");
    assert!(crate::startup::set_in(&hkcu, &subkey, true, false, exe).is_err());
    crate::startup::set_in(&hkcu, &subkey, true, true, exe).unwrap();
    assert!(crate::startup::enabled_in(&hkcu, &subkey));
    let read_key = hkcu.open_subkey_with_flags(&subkey, KEY_READ).unwrap();
    assert!(read_key.get_value::<String, _>("TailProbe").is_ok());
    assert!(read_key.get_value::<String, _>("TailDeskTauri2").is_err());
    assert!(read_key.get_value::<String, _>("TailDesk").is_err());

    // 关闭时也清理残留旧项
    key.set_value("TailDeskTauri2", &"\"TailDesk.exe\" --background")
        .unwrap();
    crate::startup::set_in(&hkcu, &subkey, false, true, exe).unwrap();
    assert!(!crate::startup::enabled_in(&hkcu, &subkey));
    assert!(read_key.get_value::<String, _>("TailProbe").is_err());
    assert!(read_key.get_value::<String, _>("TailDeskTauri2").is_err());
}
