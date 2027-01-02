# wb2api

> 一个把 workbuddy.cn（国内版）账号包装成 OpenAI / Claude 兼容 API 端点的 Rust
> 网关，附带每日福利自动领取。

[![CI](https://github.com/NIyueeE/wb2api/actions/workflows/ci.yml/badge.svg)](https://github.com/NIyueeE/wb2api/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

[English](README.md) | 简体中文

`wb2api` 用 Rust 重新实现 workbuddy.cn（国内版）反代的核心逻辑：设备流账号
登录、每日福利自动领取，以及 OpenAI / Claude Messages 兼容端点。请使用自己
拥有的账号，不要使用主账号。

## 免责声明

本项目是非官方、独立开发的项目，与腾讯、WorkBuddy 及其关联方不存在隶属、赞助
或认可关系；第三方名称与标识仅用于说明所对接的服务。

本软件按 MIT 许可“现状”提供，不作任何明示或默示的保证（包括但不限于适销性、
特定用途适用性与不侵权）。使用风险由你自行承担；你有责任遵守上游服务条款、
适用法律以及所用账号的规则。自动请求、领取福利等行为可能违反上游条款，并可能
导致限流、账号受限、数据丢失或服务中断。不要使用非你所有或未获授权的账号，也
不要用本项目滥用、过载或非法访问任何服务。

在法律允许的最大范围内，项目贡献者不对因使用或无法使用本软件而产生的任何损失、
账号限制、数据丢失、索赔或损害承担责任。本免责声明不排除或限制依据适用法律
不得排除或限制的责任。本免责声明不构成法律意见；公开部署或再分发前，请自行
咨询专业法律意见。

## 范围

网关只服务国内版 WorkBuddy 账号。它的中英双语控制台嵌入单二进制，直接挂在 `/`；
设计、构建和运维说明见 [控制面板](docs/panel.zh.md)。多 API Key 权限分发、媒体
生成、用量流水、更新检查、其他 provider 和国际版仍不在范围内。

本工程做的事：

- **账号登录**：对接 workbuddy.cn 插件端点的设备流 OAuth，支持刷新令牌
  轮换，凭证以 JSON 文件落盘。发起与轮询都走 HTTP
  （`POST /admin/login`、`GET /admin/login/{state}`），因为服务不停。访问
  令牌会在到期前 1 天主动续期（福利关闭时也照常）；上游拒绝的凭证会被标记为
  `login expired` 并带上上游给出的原因，且每 6 小时自动复核一次，所以过期的
  误判会自行恢复；真正失效的登录可在控制台重新登录，或用该账号的 `uid` 发起登录
  来换回。不支持静态 `ck_` / `pt_` API Key。
- **自动领取福利**：每日签到、对话活跃上报、成长任务、猫猫旅行、Buddy
  盲盒与连登管家；后台调度器按北京时间到期状态驱动，进度落盘、失败退避重试并显式
  处理夜间任务窗口，不再依赖固定时段表。成长任务只发零积分事件上报，元数据来自
  实时任务，模型来自实时免费目录，不写死可能计费的 id；持久的每账号活动任务台账
  与每 15 分钟扫描让一次性任务保持可见、可领取，面板里按账号显示活动任务；另有
  一次性 `POST /admin/welfare` 供手动跑一轮。手动完成的任务会在下一次扫描时自动
  领取。
- **API 端点**：`GET /v1/models`、`POST /v1/chat/completions`、
  `POST /v1/messages`（含 `count_tokens`）与 `POST /v1/responses`，流式与非流
  式皆可，底层是带故障转移、优先级和会话亲和（同一对话优先回同一账号）的账号池。
  出站请求会按上游更严格的规则整理：客户端指纹、工具 schema、工具调用配对、思考
  历史，以及 Responses 的压缩、自定义工具和 namespace。
- **账号池模式**：`auto`（默认）按最先到期的积分优先选中新对话，并在后台刷新过期
  的积分快照；`manual` 按运维设置的每个账号优先级排序。两种模式都保持会话粘滞，
  让上游提示缓存继续命中；`GET`/`PATCH /admin/pool` 可以查看或切换持久化的模式、
  清空旧绑定。
- **控制面板**：嵌入单二进制的单屏中英双语控制台，挂在 `/`。支持管理员口令登录、
  首次强制改密、设备码登录或导入凭证、重新登录已过期账号、实时账号池管理、创建/撤销 API Key、池模式、
  福利开关和展示模型设置（显示当前目录里每个模型的输入类型、思考档位、上下文/输出上限与能力，并把已选但目录已不再列出的模型标为已失效）、手动运行福利，以及自启动
  以来的运行概览（含按账号统计的上游报告积分消耗）和带实时日志尾、路由统计、模型
  冷却、配额窗口与只读部署信息的底部抽屉。登录时可选择在当前浏览器记住会话。内置
  中英切换与浅色/深色（默认跟随系统）主题。
- **运维路由**：`/admin/*` 是首要配置入口，首启不需要配置文件。它实时管理池子
  （导入、列表、启停、退役、刷新），创建和撤销 API Key，并把模型列表、池模式、
  福利开关等面板偏好持久化；口令在第一次启动时生成并只打印一次。刷新令牌或重新
  登录不会覆盖运维人员对账号的启停、优先级、福利开关和风控状态。
- **看得见**：积分余额及其资源包、每个模型的积分倍率、按账号统计的上游报告对话
  积分消耗、网关自己的日志，以及自启动以来的计数器，都能通过 HTTP 读
  （`/admin/credits`、`/admin/models`、`/admin/logs`、`/admin/stats`，还有实时的
  `/admin/logs/stream`）；另有来源策略，让托管在另一个源上的浏览器面板调得动
  网关（`WB_CORS_ORIGINS`）。已受理的对话会记录模型、账号前缀和耗时。

## 项目约束

- 六个功能组都服务于这个国区 WorkBuddy 反代，控制面板是首要配置入口。其他
  provider、国际版、多 API Key 权限、媒体生成、用量流水和更新检查仍不在范围内。
- 真实账号验证只使用 `/v1/models` 标记为 `isFree` 的模型，不使用付费模型做测试。
- 真实账号验证走自己账号的设备码流程。静态 `ck_` / `pt_` API Key 会被明确
  拒绝，只支持 OAuth 凭证。凭证、token 和管理会话不进入仓库、文档和聊天。
- 配置来自运维环境变量和可选的 `config.json`，加上面板管理的状态
  （`accounts/panel/settings.json`）；运行状态是 `accounts/` 下的 JSON 文件。
  没有数据库。
- 许可证是 MIT。发布由 `v*` 标签驱动；当前清单版本是 `0.1.5`，当前发布是
  `v0.1.5`（2026-12-31），`v0.1.0` 是首个发布。仓库、发布产物与 GHCR 镜像均为公开。

## 特性

- 最新 stable 工具链：`rust-toolchain.toml` 声明 `channel = "stable"`，
  rustup 在每台机器上解析最新 stable 版本，`clippy` 与 `rustfmt` 是必需组件。
- 严格 lint：`unsafe_code = "forbid"`；clippy `all` 与 `pedantic` 全部 deny。
  嵌入的控制台使用严格 TypeScript，并由 Biome 做 lint/格式化，启用 React、
  a11y 与类型感知规则且警告即失败（见 [Lint policy](docs/lint-policy.zh.md)）。
- 分层检查门禁：pre-commit 跑快检，pre-push 跑重检，CI 再加上发布构建、
  macOS/Windows 测试、镜像冒烟与 workflow/hook lint（见
  [Checks](docs/checks.zh.md)）。
- 受审的、tag 驱动的发布：`just tag` 先跑本地发布评审；推送 `v*` tag 会
  发布草稿 release，附带五个归档（Linux x86_64/arm64、macOS arm64/x86_64、
  Windows x86_64）、SHA-256 文件、CycloneDX SBOM、受支持时生成构建证明与 GHCR 镜像
  （见 [Release](docs/release.zh.md)）。
- Rust 2024 edition。
- 前端工具链：Bun 的版本固定在 `.bun-version`，由 `just setup` 安装；Vite 在
  编译期构建控制台，发布二进制运行时不依赖 JavaScript 运行时或静态目录。

## 快速开始

```bash
git clone https://github.com/NIyueeE/wb2api.git
cd wb2api

# 每个 clone 一次性 setup：激活 hooks + 安装 Rust 工具和固定版本 Bun
just setup   # （或手动：git config core.hooksPath githooks）

cargo run -- serve
# 在浏览器打开控制台：http://127.0.0.1:8788/

# 随时跑一遍完整的本地检查链（pre-commit + pre-push）
just check

# 可选：本地构建并冒烟测试容器镜像
# （Linux；需要 musl-tools 与 docker 或 podman）
just image
```

生产部署见[部署](docs/deploy.zh.md)：包含 Podman Quadlet、Compose 与直接运行
二进制三种方式；两个容器部署文件都直接从 GHCR 拉取已发布镜像。

`serve` 是唯一的命令。网关是常驻服务，所以登录账号、看池子、刷令牌和跑一轮
福利都是它上面的 HTTP 路由，不是一次性命令。`--host` 与 `--port`（或
`WB_HOST` / `WB_PORT`）决定绑定位置，默认回环地址。

```bash
# 第一次启动会生成管理口令并只打印一次；拿它换一个会话令牌
curl -s -X POST localhost:8788/admin/session \
  -H 'Content-Type: application/json' -d '{"password":"…"}'

# 登录账号：答案里带着要人打开的 URL
curl -s -X POST localhost:8788/admin/login \
  -H 'Authorization: Bearer <token>' -H 'Content-Type: application/json' \
  -d '{"realm":"cn"}'

# 然后轮询它返回的 state，账号就进轮询了
curl -s -H 'Authorization: Bearer <token>' localhost:8788/admin/login/<state>

# 或者直接导入桌面端导出的凭证，不用重启
curl -s -X POST localhost:8788/admin/accounts \
  -H 'Authorization: Bearer <token>' -H 'Content-Type: application/json' \
  -d @credential.json
```

[使用](docs/usage.zh.md) 走完整条运维路径：初始口令和它签发的会话、管理路由、
守着两半界面的静态与面板托管 API Key 及管理密钥、`/v1/models` 怎么在上游各
agent 的模型列表之间挑、每种路由家族一个可跑的例子，以及凭证失败时账号队列会
怎么做。[控制面板](docs/panel.zh.md) 说明嵌入控制台的界面、API 用法、构建流程与
开发方式。

## 文档

| 文档 | 内容 |
|------|------|
| [docs/architecture.zh.md](docs/architecture.zh.md) | 模块布局、请求流转、扩展点、配置 |
| [docs/usage.zh.md](docs/usage.zh.md) | 运维路径：账号、模型、端点、排查 |
| [docs/deploy.zh.md](docs/deploy.zh.md) | 部署：Podman Quadlet、Compose、直接运行二进制 |
| [docs/panel.zh.md](docs/panel.zh.md) | 嵌入控制台：界面、API 契约、构建与开发 |
| [docs/using-this-template.zh.md](docs/using-this-template.zh.md) | 本工程的来源，以及如何继续派生 |
| [docs/checks.zh.md](docs/checks.zh.md) | 门禁、docs-only 路径、分层 hook、CI |
| [docs/lint-policy.zh.md](docs/lint-policy.zh.md) | 每条 lint 及其级别、豁免规则 |
| [docs/release.zh.md](docs/release.zh.md) | tag 评审，然后是归档、校验和与 GHCR 镜像 |
| [docs/structure.zh.md](docs/structure.zh.md) | 仓库里每个文件是做什么的 |
| [HANDOFF.md](HANDOFF.md) | 智能体交接：当前状态、决策、待办 |
| [CONTRIBUTING.md](CONTRIBUTING.md) | 如何贡献 |
| [SECURITY.md](SECURITY.md) | 漏洞报告 |
| [AGENTS.md](AGENTS.md) | AI 编码智能体（以及人类）的规则 |

`docs/` 下每一页都有 `*.zh.md` 简体中文镜像，README 双语也互为镜像。仓库元
数据文件（`AGENTS.md`、`HANDOFF.md`、`CONTRIBUTING.md`、`SECURITY.md`、
`CHANGELOG.md`）按决定只用英文。

## 配置

每个设置都有 `WB_` 前缀的环境变量和默认值，裸跑 `serve` 不需要配置文件。凭证在
运行时写入 `accounts/`，永不提交。完整表格见
[架构](docs/architecture.zh.md)。

## 贡献

欢迎 PR。参见 [CONTRIBUTING.md](CONTRIBUTING.md)。

## 许可证

以 MIT 许可发布。详见 [`LICENSE`](LICENSE)。

© 2026 wb2api contributors
