# Cells

用 Rust 和 WebAssembly 开发独立、无状态的 HTTP cell. 一个 `cell.json` 管理项目配置. `cells-dev` 提供 `dev / pack / schema`, 自动构建、运行并随修改更新, 并生成可交付的开发制品.

## 跑通本地示例

需要 Rust `1.99.0`; 仓库锁定工具链和 `wasm32-wasip2` 编译目标.

```sh
git clone https://github.com/opncool/cells.git
cd cells
make setup
./bin/cells-dev dev --manifest-dir examples/hello
```

复制终端输出的 curl 命令即可调用 hello. CLI 自动选择空闲回环端口, 管理默认 private 调用凭据, 并监视源码和配置更新. 修改后构建失败时, 上一版服务继续响应; `Ctrl-C` 结束会话.

尝试 `examples/fanout` 可体验并发 HTTP, `examples/city-guide` 可体验不需要 API Key 的公网城市向导. 选择示例只需修改 `--manifest-dir`.

## 开发自己的 cell

[开发手册](docs/cells-development.md) 是项目配置、环境变量、SDK、本地运行、打包与验证的统一说明. 它包含可直接构建的独立项目示例, SDK 与 CLI 当前版本为 `v0.4.0`.

| 路径 | 用途 |
| --- | --- |
| [docs/cells-development.md](docs/cells-development.md) | 完整开发手册 |
| [schema/cell.schema.json](schema/cell.schema.json) | `cell.json` 编辑器 Schema |
| [crates/cells-sdk](crates/cells-sdk) | Rust 异步 HTTP SDK |
| [bin/cells-dev](bin/cells-dev) | 自动下载与校验当前平台 CLI 的包装器 |
| [examples/](examples/) | hello、fanout、city-guide 三个可运行项目 |
| [skills/cells-development](skills/cells-development) | 可独立安装的 Coding Agent Skill |

## Coding Agent Skill

将 `skills/cells-development/` 复制或软链接到 Agent 的 Skills 目录. 随包开发手册由同一份主手册生成, 安装后可独立读取. 本仓库使用 `python3 scripts/sync-developer-docs.py --check` 检查同步, 修改主手册后以 `--write` 更新随包副本.

## License

SDK、文档、示例、脚本和 Cells 预编译程序采用 `MIT OR Apache-2.0` 双许可证, 详见 [LICENSE-MIT](LICENSE-MIT) 与 [LICENSE-APACHE](LICENSE-APACHE). 此仓库提供 SDK 源码与开发资料; 开发工具实现以预编译程序交付. 下载归档附带许可证和 `THIRD-PARTY-NOTICES.txt`, 第三方组件按各自的许可证提供.
