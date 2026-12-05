<!-- Generated from docs/cells-development.md by scripts/sync-developer-docs.py. Edit the source handbook. -->

# Cells 开发手册

Cells 用 Rust 和 WebAssembly 开发独立、无状态的 HTTP cell. `cells-dev` 提供本地开发 (`dev`)、打包 (`pack`) 和配置 Schema (`schema`). 开发与打包需要 Rust/Cargo, 开发套件中的 SDK、示例和预编译工具足以完成业务开发与排错.

## 跑通示例

需要 Rust `1.99.0` 和 `wasm32-wasip2` 编译目标. 在克隆的 Cells 仓库根目录执行:

```sh
git clone https://github.com/opncool/cells.git
cd cells
make setup
./bin/cells-dev dev --manifest-dir examples/hello
```

CLI 自动编译, 在本机回环地址启动服务, 并输出实际 URL 与可直接复制的 curl 命令. 默认使用空闲端口, 默认 owner 为 `local`, cell 名称取自项目配置或 Cargo 包名.

`hello` 默认需要鉴权. 复制 CLI 输出的 `curl --config '…/curl.conf' 'http://…/local/hello/'` 命令即可调用; 将 URL 的末尾改为 `/local/hello/hello` 或 `/local/hello/echo` 可以体验对应路由. curl 配置由工具创建, 私有测试密钥不会打印在终端. 缺少该配置的请求返回 `401`.

默认监视源码、Cargo 配置、`cell.json` 和 `.env`. 修改后自动重建并更新服务; 构建失败时继续提供上一版可用服务, 修复后自动恢复更新. 首次配置或构建失败会明确退出. `Ctrl-C` 结束本地会话并清理其运行资料.

三个示例分别演示:

| 项目 | 内容 | 调用方式 |
| --- | --- | --- |
| `examples/hello` | 最小异步路由、请求上下文、非敏感环境配置 | `/hello`、`/echo`、`/status/418` |
| `examples/fanout` | 并发出站 HTTP | `POST /fanout`, JSON 为 `{"urls":["https://example.com"]}` |
| `examples/city-guide` | 多路公网 API 聚合与降级 | `/search?city=Tokyo&sort=distance_asc&limit=5` |

切换项目时修改 `--manifest-dir`. 城市向导使用公开 API, 默认无需业务 API Key; 访问公开 API 的耗时和可用性取决于网络与上游服务.

## 创建独立项目

先克隆 Cells 开发套件, 将 `CELLS_REPO` 设为该仓库的绝对路径. 业务项目可以放在任意目录, 后续命令均在业务 crate 根目录执行:

```sh
export CELLS_REPO="/path/to/cells"
"$CELLS_REPO/bin/cells-dev" --ensure
cargo new my-cell --lib
cd my-cell
```

`CELLS_REPO` 只用于定位开发套件中的 CLI 包装器. 也可使用已安装到 `PATH` 的同版本 `cells-dev` CLI. SDK 标签与 CLI 版本保持一致. 包装器按 `VERSION` 和 `SHA256SUMS` 下载、验证对应平台的开发程序, 下载归档附带许可证与第三方通知. 已有同版本程序可通过 `CELLS_DEV_BIN` 指定; `CELLS_DEV_CACHE_DIR` 可指定缓存目录. 下载或校验失败会明确退出, 不执行未验证的程序.

将 `Cargo.toml` 改为:

```toml
[package]
name = "my-cell"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
cells-sdk = { git = "https://github.com/opncool/cells.git", tag = "v0.4.0" }
serde = { version = "1", features = ["derive"] }
serde_json = "1"

[dev-dependencies]
futures = "0.3"

[profile.release]
opt-level = "z"
lto = true
codegen-units = 1
panic = "abort"
strip = true
```

在业务项目加入 `rust-toolchain.toml`:

```toml
[toolchain]
channel = "1.99.0"
targets = ["wasm32-wasip2"]
```

