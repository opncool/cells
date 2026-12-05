---
name: cells-development
description: >-
  基于 Cells 开发、修改、调试、运行和打包无状态 Rust WebAssembly HTTP cell,
  使用 cells-sdk、cell.json 与 cells-dev dev 验证实际业务行为.
---

# Cells 开发

围绕用户的目标交付能够编译、在本地运行并通过真实 HTTP 验证的 cell.

先定位业务 crate、现有 `cell.json`、Rust 工具链和与 SDK 同版本的 Cells CLI. CLI 可来自开发套件包装器、`CELLS_DEV_BIN` 或 `PATH`; 使用解析后的实际路径, 使业务目录与工具目录可以分开.

公开开发契约见随包 [开发手册](references/development.md). 它与 Cells 主手册同源生成, 包含可运行起点、配置、环境与机密声明、SDK 和排错依据. 按任务需要读取相应部分.

业务模块、路由和实现方式由任务决定. 保持真实运行边界: Wasm 异步入口、逐请求读取配置、请求私有数据不进入跨请求可变状态, 机密不进入代码、制品、响应或日志. 配置采用 `cell.json`, 本地执行与调用凭据由 CLI 管理.

以有意义的业务测试、实际本地 HTTP 结果和必要的打包结果判断交付, 覆盖任务涉及的路由、环境覆盖、鉴权与失败行为. 使用外部上游时核对真实响应与降级; 依赖缺失或尚未验证的部分如实说明. 根据失败证据修正后继续验证.
