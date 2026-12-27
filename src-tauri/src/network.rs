// 保守节点解析、只读链路态提取与身份核对。
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::IpAddr,
    time::{Duration, SystemTime},
};
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct RawPeer {
    #[serde(rename = "ID")]
    pub id: String,
    pub public_key: String,
    pub host_name: String,
    #[serde(rename = "DNSName")]
    pub dns_name: String,
    #[serde(rename = "OS")]
    pub os: String,
    #[serde(rename = "UserID")]
    pub user_id: u64,
    #[serde(rename = "AltSharerUserID")]
    pub alt_sharer_user_id: u64,
    #[serde(rename = "TailscaleIPs")]
    pub tailscale_ips: Vec<IpAddr>,
    pub online: bool,
    pub active: bool,
    pub cur_addr: String,
    pub relay: String,
    pub last_seen: String,
    pub tags: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Tailnet {
    pub name: String,
    #[serde(rename = "StableID")]
    pub stable_id: String,
    #[serde(rename = "MagicDNSSuffix")]
    pub magic_dns_suffix: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct RawStatus {
    pub backend_state: String,
    #[serde(rename = "Self")]
    pub local: Option<RawPeer>,
    pub current_tailnet: Option<Tailnet>,
    pub peer: Option<BTreeMap<String, RawPeer>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Identity {
    pub network: String,
    pub id: String,
    pub key: String,
    pub owner: u64,
    pub alt_sharer_user_id: u64,
    pub tags: Vec<String>,
    pub ip: Option<IpAddr>,
    pub own: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LinkMode {
    Offline,
    Direct,
    Relay,
    Idle,
}

impl LinkMode {
    pub fn label(self, relay: Option<&str>) -> String {
        match self {
            Self::Offline => "离线".into(),
            Self::Direct => "直连 (P2P)".into(),
            Self::Relay => match relay {
                Some(code) if !code.is_empty() => format!("中继 (DERP: {code})"),
                _ => "中继 (DERP)".into(),
            },
            Self::Idle => "空闲 / 待建连".into(),
        }
    }
}

fn classify_link(
    online: bool,
    active: bool,
    cur_addr: &str,
    relay: &str,
) -> (LinkMode, Option<String>) {
    if !online {
        return (LinkMode::Offline, None);
    }
    if !active {
        return (LinkMode::Idle, None);
    }
    if !cur_addr.trim().is_empty() {
        return (LinkMode::Direct, None);
    }
    let code = relay.trim();
    if !code.is_empty() {
        return (LinkMode::Relay, Some(code.to_ascii_uppercase()));
    }
    (LinkMode::Idle, None)
}

fn clean_last_seen(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with("0001-01-01") {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[derive(Clone, Debug)]
pub struct Device {
    pub identity: Identity,
    pub name: String,
    pub dns_name: Option<String>,
    pub os: String,
    pub online: bool,
    pub link_mode: LinkMode,
    pub relay: Option<String>,
    pub last_seen: Option<String>,
    pub check: Check,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum CheckState {
    Offline,
    Waiting,
    Checking,
    Reachable,
    Refused,
    Timeout,
    Failed,
    Stale,
    Unselected,
    Invalid,
}

impl CheckState {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Offline => "设备离线",
            Self::Waiting => "等待检测",
            Self::Checking => "检测中",
            Self::Reachable => "端口可达",
            Self::Refused => "连接被拒绝",
            Self::Timeout => "连接超时",
            Self::Failed => "网络异常",
            Self::Stale => "结果已失效",
            Self::Unselected => "待授权检测",
            Self::Invalid => "无有效地址",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Check {
    pub state: CheckState,
    pub at: Option<SystemTime>,
    pub elapsed: Duration,
    pub attempts: u8,
}
impl Check {
    pub fn state(state: CheckState) -> Self {
        Self {
            state,
            at: None,
            elapsed: Duration::ZERO,
            attempts: 0,
        }
    }
    pub fn fresh_for(&self, max_age: Duration) -> bool {
        self.at
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|d| d <= max_age)
    }
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub network: String,
    pub network_name: String,
    pub devices: Vec<Device>,
}

pub fn is_tailscale(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let b = ip.octets();
            b[0] == 100 && (64..=127).contains(&b[1])
        }
        IpAddr::V6(ip) => ip.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}

// 在筛选本机、离线、身份缺失和重复记录之前统计所有地址声明。
fn conflicting_addresses<'a>(peers: impl Iterator<Item = &'a RawPeer>) -> BTreeSet<IpAddr> {
    let mut owners = BTreeMap::new();
    let mut conflicts = BTreeSet::new();
    for peer in peers {
        for &ip in &peer.tailscale_ips {
            let owner = owners.entry(ip).or_insert(peer.id.as_str());
            if *owner != peer.id.as_str() {
                conflicts.insert(ip);
            }
        }
    }
    conflicts
}

pub fn parse_status(bytes: &[u8]) -> Result<Snapshot, String> {
    let raw: RawStatus = serde_json::from_slice(bytes)
        .map_err(|_| "Tailscale 返回了无法解析的状态。请检查客户端版本。".to_string())?;
    if raw.backend_state != "Running" {
        return Err(match raw.backend_state.as_str() {
            "NeedsLogin" => "Tailscale 未登录，请先在 Tailscale 中登录。",
            "NeedsMachineAuth" => "Tailscale 设备尚未获准加入网络。",
            "Stopped" => "Tailscale 已停止，请在 Tailscale 中连接网络。",
            _ => "Tailscale 尚未就绪，请稍后重试。",
        }
        .into());
    }
    let local = raw.local.ok_or("缺少本机节点身份，已停止检测。")?;
    let tailnet = raw
        .current_tailnet
        .ok_or("缺少当前网络信息，已停止检测。")?;
    if local.id.trim().is_empty() || tailnet.name.trim().is_empty() {
        return Err("网络或本机身份不完整，已停止检测。".into());
    }
    let network = serde_json::to_string(&(
        &tailnet.stable_id,
        &tailnet.name,
        &tailnet.magic_dns_suffix,
        &local.id,
        local.user_id,
    ))
    .unwrap();
    let peers = raw.peer.unwrap_or_default();
    let ambiguous = conflicting_addresses(std::iter::once(&local).chain(peers.values()));
    let mut unique = BTreeMap::<String, RawPeer>::new();
    let mut key_owners = BTreeMap::<String, String>::new();
    let mut conflicts = BTreeSet::new();
    for (map_key, mut peer) in peers {
        if peer.id.trim().is_empty() || peer.id == local.id {
            continue;
        }
        // 兼容只在 Peer 映射键中给出节点公钥的状态，普通别名不能替代公钥。
        let map_has_key = map_key
            .strip_prefix("nodekey:")
            .is_some_and(|k| !k.trim().is_empty());
        if peer.public_key.is_empty() && map_has_key {
            peer.public_key.clone_from(&map_key);
        }
        if peer.public_key.trim().is_empty()
            || peer.public_key == "nodekey:"
            || peer.public_key == local.public_key
            || (map_has_key && peer.public_key != map_key)
            || peer
                .tailscale_ips
                .iter()
                .any(|ip| local.tailscale_ips.contains(ip))
        {
            conflicts.insert(peer.id);
            continue;
        }
        if let Some(id) = key_owners.get(&peer.public_key)
            && id != &peer.id
        {
            conflicts.insert(id.clone());
            conflicts.insert(peer.id);
            continue;
        }
        key_owners.insert(peer.public_key.clone(), peer.id.clone());
        if let Some(tags) = &mut peer.tags {
            tags.sort_unstable();
            tags.dedup();
        }
        if let Some(prior) = unique.get(&peer.id) {
            // 同一节点 ID 的矛盾记录不进行猜测，整项排除。
            if prior.public_key != peer.public_key
                || prior.user_id != peer.user_id
                || prior.alt_sharer_user_id != peer.alt_sharer_user_id
                || prior.tags.as_deref().unwrap_or_default()
                    != peer.tags.as_deref().unwrap_or_default()
                || prior.tailscale_ips != peer.tailscale_ips
                || prior.online != peer.online
            {
                conflicts.insert(peer.id.clone());
            }
        } else {
            unique.insert(peer.id.clone(), peer);
        }
    }
    let mut devices: Vec<_> = unique
        .into_iter()
        .filter(|(id, _)| !conflicts.contains(id))
        .map(|(_, p)| {
            let ip = p
                .tailscale_ips
                .iter()
                .copied()
                .filter(|ip| is_tailscale(*ip))
                .min_by_key(|ip| !ip.is_ipv4())
                .filter(|ip| !ambiguous.contains(ip));
            let own = local.user_id != 0
                && p.user_id == local.user_id
                && p.alt_sharer_user_id == 0
                && p.tags.as_ref().is_none_or(|t| t.is_empty());
            let state = if !p.online {
                CheckState::Offline
            } else if ip.is_none() {
                CheckState::Invalid
            } else if !own {
                CheckState::Unselected
            } else {
                CheckState::Waiting
            };
            let dns_name = {
                let trimmed = p.dns_name.trim().trim_end_matches('.');
                (!trimmed.is_empty()).then(|| trimmed.to_string())
            };
            let name = if let Some(dns) = &dns_name {
                dns.split('.').next().unwrap_or("").to_string()
            } else if !p.host_name.is_empty() {
                p.host_name
            } else {
                "未命名设备".into()
            };
            let (link_mode, relay) = classify_link(p.online, p.active, &p.cur_addr, &p.relay);
            let last_seen = clean_last_seen(&p.last_seen);
            Device {
                identity: Identity {
                    network: network.clone(),
                    id: p.id,
                    key: p.public_key,
                    owner: p.user_id,
                    alt_sharer_user_id: p.alt_sharer_user_id,
                    tags: p.tags.unwrap_or_default(),
                    ip,
                    own,
                },
                name,
                dns_name,
                os: p.os,
                online: p.online,
                link_mode,
                relay,
                last_seen,
                check: Check::state(state),
            }
        })
        .collect();
    devices.sort_by(|a, b| {
        b.online
            .cmp(&a.online)
            .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(Snapshot {
        network,
        network_name: tailnet.name,
        devices,
    })
}
pub fn consent_key(id: &Identity) -> String {
    serde_json::to_string(id).unwrap()
}
pub fn allowed(device: &Device, consent: &BTreeSet<String>) -> bool {
    device.identity.own || consent.contains(&consent_key(&device.identity))
}

pub fn confirm<'a>(
    snapshot: &'a Snapshot,
    expected: &Identity,
    consent: &BTreeSet<String>,
) -> Result<&'a Device, String> {
    if snapshot.network != expected.network {
        return Err("当前 Tailscale 网络或账户已变化，已阻止连接。请刷新后重新选择。".into());
    }
    let d = snapshot
        .devices
        .iter()
        .find(|d| d.identity.id == expected.id)
        .ok_or("目标节点已消失，已阻止连接。请刷新设备列表。")?;
    if &d.identity != expected {
        return Err("目标身份、所属用户或地址已变化，已阻止连接。请刷新后重新选择。".into());
    }
    if !d.online {
        return Err("目标设备已离线，已阻止连接。请让设备上线后重试。".into());
    }
    if d.identity.ip.is_none() || !allowed(d, consent) {
        return Err("目标地址无效或尚未授权检测，已阻止连接。".into());
    }
    Ok(d)
}