`src/lib.rs`:

```rust
use cells_sdk::{Request, Response};

async fn handle(req: Request) -> Response {
    match req.path() {
        "/" | "/hello" => {
            let greeting = std::env::var("GREETING")
                .unwrap_or_else(|_| "hello".to_owned());
            Response::json(200, &serde_json::json!({ "greeting": greeting }))
        }
        _ => Response::json(404, &serde_json::json!({ "error": "not found" })),
    }
}

cells_sdk::export!(handle);
```

在同一目录创建 `cell.json`:

```json
{
  "env": {
    "GREETING": "hello"
  }
}
```

启动本地开发:

```sh
"$CELLS_REPO/bin/cells-dev" dev
```

无需先编译, 也无需手工管理本地调用密钥. 按 CLI 输出的命令请求 `/hello`, 应收到配置中的 greeting.

## 项目配置

`cell.json` 是唯一项目配置文件, 位于业务 `Cargo.toml` 同目录. 文件可省略, `{}` 使用全部默认值. 字段可按需填写; JSON Schema 随开发套件提供于 `schema/cell.schema.json`, 也可通过 `cells-dev schema` 查看.

| 字段 | 含义与默认行为 |
| --- | --- |
| `name` | cell 名称, 默认使用 Cargo 包名 |
| `auth` | `private` 为默认值; `public` 允许匿名调用 |
| `cors` | 默认 `false`; 可设 `true` 或指定允许来源、方法和请求头的对象 |
| `env` | 非敏感环境变量及其字符串默认值 |
| `secrets` | 必需机密环境变量的名称数组; 不填写值 |
| `limits` | 可选的请求资源配额 |
| `execution` | 默认 `{"mode":"ephemeral"}`; 可信长 I/O 服务可选择 `shared` |
| `$schema` | 可选的编辑器 Schema 引用 |

名称与 owner 使用 `1..=128` 个 `[A-Za-z0-9._-]` 字符, 且不能为 `.` 或 `..`. 配置未知字段、非法变量名、重复机密名称和 `env`/`secrets` 重叠会被拒绝, 错误指出字段而不输出机密值.

非敏感配置示例:

```json
{
  "name": "my-cell",
  "auth": "public",
  "cors": {
    "allow_origins": ["https://example.com"],
    "allow_methods": ["GET", "POST"],
    "allow_headers": ["content-type"],
    "max_age_secs": 600
  },
  "env": {
    "GREETING": "hello",
    "UPSTREAM_BASE_URL": "https://api.example.com"
  },
  "secrets": ["UPSTREAM_API_TOKEN"]
}
```

启动 `dev` 时, `secrets` 中每个变量都必须由本地环境提供非空值. `pack` 只保留名称声明, 不需要提供机密值. 示例中的域名和变量是接入业务上游时的占位示例, 不影响前面的最小 cell.

### 环境变量与机密

业务代码每次请求通过 `std::env::var` 读取配置. 只注入 `env` 和 `secrets` 声明的变量, 不继承整个宿主机环境. 同名值优先级为:

`cell.json 的 env 默认值` < `项目 .env` < `启动 CLI 的进程环境`

例如, `cell.json` 已声明 `GREETING` 时, 可在项目 `.env` 写入 `GREETING=hello locally`, 或在当前终端设置 `GREETING` 覆盖它. 业务凭据通过声明在 `secrets` 中的名称从 `.env` 或进程环境读取. `.env` 与宿主进程环境中未声明的变量都会安全忽略, 不注入业务, 因此多个项目可以使用含有其他服务变量的环境文件.

项目配置中的变量名符合 `[A-Za-z_][A-Za-z0-9_]*`. `CELLS_` 前缀由运行环境保留,
其中 `CELLS_OWNER_SECRET` 可显式声明, 其他保留变量不能在 `env` 或 `secrets` 中声明.
需要 Owner 级访问能力的业务应将 `CELLS_OWNER_SECRET` 放入 `secrets`, 由本地环境或
私有部署配置提供; 获得此值意味着获得对应 Owner 权限. 未声明的变量不会注入业务.
运行环境提供 `CELLS_OWNER`, 并在配置了 cell 调用密钥时提供 `CELLS_SECRET`; 不将这些值写入响应或日志.

