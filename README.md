<div align="center">
  <img src="src-tauri/icons/icon.png" width="64" height="64" alt="TailDesk 图标" />
  <h1>TailDesk</h1>
  <p><strong>在一个窗口里找到 Tailscale 设备，检查直连端口，打开 RustDesk。</strong></p>
  <p>Windows 10 / 11 x64 · 简体中文 · 免安装 · MIT</p>
  <p>
    <a href="https://github.com/pufeng-yi/TailDesk/releases/latest"><strong>下载 Windows 便携版</strong></a> ·
    <a href="docs/QUICKSTART.md">快速上手与排障</a> ·
    <a href="#build">从源码构建</a> ·
    <a href="https://github.com/pufeng-yi/TailDesk/issues">反馈问题</a>
  </p>
</div>

有时 Tailscale 显示电脑在线，RustDesk 却连不上。TailDesk 把设备在线状态和直连端口的检测结果放在同一行，让你在发起远控前就能看出区别。用备注或分组找到目标后，点「连接」打开远程桌面，点文件夹图标传输文件，无需来回复制 IP。

![设备列表中同时展示端口可达、待授权检测、连接超时和设备离线四种状态](docs/images/devices.png)

*图中设备名称、地址和检测结果均来自内置模拟数据。*

## 第一次使用

