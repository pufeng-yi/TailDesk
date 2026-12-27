# 第三方组件与源码获取

TailProbe 2.1.0 的项目代码采用 [MIT 许可证](../LICENSE)。第三方组件保留各自的版权与许可，见 [第三方许可清单](../THIRD-PARTY-LICENSES.txt)。该清单覆盖锁文件中的依赖，也包括构建、测试和其他目标平台所需的组件。

## 对应版本

- Rust 包的版本与校验值见 [Cargo.lock](https://github.com/pufeng-yi/TailProbe/blob/v2.1.0/src-tauri/Cargo.lock)。可在源码的 `src-tauri` 目录运行 `cargo fetch --locked` 获取依赖。
- JavaScript 包的下载地址与完整性字段见 [package-lock.json](https://github.com/pufeng-yi/TailProbe/blob/v2.1.0/package-lock.json)。在源码根目录运行 `npm ci --ignore-scripts --no-audit --no-fund` 即可还原。
- 前端使用 React、Radix UI、Lucide、Tailwind CSS，组件组织参考 [shadcn/ui](https://github.com/shadcn-ui/ui)。桌面端使用 Tauri 2。Tailscale、RustDesk 和 WebView2 由用户单独安装，便携包中不含这些客户端或运行时。

## MPL 2.0 组件

下列链接提供锁定版本对应的未修改上游源码包。下载后可按 gzip 压缩的 tar 文件解包，或在 crates.io 查看各版本源码。许可条款见 [Mozilla Public License 2.0](https://www.mozilla.org/MPL/2.0/) 和随附的第三方许可清单。

| 组件 | 对应源码包 |
| --- | --- |
| cssparser | [0.37.0](https://static.crates.io/crates/cssparser/cssparser-0.37.0.crate) · [0.38.0](https://static.crates.io/crates/cssparser/cssparser-0.38.0.crate) |
| cssparser-macros | [0.7.1](https://static.crates.io/crates/cssparser-macros/cssparser-macros-0.7.1.crate) |
| dtoa-short | [0.3.5](https://static.crates.io/crates/dtoa-short/dtoa-short-0.3.5.crate) |
| option-ext | [0.2.0](https://static.crates.io/crates/option-ext/option-ext-0.2.0.crate) |
| selectors | [0.38.0](https://static.crates.io/crates/selectors/selectors-0.38.0.crate) · [0.41.0](https://static.crates.io/crates/selectors/selectors-0.41.0.crate) |

前端构建工具 Lightning CSS 的版本见 npm 锁文件，上游源代码见 [parcel-bundler/lightningcss](https://github.com/parcel-bundler/lightningcss)。