`cells-dev dev` 自动将 `/.env` 和 `/.cells/` 加入项目 `.gitignore`. `.env`、业务凭据、私有 curl 配置不得提交代码仓, 机密值不得出现在打包制品、错误响应或日志中. 本地调用鉴权由 CLI 管理, 与业务 `secrets` 变量分开.

### 执行模式与配额

| 配置 | 默认值 | 意义 |
| --- | --- | --- |
| `limits.max_concurrency` | `64` | cell 的请求并发上限 |
| `limits.cpu_ms` | `200` | 纯计算预算; 等待出站网络期间不扣减 |
| `limits.wall_ms` | `10000` | 单次请求总耗时上限 |
| `limits.memory_mib` | `32` | 单实例内存上限 |
| `limits.max_body_bytes` | `4194304` | 请求与响应报文大小上限 |

配额取正整数. `ephemeral` 为每请求独立执行的默认模式. 自有、可信且经过验证的长 I/O 服务可选择 `shared`, 业务仍保持无状态:

```json
{
  "execution": {
    "mode": "shared",
    "max_concurrent_per_instance": 200,
    "max_requests_per_instance": 10000,
    "instance_idle_ttl_ms": 30000
  }
}
```

上述三个 shared 参数分别允许 `1..=1024`、`1..=1000000`、`100..=3600000`, 省略时使用示例中的默认值. 修改 `cell.json` 后, 本地 dev 会话自动应用配置. 两种模式下的业务结果都需要通过实际请求验证.

## 开发命令

```sh
# 在业务 crate 根目录, 自动构建并监视更新
cells-dev dev

# 从其他目录选择业务项目
cells-dev dev --manifest-dir /path/to/my-cell

# 按需固定本地路由身份或回环监听地址
cells-dev dev --owner local --cell my-cell --bind 127.0.0.1:8080

# 单次构建后运行, 不监视后续变化
cells-dev dev --no-watch

# 选择另一个本地环境文件
cells-dev dev --env-file /path/to/local.env

# 本地 mock 位于回环地址时显式允许访问
cells-dev dev --outbound-allow-cidr 127.0.0.1/32

# 自动构建并生成开发制品
cells-dev pack
cells-dev pack --manifest-dir /path/to/my-cell --output /path/to/my-cell.tar.gz

# 查看或导出项目配置 Schema
cells-dev schema
cells-dev schema --output cell.schema.json
```

开发套件未安装到 `PATH` 时, 将这里的 `cells-dev` 替换为 `"$CELLS_REPO/bin/cells-dev"`. `--manifest-dir` 默认当前目录, `--cell` 可覆盖本次 cell 名称. `dev` 默认监听回环地址, 显式 `--bind` 可选择用于局域网预览的监听地址. 默认 `.env` 可缺省, 显式选择的环境文件应存在. `--env-file` 的相对路径以业务项目目录为基准; `--output` 的相对路径以执行命令时的工作目录为基准.

`pack` 默认输出业务项目 `.cells/artifacts/<name>.tar.gz`, 包含 `cell.json` 和 `module.wasm` 两个文件. 其中保留机密变量名, 不读取或装入本地机密值. 制品是独立于当前 dev 会话的开发输出.

## 业务运行契约

