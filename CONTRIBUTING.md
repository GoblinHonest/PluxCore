# Contributing to PluxCore

[简体中文](#简体中文) below.

## The one rule

**PluxCore is only the core.** No business logic, no UI, no network
stack in the kernel. If a feature can be a plugin, it must be a plugin.

## Quality bar

- `cargo clippy --all-targets -- -D warnings` — zero warnings,
  pedantic included.
- `unsafe` is forbidden in kernel and contracts.
- Lifecycle, capability and sandbox boundaries must have tests.
- Contracts (`pluxcore-abstractions`) only grow; breaking changes
  require a major version bump and a migration note.
- Every subsystem change updates `docs/architecture.md` and
  `docs/architecture.zh-CN.md` in the same commit.
- Commit messages explain why, and how the change was verified.

## Layout

- `crates/pluxcore-abstractions` — contracts. Plugin authors depend
  only on this.
- `crates/pluxcore-kernel` — microkernel implementation.
- `composeApp` — client host shell scaffold (miuix renderer).
- `rust/core` — native performance core scaffold.

Dependency direction is one-way: plugins → abstractions ← kernel ← host.
A plugin must never import another plugin; communicate through the
event bus and service registry.

## Honest boundaries

Document what the kernel cannot do, in the open, before users find
out the hard way.

---

## 简体中文

### 唯一规矩

**PluxCore 只做核心。** 内核不含业务、不含界面、不含网络。
能做成插件的功能，必须做成插件。

### 质量标准

- clippy 零警告（含 pedantic），CI 红了不许合并。
- 内核与契约层禁用 unsafe。
- 生命周期、权限、沙箱边界必须有测试。
- 契约只增不改；破坏性变更升大版本并写迁移说明。
- 子系统变更同提交更新中英文架构文档。
- 提交信息写清为什么改、怎么验证的。

### 结构与依赖方向

插件 → 契约 ← 内核 ← 宿主。插件之间不许互相引用，
通过事件总线和服务注册表通信。

### 诚实边界

做不到的写在文档前面，不吹。
