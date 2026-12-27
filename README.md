<div align="center">
  <img src="src-tauri/icons/icon.png" width="64" height="64" alt="TailProbe 图标" />
  <h1>TailProbe</h1>
  <p><strong>在一个窗口里查看 Tailscale 设备与链路状态，检查 RustDesk 直连端口，一键唤起远控或文件传输。</strong></p>
  <p>Windows 10 / 11 x64 · 简体中文 · 便携免安装 · MIT</p>
  <p>
    <a href="https://github.com/pufeng-yi/TailProbe/releases/latest"><strong>下载 Windows 便携版</strong></a> ·
    <a href="docs/QUICKSTART.md">快速上手与排障</a> ·
    <a href="#build">从源码构建</a> ·
    <a href="https://github.com/pufeng-yi/TailProbe/issues">反馈问题</a>
  </p>
</div>

有时 Tailscale 显示电脑在线，RustDesk 却连不上。TailProbe（原 TailDesk）把设备在线状态、只读链路形态（直连 P2P / 中继 DERP / 空闲待建连）与直连端口预检放在同一行，让你在发起远控前就能快速判断。确认目标后，点「连接」打开远程桌面，点文件夹图标传输文件，或在托盘菜单中一键连接常用在线设备。

## 设计边界

- **纯只读、零侵入**：仅调用本机 Tailscale CLI 读取状态与发起单端口 TCP 预检，不修改 Windows 防火墙，不改写 Tailscale / RustDesk 配置文件，不引入 SSH/SFTP/RDP 或代理改写。
- **不保存远控密码**：不代填认证，不记录任何凭据；远控密码与会话授权完全由本机 RustDesk 处理。
- **客户端签名与指纹核验**：自动定位仅接受官方有效数字签名；手动指定的便携客户端会记录 SHA-256 指纹并在启动前加锁复核，文件变更即阻止执行。
- **共享节点先授权再预检**：默认仅自动检测本人名下、未共享且无标签的在线设备；共享或带标签节点须在当前会话单独允许，退出即失效且不随配置导出。
- **纯离线便携单包**：界面资源内置于单个 EXE，无遥测、无联网更新或第三方镜像源；所有本地偏好存放在程序旁 `data/` 目录。

![设备列表中展示直连 P2P、中继 DERP、空闲待建连、自定义端口与多种预检状态](docs/images/devices.png)

*图中设备名称、地址、链路状态和检测结果均来自内置模拟数据。*

## 第一次使用