- 入口为 `async fn handle(req: Request) -> Response` 或其他实现 `IntoResponse` 的返回类型, 通过 `cells_sdk::export!(handle)` 导出; 编译目标为 `wasm32-wasip2`, crate 类型为 `cdylib`.
- 业务按 `/{owner}/{cell}/{path}` 访问. `req.path()` 已剥离 owner/cell 前缀, 空路径规范化为 `/`; Query 参数保持原值. `req.owner()`、`req.cell()` 和 `req.request_id()` 提供可信请求上下文.
- 请求级、用户级与机密数据只保留在请求处理范围内, 不进入跨请求可变全局状态. 配置和凭据逐请求读取, 使相同代码可在两种执行模式下保持一致行为.
- 使用 SDK 的异步出站与等待能力. 依赖原生系统线程或 Socket 的库不能直接用于该 Wasm 目标; 阻塞休眠与无法由运行环境驱动的永不就绪 Future 不适用于此异步入口.
- 出站 HTTP/HTTPS 默认允许公网访问; 本机回环、私网和云元数据受访问边界限制. 为上游设置超时, 对失败进行业务降级; 本地 mock 按需使用命令中的回环放行参数.
- 私有调用凭据通过 `X-Cells-Access-Secret` 提交, 由请求接入层校验后剥离, 业务不读取入站凭据. `req.owner()` 与 `req.cell()` 表示目标业务路由, 不表示调用者身份. 业务错误自行返回 HTTP 状态和响应体, 不伪造保留的 `x-cells-error` 响应头.

### 常用 SDK

| API | 用途 |
| --- | --- |
| `Request` | `method()`、`path()`、`query()`、`query_param()`、`headers()`、`body()`、`text()`、`json::<T>()` |
| `Response` | `new()`、`text()`、`bytes()`、`json()`、`with_status()`、`with_header()`、`with_body()` |
| `http::OutboundRequest` | `get/post/put/patch/delete(url)`、`header()`、`body()`、`json()`、`timeout_ms()` |
| `http::send(req).await` | 单次异步出站 HTTP |
| `http::send_all(reqs).await` | 并发出站, 按输入顺序返回结果 |
| `sleep_ms(ms).await` | 异步等待 |

业务示例:

```rust
use cells_sdk::http::{self, OutboundRequest};

let requests = vec![
    OutboundRequest::get("https://example.com/a").timeout_ms(3000),
    OutboundRequest::get("https://example.com/b").timeout_ms(3000),
];
let results = http::send_all(requests).await;
```

原生单元测试使用 `futures::executor::block_on` 驱动 handler, 覆盖路由、输入校验与业务降级. 非 Wasm 目标的出站请求返回 `unsupported_target`, 真实出站行为需要在 `cells-dev dev` 中验证.

## 验证与排错

在业务项目运行 `cargo test`, 并通过 `cells-dev dev` 实测核心 HTTP 行为、环境覆盖与鉴权边界. 需要交付开发制品时运行 `cells-dev pack`, 核对输出包含预期代码与配置, 且没有机密值.

| 现象 | 检查点 |
| --- | --- |
| 首次启动失败 | CLI 报告的配置字段、必需变量或 Rust 构建错误 |
| 修改后仍返回旧行为 | 终端中的重建结果; 构建失败会保留上一版服务 |
| `401 UNAUTHORIZED` | 采用当前 dev 会话输出的 curl 配置, 或确认项目是否应为 `public` |
| `404 CELL_NOT_FOUND` | 使用 CLI 输出的 owner/cell URL; 业务自己的 `404` 由 handler 路由决定 |
| `413 PAYLOAD_TOO_LARGE` / `502 RESPONSE_TOO_LARGE` | 报文大小与 `limits.max_body_bytes` |
| `429 TOO_MANY_REQUESTS` | cell 的并发量与 `limits.max_concurrency` |
| `502 EXECUTION_FAILED` | 业务 panic、内存超限或不受支持的异步操作 |
| `504 EXECUTION_TIMEOUT` | 纯计算预算、慢上游请求与总耗时配额 |

运行环境产生的错误带 `x-cells-error` 和 `x-request-id`, 响应为 `{ "name", "message", "data" }`. 诊断时使用错误码与请求 ID, 保持机密值不进入日志和反馈材料.
