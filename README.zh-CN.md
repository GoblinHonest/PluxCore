# PluxCore

**插件化内核，按宿主能力适配平台。**

[English](README.md) | 简体中文

PluxCore 只做核心：一个通用插件微内核。业务功能、界面渲染器
（包括 miuix）与宿主能力由插件或宿主提供。Wasm 包格式可复用；具体平台
能否运行取决于运行时后端、目标架构和宿主能力，不承诺无差别运行。

> 状态：内核 v0.1 已跑通（50 个测试、clippy 零警告）。客户端宿主壳
> 是脚手架，**尚未接入内核**：`composeApp` 只有 `KernelBridge`
> 接口和一个直接抛异常的 `UnboundKernelBridge` 占位实现，
> UniFFI 生成的 Kotlin 绑定尚未生成、尚未放入工程，Kotlin
> 客户端编译也**尚未验证**。1.0 前 API 可能调整。

## 为什么用 PluxCore

- **连 UI 都是插件**：业务插件声明界面结构，渲染插件负责绘制。
  设计上 miuix 是默认渲染器、可换成 Material、iOS 风格；目前
  只有 miuix 渲染代码（在客户端壳脚手架里，编译未验证），
  服务端不装渲染器、界面声明直接转 API 这条已实现。
- **跨端同一份插件（目标）**：Wasm 包一份，设计上 Android / iOS /
  桌面 / Web / 服务器 / Docker 全装；目前服务端路径已验证，
  客户端壳尚未接线（见状态行），还不能说写一次到处跑。
- **沙箱隔离**：插件在 Wasm 沙箱里运行，CPU（默认燃料计量，
  可选 epoch 截止）和内存都有上限；死循环、内存超限的调用被
  掐断并报错，宿主和其他插件不受影响。
- **权限守门**：插件在清单里声明要什么权限，宿主批准才给，
  没声明或没批准的一律拒绝，插件拿不到未授予的能力。
- **热插拔**：功能以 `.ppkg` 插件包交付，运行时安装、启用、
  停用、卸载，宿主不用重新发布、不用重启。

## 内核只做五件事

1. **装载**：校验清单、检查权限、编译 Wasm。
2. **生命周期**：`Off → Pending → Active`，停用回 `Off`，
   启用失败标记 `Failed`（停用后回 `Off` 可重试），卸载直接
   移除；依赖先行、逆序停用、失败隔离。（`Disposed` 目前只是
   契约枚举里的预留状态，运行时不可观察。）
3. **沙箱**：Wasmtime 引擎，默认燃料限流（可选 epoch 截止）
   + 内存封顶。
4. **权限**：清单声明、宿主批准、内核守门。
5. **通信**：插件不许直接串门，事件总线广播、服务注册表互调。

市场、配置、日志与持久化存储不是内核的职责——它们属于宿主，
或以官方插件形式提供。内核只提供插件隔离的内存键值存储能力，
落盘归宿主。内核不越界。

## 结构

| 目录 | 职责 |
| --- | --- |
| `crates/pluxcore-abstractions` | 契约层：清单、权限、生命周期、事件。插件作者只依赖它 |
| `crates/pluxcore-kernel` | 微内核：装载、生命周期、沙箱、权限、事件总线、服务注册表 |
| `crates/pluxcore-host-server` | 服务端宿主：HTTP 路由（安装/启停/卸载/调用/UI/资源）+ Docker 镜像 |
| `crates/pluxcore-ffi` | C ABI 嵌入接口（唯一允许 unsafe 的 crate，仅在 FFI 边界） |
| `crates/pluxcore-pack` | `.ppkg` 打包/签名/生成密钥工具 |
| `composeApp` | 客户端宿主壳脚手架：Kotlin Compose Multiplatform + miuix 渲染代码 + `KernelBridge` 接口与未绑定占位实现（尚未接入内核，Kotlin 编译未验证） |
| `rust/core` | UniFFI 导出的 `KernelHandle`，包装内核；生成的 Kotlin 绑定尚未放入 `composeApp`，所以还没把客户端壳接上 |

## 快速开始