1. 在本机与目标设备上安装 [Tailscale](https://tailscale.com/download) 和 [RustDesk](https://rustdesk.com/)，确认本机已登录 Tailscale，能看到并有权访问目标设备。
2. 在**目标设备**的 RustDesk 安全设置中开启「直接 IP 访问」。记下端口，TailProbe 默认检查全局 TCP `21118`，也支持为单台设备单独指定端口。详见 [Tailscale 官方配置指南](https://tailscale.com/docs/solutions/access-remote-desktops-with-rustdesk)。
3. 在**本机**下载 [TailProbe 2.1.0 Windows x64 便携包](https://github.com/pufeng-yi/TailProbe/releases/download/v2.1.0/TailProbe-2.1.0-windows-x64.zip)，完整解压到可写目录，运行 `TailProbe.exe`。目标设备无需安装 TailProbe。本机还需具备 [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/)。
4. 首次启动会检查客户端并刷新设备。如未识别到便携版客户端，在「设置 → 常规与配置」中指定本机程序路径并核实来源。若全局端口或单台设备端口不同，可分别在「预检与连接」或「设备」面板中配置。
5. 搜索设备，核对名称、链路状态与地址，点「连接」。在 RustDesk 中完成密码验证或等待对方同意。

> **端口可达 ≠ 认证成功。** 预检尝试建立 TCP 连接，成功后立即关闭，失败时按设置重试。它不识别远端程序，也不提交密码。正式会话由 RustDesk 建立。请仅在你拥有或获准管理的设备上使用。

### 校验下载

在 [v2.1.0 发布页](https://github.com/pufeng-yi/TailProbe/releases/tag/v2.1.0) 下载同一版本的 `SHA256SUMS.txt`。在下载目录打开 PowerShell，核对输出与清单中 ZIP 文件对应的哈希值。也可在解压后核对 `TailProbe.exe`。本版本未做 Windows 代码签名。

```powershell
Get-FileHash -Algorithm SHA256 -LiteralPath "./TailProbe-2.1.0-windows-x64.zip"
```

## 日常使用

| 你想做什么 | 操作 |
| --- | --- |
| 快速找到常用电脑 | 按设备名、备注、MagicDNS 或 IP 搜索。支持收藏、置顶、分组或隐藏设备；编辑完成后点「保存设备偏好」。 |
| 为单台设备设置独立端口 | 在「设备」编辑区填写自定义端口（1–65535）；留空则自动回退全局默认端口。非默认端口会在列表和托盘中标出。 |
| 查看链路形态与节点摘要 | 设备行展示只读链路状态（直连 P2P / 中继 DERP / 空闲待建连）；设备详情区展示 MagicDNS、Tags、生效端口与最后在线时间。 |
| 单独立即重测与快捷复制 | 点设备右侧的「立即检测」图标可立即复测该设备，无需等待周期；支持一键复制 IP、`IP:端口` 与 MagicDNS。 |
| 从系统托盘一键连接 | 右键系统托盘图标可直接列出置顶/收藏的在线设备（最多 8 台），点击后走连接前复核与 RustDesk 启动安全流程。 |
| 自定义主界面 | 选择清爽列表、柔光卡片、深色紧凑或精简通过预设，自由调节字号、圆角、强调色、密度和显示字段（含链路状态与自定义端口开关）。 |

<details>
<summary>查看柔光卡片、外观设置与深色紧凑布局</summary>

![柔光卡片视图和外观设置面板](docs/images/cards.png)

![深色紧凑列表](docs/images/dark.png)

</details>

## 检测与连接的区别

TailProbe 从本机 `tailscale status --json` 只读获取当前网络的设备快照与链路字段（`CurAddr`、`Relay`、`Active`、`LastSeen`、`DNSName`、`Tags`），排除本机与身份冲突的条目。它只使用该快照里的 Tailscale 地址，优先使用 IPv4，也支持 IPv6。每台设备只检查其生效的单个 TCP 端口（设备自定义端口优先，留空回退全局端口）。

| 列表状态 | 代表什么 | 下一步 |
| --- | --- | --- |
| 设备离线 | Tailscale 报告目标离线（有记录时附带最后在线时间） | 检查目标是否开机、联网并登录 |
| 待授权检测 | 当前会话尚未允许检查该节点 | 有权限时点「本次允许检测」 |
| 连接被拒绝 | 目标连接收到拒绝响应 | 核对 RustDesk 是否运行、端口是否一致 |
| 连接超时 | 在时限内未接通 | 检查直连设置和现有访问策略，单凭超时无法判定原因 |
| 端口可达 | 最近一次 TCP 建连成功 | 核对目标后再发起会话 |
| 结果已失效 | 旧结果无法继续使用 | 刷新并重新选择设备 |

**链路状态严格区分：** 仅在 `Online && Active` 且存在活跃直连地址时标记为「直连 (P2P)」；仅在 `Online && Active` 且直连地址为空、存在中继代号时标记为「中继 (DERP: 节点代号)」；在线但未活跃（`Online && !Active`）统一标记为「空闲 / 待建连」，不会把待建连节点误判为中继。

**点击连接时。** 无论从主窗口还是托盘快捷菜单发起，程序都会重新读取网络状态，核对节点身份、地址、授权与该设备的生效端口，默认现场复检一次端口。复检失败、设备发生变化或目标已隐藏时，立即阻止调用。通过后才把目标地址与生效端口（IPv4 `100.x.y.z:port` / IPv6 `[fd7a:...]:port`）交给本机可信的 RustDesk 客户端。

| 预检设置 | 默认值 | 可调范围 |
| --- | --- | --- |
| 周期 | 30 秒 | 5–3600 秒 |
| 单次超时 | 1500 毫秒 | 200–10000 毫秒 |
| 失败重试 | 1 次 | 0–2 次 |
| 直连端口 | 全局 TCP 21118 | 1–65535，支持按单台设备独立覆盖 |
| 连接前复检 | 开启 | 关闭后仅可复用同一策略下、未超过检测周期且不超过 15 秒的成功结果，仍会核对身份 |

外观偏好自动保存。调整预检参数后需点「应用预检设置」。详细步骤和常见故障见[快速上手](docs/QUICKSTART.md)。

## 数据、隐私与更新

- **本机数据与平滑升级**　客户端路径与文件指纹、设备偏好、外观和检测策略保存在程序旁的 `data/settings.json`。从 TailDesk 2.0.0 升级时直接保留并复用原 `data/settings.json`，配置损坏时会保留原文件并使用独立恢复配置。
- **网络活动**　TailProbe 仅使用本机 Tailscale CLI，并对符合条件的设备做单端口 TCP 预检。界面资源随程序打包。认证和会话交由 RustDesk，TailProbe 不保存远控密码。
- **导入导出**　导出文件位于 `data/exports/TailProbe-preferences-*.json`，可能包含设备备注、分组、自定义端口和稳定设备标识。导入仅接受版本 2 的偏好格式，拒绝凭据、客户端路径、文件指纹或开机启动授权。
- **开机自启平滑迁移**　默认不开机自启。用户在应用内确认后才写入当前用户的 `TailProbe` 启动项，并在开启或关闭时自动清理遗留的旧版 `TailDesk` 启动项，避免重复启动。
- **公开反馈**　请勿上传 `data/`、原始 `tailscale status --json` 输出、完整日志或未脱敏截图。提交问题时附上应用版本、系统版本、操作步骤、预期表现和去除设备信息后的报错即可。

<a id="build"></a>
## 从源码构建

目标平台为 Windows x64。准备 Node.js 22.12 或更高的 22.x、npm、Rust 1.91 或更新稳定版（MSVC x64）、含 C++ 桌面开发组件的 Visual Studio Build Tools、Windows SDK 和 WebView2。可参考 [Tauri 的 Windows 前置依赖说明](https://v2.tauri.app/start/prerequisites/)。

在 PowerShell 中执行以下命令。首次还原 npm 和 Cargo 依赖需要联网。

```powershell
git clone https://github.com/pufeng-yi/TailProbe.git
Set-Location "TailProbe"
npm ci --ignore-scripts --no-audit --no-fund
npm run build
Set-Location "src-tauri"
cargo build --release --locked --bin TailProbe
```

产物位于 `src-tauri/target/release/TailProbe.exe`。先生成 `dist/`，再从 `src-tauri/` 目录调用 Cargo，以便加载该目录的 [静态运行库配置](src-tauri/.cargo/config.toml)。构建目标是便携 EXE，不会生成安装器。

### 开发与验证

以下命令从**仓库根目录**分别执行。界面验证需要已安装的 Microsoft Edge，Rust 回归脚本另需 Python 3。测试产生的本地结果位于 `evidence/`，不应提交。

| 命令 | 用途 |
| --- | --- |
| `npm run preview` | 在本机浏览器查看已构建的界面，使用固定模拟设备。浏览器演示不会启动真实客户端。 |
| `npm run test:ui` | 用 Playwright 和无界面 Edge 验证布局、链路与端口标记、单设备检测、快捷复制、设备编辑、配置导入和设置保存。 |
| `python tools/verify_rust.py` | 构建测试替身，运行 Rust 回归，包括单设备自定义端口、链路分类、单设备检测、托盘菜单排序、启动项迁移与回环连接。 |
| `python tools/verify_rust.py --timer` | 单独验证两个默认的 30 秒调度周期。 |
| `./src-tauri/target/release/TailProbe.exe --self-test` | 在创建主窗口前执行模拟自检，报告写在程序旁的 `TailProbe.self-test.json`。 |

界面截图由生产前端在模拟模式下生成。自动测试不等同于在两台真实设备上完成远程登录或文件传输。维护参数 `--verify-local` 会读取本机 Tailscale 状态并尝试检查本人在线节点，因此未列入上述隔离测试。

### 源码导航

| 目录或文件 | 职责 |
| --- | --- |
| [src/](src/) | React 与 TypeScript 界面、节点摘要、自定义端口编辑、快捷复制、Tauri 调用和浏览器演示 |
| [network.rs](src-tauri/src/network.rs) | 解析设备快照、提取只读链路状态与节点元信息、核对身份和地址 |
| [engine.rs](src-tauri/src/engine.rs) | 调度预检、单设备即时检测、按设备生效端口复核与启动防重入 |
| [clients.rs](src-tauri/src/clients.rs) | 定位客户端、检查签名与文件指纹、格式化 IPv4/IPv6 端点并调用 CLI |
| [storage.rs](src-tauri/src/storage.rs) | 配置读写、恢复、导入导出和旧版兼容迁移 |
| [startup.rs](src-tauri/src/startup.rs) | 当前用户开机自启管理及旧版 `TailDesk` 启动项自动清理 |
| [desktop.rs](src-tauri/src/desktop.rs) | 原生窗口、动态托盘快捷菜单、退出流程与 Tauri 命令 |
| [tools/](tools/) | 可复用的界面检查和后端回归脚本 |

## 许可与反馈

项目采用 [MIT 许可证](LICENSE)。第三方组件的许可与源码获取方式见 [依赖说明](docs/DEPENDENCIES.md) 和 [许可清单](THIRD-PARTY-LICENSES.txt)。TailProbe 是独立项目，与 Tailscale 和 RustDesk 无官方隶属关系。

欢迎通过 [Issues](https://github.com/pufeng-yi/TailProbe/issues) 反馈问题或建议。提交改动时请说明使用场景、验证方式及影响范围，演示数据请使用虚构设备。
