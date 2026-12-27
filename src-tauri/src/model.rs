use crate::{
    clients::Clients,
    network::{CheckState, Device, Identity, LinkMode},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

macro_rules! choice {
    ($name:ident,$default:ident,$($value:ident),+) => {
        #[derive(Clone,Copy,Debug,Default,Serialize,Deserialize,PartialEq,Eq)]
        #[serde(rename_all="camelCase")]
        pub enum $name { #[default] $default, $($value),+ }
    }
}
choice!(ThemeMode, System, Light, Dark);
choice!(Layout, List, Cards);
choice!(Density, Comfortable, Compact);
choice!(SortMode, Online, Name, Latency, Favorite, Group);
choice!(DoubleClick, Connect, Files, Details, None);
choice!(CloseBehavior, Tray, Exit);
choice!(LaunchMode, Window, Tray);
choice!(ConnectionMode, Remote, Files);
impl ConnectionMode {
    pub fn flag(self) -> &'static str {
        match self {
            Self::Remote => "--connect",
            Self::Files => "--file-transfer",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Fields {
    pub ip: bool,
    pub os: bool,
    pub latency: bool,
    pub checked_at: bool,
    pub group: bool,
    pub link: bool,
    pub port: bool,
}
impl Default for Fields {
    fn default() -> Self {
        Self {
            ip: true,
            os: true,
            latency: true,
            checked_at: false,
            group: true,
            link: true,
            port: true,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Policy {
    pub interval_seconds: u64,
    pub timeout_ms: u64,
    pub retries: u8,
    pub port: u16,
    pub recheck_before_connect: bool,
    pub background_checks: bool,
    pub double_click: DoubleClick,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            interval_seconds: 30,
            timeout_ms: 1500,
            retries: 1,
            port: 21118,
            recheck_before_connect: true,
            background_checks: true,
            double_click: DoubleClick::Connect,
        }
    }
}
impl Policy {
    pub fn validate(&self) -> Result<(), String> {
        if !(5..=3600).contains(&self.interval_seconds) {
            return Err("预检间隔须为 5–3600 秒。".into());
        }
        if !(200..=10000).contains(&self.timeout_ms) {
            return Err("单次超时须为 200–10000 毫秒。".into());
        }
        if self.retries > 2 || self.port == 0 {
            return Err("重试须为 0–2 次，端口须为 1–65535 的单个 TCP 端口。".into());
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Notifications {
    pub online: bool,
    pub offline: bool,
    pub do_not_disturb: bool,
}
impl Default for Notifications {
    fn default() -> Self {
        Self {
            online: false,
            offline: false,
            do_not_disturb: true,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Preferences {
    pub theme: ThemeMode,
    pub preset: String,
    pub accent: String,
    pub radius: u8,
    pub font_size: u8,
    pub panel_opacity: u8,
    pub soft_glow: bool,
    pub layout: Layout,
    pub density: Density,
    pub sort: SortMode,
    pub fields: Fields,
    pub show_offline: bool,
    pub ready_only: bool,
    pub favorites_only: bool,
    pub policy: Policy,
    pub notifications: Notifications,
    pub close_behavior: CloseBehavior,
    pub launch_mode: LaunchMode,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            theme: ThemeMode::System,
            preset: "clean".into(),
            accent: "#2563eb".into(),
            radius: 12,
            font_size: 14,
            panel_opacity: 100,
            soft_glow: false,
            layout: Layout::List,
            density: Density::Comfortable,
            sort: SortMode::Online,
            fields: Fields::default(),
            show_offline: true,
            ready_only: false,
            favorites_only: false,
            policy: Policy::default(),
            notifications: Notifications::default(),
            close_behavior: CloseBehavior::Tray,
            launch_mode: LaunchMode::Window,
        }
    }
}
impl Preferences {
    pub fn validate(&self) -> Result<(), String> {
        self.policy.validate()?;
        if !["clean", "soft", "compact", "ready", "custom"].contains(&self.preset.as_str()) {
            return Err("主题预设无效。".into());
        }
        if self.accent.len() != 7
            || !self.accent.starts_with('#')
            || !self.accent[1..].bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Err("强调色须为 #RRGGBB。".into());
        }
        if self.radius > 24
            || !(12..=20).contains(&self.font_size)
            || !(86..=100).contains(&self.panel_opacity)
        {
            return Err("圆角为 0–24，字号为 12–20，面板不透明度为 86–100%。".into());
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct DevicePreference {
    pub alias: String,
    pub icon: String,
    pub group: String,
    pub favorite: bool,
    pub pinned: bool,
    pub hidden: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
}
impl DevicePreference {
    pub fn effective_port(&self, default_port: u16) -> u16 {
        self.port.unwrap_or(default_port)
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.alias.chars().count() > 80 || self.group.chars().count() > 32 {
            return Err("备注最多 80 字，分组最多 32 字。".into());
        }
        if ![
            "", "auto", "desktop", "laptop", "server", "phone", "display",
        ]
        .contains(&self.icon.as_str())
        {
            return Err("设备图标无效。".into());
        }
        if self
            .alias
            .chars()
            .chain(self.group.chars())
            .any(|c| c.is_control())
        {
            return Err("备注或分组包含控制字符。".into());
        }
        if matches!(self.port, Some(0)) {
            return Err("设备自定义端口须为 1–65535 的单个 TCP 端口。".into());
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Configuration {
    pub version: u8,
    pub preferences: Preferences,
    pub devices: BTreeMap<String, DevicePreference>,
    pub clients: Clients,
}
impl Default for Configuration {
    fn default() -> Self {
        Self {
            version: 2,
            preferences: Preferences::default(),
            devices: BTreeMap::new(),
            clients: Clients::default(),
        }
    }
}
impl Configuration {
    pub fn effective_port(&self, key: &str) -> u16 {
        self.devices
            .get(key)
            .and_then(|p| p.port)
            .unwrap_or(self.preferences.policy.port)
    }
    pub fn effective_policy(&self, key: &str) -> Policy {
        let mut policy = self.preferences.policy.clone();
        policy.port = self.effective_port(key);
        policy
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.version != 2 {
            return Err("不支持的配置版本。".into());
        }
        self.preferences.validate()?;
        if self.devices.len() > 1000 {
            return Err("设备偏好最多保存 1000 项。".into());
        }
        for (key, value) in &self.devices {
            if key.len() != 67
                || !key.starts_with("v2:")
                || !key[3..]
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err("设备偏好的稳定身份键须为 v2: 和 64 位小写十六进制摘要。".into());
            }
            value.validate()?;
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TransferConfiguration {
    pub version: u8,
    pub preferences: Preferences,
    pub devices: BTreeMap<String, DevicePreference>,
}
impl From<&Configuration> for TransferConfiguration {
    fn from(c: &Configuration) -> Self {
        Self {
            version: 2,
            preferences: c.preferences.clone(),
            devices: c.devices.clone(),
        }
    }
}
impl TransferConfiguration {
    pub fn validate(&self) -> Result<(), String> {
        Configuration {
            version: self.version,
            preferences: self.preferences.clone(),
            devices: self.devices.clone(),
            clients: Clients::default(),
        }
        .validate()
    }
}

pub fn stable_network(identity: &Identity) -> String {
    let tuple: Vec<serde_json::Value> = serde_json::from_str(&identity.network).unwrap_or_default();
    if tuple
        .first()
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.is_empty())
    {
        return format!("tailnet:{}", tuple[0]);
    }
    serde_json::to_string(&(tuple.get(1), tuple.get(2), tuple.get(4))).unwrap()
}
pub fn device_key(identity: &Identity) -> String {
    let mut h = Sha256::new();
    h.update(
        serde_json::to_vec(&(stable_network(identity), &identity.id, identity.owner)).unwrap(),
    );
    format!("v2:{:x}", h.finalize())
}
pub fn identity_token(identity: &Identity) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(identity).unwrap())
    )
}
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceView {
    pub key: String,
    pub identity_token: String,
    pub name: String,
    pub dns_name: Option<String>,
    pub tags: Vec<String>,
    pub os: String,
    pub ip: Option<String>,
    pub online: bool,
    pub own: bool,
    pub authorized: bool,
    pub link_mode: LinkMode,
    pub link_label: String,
    pub relay: Option<String>,
    pub last_seen: Option<String>,
    pub effective_port: u16,
    pub state: CheckState,
    pub state_label: String,
    pub elapsed_ms: u64,
    pub checked_at: Option<u64>,
    pub attempts: u8,
    pub preference: DevicePreference,
}
impl DeviceView {
    pub fn from_device(d: &Device, c: &Configuration, authorized: bool) -> Self {
        let key = device_key(&d.identity);
        let p = c.devices.get(&key).cloned().unwrap_or_default();
        let effective_port = p.effective_port(c.preferences.policy.port);
        Self {
            key,
            identity_token: identity_token(&d.identity),
            name: d.name.clone(),
            dns_name: d.dns_name.clone(),
            tags: d.identity.tags.clone(),
            os: d.os.clone(),
            ip: d.identity.ip.map(|p| p.to_string()),
            online: d.online,
            own: d.identity.own,
            authorized,
            link_mode: d.link_mode,
            link_label: d.link_mode.label(d.relay.as_deref()),
            relay: d.relay.clone(),
            last_seen: d.last_seen.clone(),
            effective_port,
            state: d.check.state.clone(),
            state_label: d.check.state.label().into(),
            elapsed_ms: d.check.elapsed.as_millis() as u64,
            checked_at: d
                .check
                .at
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64),
            attempts: d.check.attempts,
            preference: p,
        }
    }
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientView {
    pub path: Option<String>,
    pub trust: Option<String>,
    pub trusted: bool,
}
impl ClientView {
    pub fn new(c: &Option<crate::clients::Client>) -> Self {
        Self {
            path: c.as_ref().map(|v| v.path.to_string_lossy().into_owned()),
            trust: c.as_ref().map(|v| v.trust.clone()),
            trusted: c
                .as_ref()
                .is_some_and(|v| v.trust != crate::clients::PENDING_TRUST),
        }
    }
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub at: u64,
    pub text: String,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewState {
    pub version: String,
    pub config_revision: u64,
    pub preferences: Preferences,
    pub devices: Vec<DeviceView>,
    pub network_name: String,
    pub busy: bool,
    pub notice: String,
    pub error: bool,
    pub rounds: u64,
    pub last_update: Option<u64>,
    pub next_update: Option<u64>,
    pub visible: bool,
    pub tailscale: ClientView,
    pub rustdesk: ClientView,
    pub notifications: Vec<Notice>,
    pub autostart_enabled: bool,
    pub config_path: String,
}
