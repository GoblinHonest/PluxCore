# 插件开发指南

万物皆插件，包括界面，处处可用。本指南带你从零做出一个
可签名、可热安装的 `.ppkg`。

## 1. 写插件

复制 `examples/plugin-template/` 改名。插件就是导出
`fn(i64) -> i64` 入口的 Wasm 模块，任何能编译到 Wasm 的语言
都行（Rust、Go、C、AssemblyScript 等）。

```bash
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown
```

## 2. 声明权限

`manifest.json` 声明插件需要什么，宿主决定批准什么；
未声明却 import host 函数，启用直接失败。

| 权限 | Host 函数 |
| --- | --- |
| `clock` | `pluxcore.clock() -> i64` |
| `random` | `pluxcore.random() -> i64` |
| `storage` | `pluxcore.storage_get/set`（插件隔离） |
| `notify` | `pluxcore.notify(code)` |
| `network` | `pluxcore.net_fetch(...)` 经宿主处理器 |

纯计算不需要任何权限。

## 3. 打包与签名

`.ppkg` = 清单 + Wasm + SHA-256 完整性校验；签名包再加
Ed25519 签名，宿主用可信发布者公钥验证。用
`pluxcore_kernel::package::pack` 与
`pluxcore_kernel::signing::sign_package`，开发期也可以直接
走服务端宿主的安装接口（未签名）。

## 4. 安装与热升级

- 服务端：`POST /plugins/install` 传 `.ppkg`，不用重启。
- 嵌入式：`Kernel::install_package` 后 `enable`。
- 升级：`Kernel::upgrade_package` 先验证新版本，启动失败
  自动回滚旧版本；插件存储在升级后保留。

## 沙箱规矩

- 每插件燃料（CPU）+ 内存上限；耗尽只掐断调用，不伤宿主。
- 永远碰不到文件、进程、硬件。联网只能经宿主处理器，
  策略归宿主。
- 插件不许直接串门；经宿主走事件总线和服务注册表。
