# PluxCore

**插件化内核，按宿主能力适配平台。**

[English](README.md) | 简体中文

PluxCore 只做核心：一个通用插件微内核。业务功能、界面渲染器
（包括 miuix）与宿主能力由插件或宿主提供。Wasm 包格式可复用；具体平台
能否运行取决于运行时后端、目标架构和宿主能力，不承诺无差别运行。

> 状态：内核 v0.1。客户端宿主壳仍是脚手架，尚未接入内核；`rust/core`
> 是 UniFFI 桥接实验 crate，绑定生成与客户端集成仍待完成。1.0 前 API 可能调整。

## 为什么用 PluxCore

- **连 UI 都是插件**：业务插件声明界面结构，渲染插件负责绘制。
  miuix 是默认渲染器，可换成 Material、iOS 风格，服务端干脆不装，
  界面声明直接转 API。
- **跨端插件格式**：Wasm 包可复用；桌面与服务器是当前优先验证目标，
  Android / iOS / Web 仍需端到端验证。
- **沙箱隔离**：插件在 Wasm 沙箱里运行，CPU 燃料和内存都有上限，
  死循环、内存爆了只死自己，不拖垮宿主。
- **权限守门**：插件在清单里声明要什么权限，宿主批准才给，
  没声明的一律拒绝。第三方插件也偷不了数据。
- **热插拔**：功能以 `.ppkg` 插件包交付，运行时安装、启用、
  停用、卸载，宿主不用重新发布、不用重启。

## 内核只做五件事

1. **装载**：校验清单、检查权限、编译 Wasm。
2. **生命周期**：`Off → Pending → Active → Failed → Disposed`，
   依赖先行、逆序销毁、崩溃隔离。
3. **沙箱**：Wasmtime 引擎，燃料限流 + 内存封顶。
4. **权限**：清单声明、宿主批准、内核守门。
5. **通信**：插件不许直接串门，事件总线广播、服务注册表互调。

市场、存储、配置、日志不是内核的职责——它们属于宿主，
或以官方插件形式提供。内核不越界。

## 结构

| 目录 | 职责 |
| --- | --- |
| `crates/pluxcore-abstractions` | 契约层：清单、权限、生命周期、事件。插件作者只依赖它 |
| `crates/pluxcore-kernel` | 微内核：装载、生命周期、沙箱、权限、事件总线、服务注册表 |
| `composeApp` | 客户端宿主壳脚手架：Kotlin Compose Multiplatform + miuix 渲染插件（尚未接入内核） |
| `rust/core` | UniFFI 桥接实验 crate；绑定生成和客户端集成待完成 |

## 快速开始

```bash
cd crates
cargo test                          # 43 个测试：生命周期/权限/沙箱/包格式/host 函数
cargo run --example server_host     # 服务端宿主：热装插件、调用、热卸
```

服务端宿主示例输出：

```
[host] plugin acme.pricing active, provides pricing
[host] price_with_tax(10000) = 11000
[host] event order.created from acme.pricing: {"total":11000}
[host] plugin acme.pricing uninstalled, host still running
```

## 平台支持状态

| 平台 | 当前状态 | 关键限制 |
| --- | --- | --- |
| Linux / Windows / macOS | 优先验证 Wasmtime JIT | 按目标架构构建宿主 |
| Android | 适配中 | 需验证 NDK、ABI 与 Wasmtime 构建配置 |
| iOS | 适配中 | 需验证 Pulley 后端、静态库与签名流程 |
| Web | 方案验证中 | 浏览器插件运行时与宿主桥接尚未端到端接通 |
| Docker | 通过服务器宿主部署 | 受容器底层架构和系统依赖限制 |

## 插件形态

- **Wasm 插件**（主形态）：沙箱、热插拔，包格式可跨平台复用。
  任何能编译 Wasm 的语言都能写：Rust、Go、C、.NET、JS/TS。
- **原生插件**：编译期链接，提供性能和硬件访问。它运行在宿主信任域，
  不受 Wasm 沙箱保护，只应注册可信宿主代码。
- **资源插件**：主题、语言包、静态资源。

## 路线图

- [x] 内核：生命周期、沙箱、权限、事件总线、服务注册表
- [x] `.ppkg` 插件包格式与完整性校验
- [x] 界面声明协议 + miuix 渲染插件（客户端壳）
- [x] UniFFI 桥接实验 crate（客户端生成绑定和集成待完成）
- [x] 插件签名（Ed25519，信任发布者密钥）
- [x] 热升级带回滚；依赖排序批量启停
- [x] 服务端宿主（HTTP + Docker）+ C FFI（.NET/Go/Swift 嵌入）
- [x] Host 函数：五种权限齐全（`clock` / `random` / `storage` / `notify` / `network`）
- [x] 性能预算（`cargo run --release --example bench`）
- [x] 热路径性能：导出函数缓存、编译模块缓存（同一插件只编译
      一次）、池化分配器、批量调用、AOT 磁盘缓存
      （`Kernel::with_aot_cache`；冷启动直接加载编译产物，不再重编译）
- [x] 插件模板 + 开发指南（中英文）
- [x] 插件声明界面经内核读取（`call_ui`）与服务端转 API
      （`GET /plugins/{id}/ui`）
- [x] 三种插件形态齐全：Wasm、原生（宿主注册）、资源（原样下发）
- [x] Pulley 解释器后端（`Kernel::interpreter`），面向禁 JIT
      平台（iOS/Web）；同一份插件，速度慢一个量级

## 诚实边界

- 内核不让烂代码变快；它提供顶级性能的地基
  （Rust + Wasm JIT + 按需装载），上限拉满。
- Wasm 插件永远碰不到系统权限（文件、进程、硬件），
  那些属于原生插件和宿主。
- `net_fetch` 限制 URL 与响应体大小；宿主处理器仍须负责网络目标策略、
  超时和上游响应限制。
- 插件从 `pluxcore` 模块 import host 函数，内核只在清单声明
  且宿主批准对应权限时才链接：`pluxcore.clock() -> i64`
  （Unix 纪元以来的墙钟毫秒，需 `clock` 权限）、
  `pluxcore.random() -> i64`（宿主操作系统熵源的 64 位随机数，
  需 `random` 权限）、`pluxcore.storage_get/set`（插件隔离的
  键值存储，停用/启用与升级后保留，需 `storage` 权限）、
  `pluxcore.notify(code)`（向宿主发通知码，需 `notify` 权限）。
  未声明就 import，启用直接失败（插件标记 `Failed`，不影响
  其他插件）。`pluxcore.net_fetch` 经宿主注入的处理器联网
  （需 `network` 权限），内核自己从不碰网络，策略（白名单/
  鉴权/限流）归宿主；没注入处理器时 fetch 返回 -1。
- 做不到的写在前面，不吹。

## 质量标准

- clippy all + pedantic 零警告，unsafe 全面禁用
- 生命周期、权限、沙箱边界全部有测试守着
- 契约只增不改，破坏性变更必须升大版本
- 架构文档见 [docs/architecture.md](docs/architecture.md)

## 许可

MIT