```bash
cd crates
cargo test                          # 50 个测试：生命周期/权限/沙箱/包格式/host 函数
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

- **Wasm 插件**（主形态）：沙箱、热插拔，包格式可跨平台复用。需产出
  core Wasm 模块并导出约定接口（如 `fn(i64) -> i64`）；仓库提供
  Rust/C 模板，其他语言（Go、.NET、JS/TS 等）需自行适配 ABI，
  WASI/组件模型尚未接入。
- **原生插件**：宿主注册的编译期链接代码，提供性能和硬件访问。它运行在
  宿主信任域，不受 Wasm 沙箱保护，只应注册可信宿主代码。（当前 miuix
  渲染代码在客户端壳里，尚未以原生插件形式注册。）
- **资源插件**：主题、语言包、静态资源。

## 路线图

- [x] 内核：生命周期、沙箱、权限、事件总线、服务注册表
- [x] `.ppkg` 插件包格式与完整性校验
- [x] 界面声明协议（Rust，有测试）+ 客户端壳脚手架里的 miuix
      渲染代码（Kotlin 编译尚未验证）
- [ ] 客户端壳经 UniFFI 生成绑定接入内核（Rust `KernelHandle`
      导出与 Kotlin `KernelBridge` 接口已存在；`composeApp`
      只有 `UnboundKernelBridge` 占位实现——接口就绪不等于
      已接线）
- [x] 插件签名（Ed25519，信任发布者密钥）
- [x] 热升级带回滚；依赖排序批量启停
- [x] 服务端宿主（HTTP + Docker）+ C FFI（C ABI；.NET/Go/Swift
      可经 FFI 嵌入，未提供各语言绑定）
- [x] Host 函数：五种权限齐全（`clock` / `random` / `storage` / `notify` / `network`）
- [x] 性能预算（`cargo run --release --example bench`）
- [x] 热路径性能：导出函数缓存、编译模块缓存（同一插件只编译
      一次；上限 `Limits::module_cache_entries`，默认 128，FIFO 淘汰）、池化分配器、批量调用、AOT 磁盘缓存
      （`Kernel::with_aot_cache`；冷启动直接加载编译产物，不再重编译）
- [x] 插件模板 + 开发指南（中英文）
- [x] `pluxcore-pack` 打包工具（打包/签名/生成密钥）+ Counter
      示例插件，HTTP 全链路验证
- [x] 插件声明界面经内核读取（`call_ui`）与服务端转 API
      （`GET /plugins/{id}/ui`）
- [x] 三种插件形态齐全：Wasm、原生（宿主注册）、资源（原样下发）
- [x] Pulley 解释器后端（`Kernel::interpreter`），面向禁 JIT
      平台（iOS/Web）；同一份插件，速度慢一个量级
- [x] 可选 epoch 截止 CPU 上限（`Kernel::with_epoch_deadline`）：
      每次调用按墙钟截止而非燃料计量；计算密集插件更快，
      失控掐断精度更粗。默认仍是燃料计量

## 诚实边界

- 客户端还没接上：`composeApp` 是脚手架 + 未绑定占位桥，
  UniFFI 生成绑定未放入工程，Kotlin 编译未验证。今天能跑通
  并有测试守着的是内核与服务端路径。
- 内核不让烂代码变快；它提供性能地基
  （Rust + Wasm JIT + 按需装载）。
- Wasm 插件永远碰不到系统权限（文件、进程、硬件），
  那些属于原生插件和宿主。
- `net_fetch` 限制 URL 与响应体大小；宿主处理器仍须负责网络目标策略、
  超时和上游响应限制。
- 插件从 `pluxcore` 模块 import host 函数，内核只在清单声明
  且宿主批准对应权限时才链接：`pluxcore.clock() -> i64`
  （Unix 纪元以来的墙钟毫秒，需 `clock` 权限）、
  `pluxcore.random() -> i64`（宿主操作系统熵源的 64 位随机数，
  需 `random` 权限）、`pluxcore.storage_get/set`（插件隔离的
  内存键值存储，进程内停用/启用与升级后保留、不落盘，
  键数有上限默认 4096、超限的新键被忽略，需 `storage` 权限）、
  `pluxcore.notify(code)`（向宿主发通知码，队列有上限默认 1024、
  超限丢弃，需 `notify` 权限）。
  未声明就 import，启用直接失败（插件标记 `Failed`，不影响
  其他插件）。`pluxcore.net_fetch` 经宿主注入的处理器联网
  （需 `network` 权限），内核自己从不碰网络，策略（白名单/
  鉴权/限流）归宿主；没注入处理器时 fetch 返回 -1，URL 与
  输出缓冲区范围先按插件内存校验，越界返回 -3 且不调用
  处理器；URL 与响应体大小受 `Limits` 上限约束（默认 8 KiB /
  1 MiB，超限返回 -4 / -5）。原生插件是可信宿主代码，不受内核 CPU 上限约束；
  `net_fetch` 处理器能阻塞多久也归宿主管。
- 做不到的写在前面，不吹。

## 质量标准

- clippy all + pedantic 零警告；除 `pluxcore-ffi` 的 C ABI
  边界外，其余 crate 以 `#![forbid(unsafe_code)]` 禁用 unsafe
- 生命周期、权限、沙箱边界的主要路径有测试守着
- 契约只增不改，破坏性变更必须升大版本
- 架构文档见 [docs/architecture.md](docs/architecture.md)

## 许可

MIT
