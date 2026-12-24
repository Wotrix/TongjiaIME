---
name: tj-hot-deploy
description: Build and hot-deploy Tongjia IME release binaries (tj-win-svc.exe, optional tj_win_tsf.dll and tj-settings.exe) to dist\ with SHA256 and live PID verification. Use when deploying verified changes to the local Windows machine.
---

# 桐家本机热部署协议

## 执行步骤

1. 确认所有改动已通过 `tj-verify-gates` 验收，且已清理 `target/goal-bench/dbg_*` 临时诊断文件。
2. 按改动范围执行一键热部署脚本：
   - 仅改引擎/服务（未改 `tj-ipc` / `tj-win-tsf` / `tj-settings`）：
     ```powershell
     .\scripts\hot_deploy.ps1
     ```
   - 改了 `tj-ipc` / `tj-win-tsf` / `tj-settings`：
     ```powershell
     .\scripts\hot_deploy.ps1 -All
     ```
3. 脚本自动完成：Release 离线编译 → 优雅停服 → 安全替换二进制（绝不删除 `dist\` 下 `.backup-*` / `.old.*` 或模型数据）→ 拉起后台服务 → 核验 SHA256 一致性与存活 PID。

## 完成标准

- 每一个更新目标的 `target\release\*` 与 `dist\*` SHA256 完全一致；
- `tj-win-svc.exe` 进程稳定存活且输出有效 PID。