1. 在本机与目标设备上安装 [Tailscale](https://tailscale.com/download) 和 [RustDesk](https://rustdesk.com/)，确认本机已登录 Tailscale，能看到并有权访问目标设备。
2. 在**目标设备**的 RustDesk 安全设置中开启「直接 IP 访问」。记下端口，TailDesk 默认检查 TCP `21118`。详见 [Tailscale 官方配置指南](https://tailscale.com/docs/solutions/access-remote-desktops-with-rustdesk)。
3. 在**本机**下载 [TailDesk 2.0.0 Windows x64 便携包](https://github.com/pufeng-yi/TailDesk/releases/download/v2.0.0/TailDesk-2.0.0-windows-x64.zip)，完整解压到可写目录，运行 `TailDesk.exe`。目标设备无需安装 TailDesk。本机还需具备 [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/)。
4. 首次启动会检查客户端并刷新设备。如未识别到便携版客户端，在「设置 → 常规与配置」中指定本机程序路径并核实来源。若目标端改过端口，在「预检与连接」里填入相同的值并应用。
5. 搜索设备，核对名称与地址，点「连接」。在 RustDesk 中完成密码验证或等待对方同意。

> **端口可达 ≠ 认证成功。** 预检尝试建立 TCP 连接，成功后立即关闭，失败时按设置重试。它不识别远端程序，也不提交密码。正式会话由 RustDesk 建立。请仅在你拥有或获准管理的设备上使用。

### 校验下载

在 [v2.0.0 发布页](https://github.com/pufeng-yi/TailDesk/releases/tag/v2.0.0) 下载同一版本的 `SHA256SUMS.txt`。在下载目录打开 PowerShell，核对输出与清单中 ZIP 文件对应的哈希值。也可在解压后核对 `TailDesk.exe`。本版本未做 Windows 代码签名。

```powershell
Get-FileHash -Algorithm SHA256 -LiteralPath "./TailDesk-2.0.0-windows-x64.zip"
```

## 日常使用

| 你想做什么 | 操作 |
| --- | --- |
| 快速找到常用电脑 | 按设备名、备注或 IP 搜索。可以收藏、置顶、分组或隐藏设备。编辑完成后点「保存设备偏好」。 |
| 只看当前能连接到端口的设备 | 打开「仅看通过」。若列表变空，先取消这个筛选，再看具体状态。 |
| 区分网络和应用问题 | 对照设备状态与检测耗时。这里的毫秒数是端口检测耗时，不能当作远控画面延迟。 |
| 向目标电脑传文件 | 点设备右侧的文件夹图标，按 RustDesk 的文件传输流程完成授权。 |
| 自定义主界面 | 选择清爽列表、柔光卡片、深色紧凑或精简通过预设，再调节字号、圆角、强调色、密度和显示字段。 |
| 让应用安静地留在后台 | 默认关闭窗口会缩到系统托盘，双击托盘图标恢复。可以关闭托盘检测，或选择退出以完全停止定时检查。 |

<details>
<summary>查看柔光卡片、外观设置与深色紧凑布局</summary>

![柔光卡片视图和外观设置面板](docs/images/cards.png)

![深色紧凑列表](docs/images/dark.png)

</details>

## 检测与连接的区别

TailDesk 从本机 `tailscale status --json` 获取当前网络的设备快照，排除本机与身份冲突的条目。它只使用该快照里的 Tailscale 地址，优先使用 IPv4，也支持 IPv6。每轮只检查配置的一个 TCP 端口。

| 列表状态 | 代表什么 | 下一步 |
| --- | --- | --- |
| 设备离线 | Tailscale 报告目标离线 | 检查目标是否开机、联网并登录 |
| 待授权检测 | 当前会话尚未允许检查该节点 | 有权限时点「本次允许检测」 |
| 连接被拒绝 | 目标连接收到拒绝响应 | 核对 RustDesk 是否运行、端口是否一致 |
| 连接超时 | 在时限内未接通 | 检查直连设置和现有访问策略，单凭超时无法判定原因 |
| 端口可达 | 最近一次 TCP 建连成功 | 核对目标后再发起会话 |
| 结果已失效 | 旧结果无法继续使用 | 刷新并重新选择设备 |

**自动检查范围。** 默认仅检查同一 Tailscale 用户名下、在线、有有效地址、未共享且未打标签的设备。共享、带标签或无法确认归属的节点需要单独允许。本次许可不会随偏好导出，退出后失效。

**点击连接时。** 程序重新读取网络状态，核对节点身份、地址、授权与当前策略，默认再检查一次端口。复检失败、设备发生变化或目标已隐藏时，会停止调用。通过后才把目标地址与端口交给本机可信的 RustDesk 客户端。

| 预检设置 | 默认值 | 可调范围 |
| --- | --- | --- |
| 周期 | 30 秒 | 5–3600 秒 |
| 单次超时 | 1500 毫秒 | 200–10000 毫秒 |
| 失败重试 | 1 次 | 0–2 次 |
| 直连端口 | TCP 21118 | 1–65535，所有设备共用一个值 |
| 连接前复检 | 开启 | 关闭后仅可复用同一策略下、未超过检测周期且不超过 15 秒的成功结果，仍会核对身份 |

外观偏好自动保存。调整预检参数后需点「应用预检设置」。详细步骤和常见故障见[快速上手](docs/QUICKSTART.md)。

## 数据、隐私与更新

- **本机数据**　客户端路径与文件指纹、设备偏好、外观和检测策略保存在程序旁的 `data/settings.json`。配置损坏时会保留原文件，并尝试使用独立的恢复配置。
- **网络活动**　TailDesk 使用本机 Tailscale CLI，并对符合条件的设备做 TCP 预检。界面资源随程序打包。认证和会话交由 RustDesk，TailDesk 不保存远控密码。
- **导入导出**　导出文件放在 `data/exports/`，可能包含设备备注、分组和设备标识。导入仅接受版本 2 的偏好格式，不能授予客户端信任、共享检测许可或开机启动权限。
- **启动和迁移**　默认不开机自启。用户在应用内确认后才更改当前用户的启动项。升级前先从托盘退出并备份 `data/`。从 1.x 迁移时可将旧版 `TailDesk.settings.json` 放在新程序旁，首次启动只尝试迁移客户端信息，仍需核验。
- **公开反馈**　请勿上传 `data/`、原始 `tailscale status --json` 输出、完整日志或未脱敏截图。提交问题时附上应用版本、系统版本、操作步骤、预期表现和去除设备信息后的报错即可。

<a id="build"></a>
## 从源码构建

目标平台为 Windows x64。准备 Node.js 22.12 或更高的 22.x、npm、Rust 1.91 或更新稳定版（MSVC x64）、含 C++ 桌面开发组件的 Visual Studio Build Tools、Windows SDK 和 WebView2。可参考 [Tauri 的 Windows 前置依赖说明](https://v2.tauri.app/start/prerequisites/)。

在 PowerShell 中执行以下命令。首次还原 npm 和 Cargo 依赖需要联网。

```powershell
git clone https://github.com/pufeng-yi/TailDesk.git
Set-Location "TailDesk"
npm ci --ignore-scripts --no-audit --no-fund
npm run build
Set-Location "src-tauri"
cargo build --release --locked --bin TailDesk
```

产物位于 `src-tauri/target/release/TailDesk.exe`。先生成 `dist/`，再从 `src-tauri/` 目录调用 Cargo，以便加载该目录的 [静态运行库配置](src-tauri/.cargo/config.toml)。构建目标是便携 EXE，不会生成安装器。

### 开发与验证

以下命令从**仓库根目录**分别执行。界面验证需要已安装的 Microsoft Edge，Rust 回归脚本另需 Python 3。测试产生的本地结果位于 `evidence/`，不应提交。

| 命令 | 用途 |
| --- | --- |
| `npm run preview` | 在本机浏览器查看已构建的界面，使用固定模拟设备。浏览器演示不会启动真实客户端。 |
| `npm run test:ui` | 用 Playwright 和无界面 Edge 验证布局、筛选、设备编辑、配置导入和设置保存。 |
| `python tools/verify_rust.py` | 构建测试替身，运行 Rust 回归，包括本机回环连接、配置恢复、客户端参数和状态变化。 |
| `python tools/verify_rust.py --timer` | 单独验证两个默认的 30 秒调度周期。 |
| `./src-tauri/target/release/TailDesk.exe --self-test` | 在创建主窗口前执行模拟自检，报告写在程序旁的 `TailDesk.self-test.json`。 |

界面截图由生产前端在模拟模式下生成。自动测试不等同于在两台真实设备上完成远程登录或文件传输。维护参数 `--verify-local` 会读取本机 Tailscale 状态并尝试检查本人在线节点，因此未列入上述隔离测试。

### 源码导航

| 目录或文件 | 职责 |
| --- | --- |
| [src/](src/) | React 与 TypeScript 界面、偏好编辑、Tauri 调用和浏览器演示 |
| [network.rs](src-tauri/src/network.rs) | 解析设备快照、识别归属，核对身份和地址 |
| [engine.rs](src-tauri/src/engine.rs) | 调度预检、管理本次许可、废弃过期结果、连接前复核 |
| [clients.rs](src-tauri/src/clients.rs) | 定位客户端、检查签名与文件指纹、调用 CLI |
| [storage.rs](src-tauri/src/storage.rs) | 配置读写、恢复、导入和旧版迁移 |
| [desktop.rs](src-tauri/src/desktop.rs) | 原生窗口、托盘、退出流程与 Tauri 命令 |
| [tools/](tools/) | 可复用的界面检查和后端回归脚本 |

## 许可与反馈

项目采用 [MIT 许可证](LICENSE)。第三方组件的许可与源码获取方式见 [依赖说明](docs/DEPENDENCIES.md) 和 [许可清单](THIRD-PARTY-LICENSES.txt)。TailDesk 是独立项目，与 Tailscale 和 RustDesk 无官方隶属关系。

欢迎通过 [Issues](https://github.com/pufeng-yi/TailDesk/issues) 反馈问题或建议。提交改动时请说明使用场景、验证方式及影响范围，演示数据请使用虚构设备。
