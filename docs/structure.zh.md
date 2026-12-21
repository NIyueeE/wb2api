# 项目结构

> [English](structure.md) | 简体中文

| 路径 | 用途 |
|------|------|
| `src/main.rs` | CLI：只有一个命令 `serve`，外加绑定参数 |
| `src/lib.rs` | crate 根：模块清单、再导出、扩展点说明 |
| `src/config.rs` | 精简运维设置面、环境变量优先的可选 `config.json` 与内部常量 |
| `src/error.rs` | 错误类型及其 OpenAI / Anthropic 映射 |
| `src/realm.rs` | 国内上游端点，以及可固定的 base |
| `src/identity.rs` | 桌面端 / VSCode / CLI 三套出站头族 |
| `src/account.rs` | 凭证模型、JWT 声明、出站头集 |
| `src/store.rs` | `accounts/` 下每个账号一个 JSON 文件 |
| `src/storage.rs` | 凭证与口令文件的原子写入，权限仅属主 |
| `src/pool.rs` | 手动/自动选号、会话亲和、冷却、风控暂停与在飞名额 |
| `src/http.rs` | 共享 `reqwest` 客户端与 JSON 辅助函数 |
| `src/auth.rs` | 设备流登录与令牌轮换 |
| `src/clock.rs` | 固定北京时间（UTC+8）辅助函数，不依赖宿主机时区 |
| `src/password.rs` | 管理口令：PBKDF2 摘要、校验、修改 |
| `src/panel.rs` | 面板管理的设置与 API Key，保存于 `accounts/panel/settings.json` |
| `src/credits.rs` | 积分快照：解析、汇总、实时到期、扫描锁与刷新 |
| `src/session.rs` | 内存会话与登录限流预算 |
| `src/catalog.rs` | 模型目录及其内置兜底快照 |
| `src/upstream/mod.rs` | `ChatChannel` trait：测试与替换通道的接缝 |
| `src/upstream/body.rs` | 出站请求体构造、工具 schema 归一、工具调用修复与思考历史 |
| `src/upstream/sanitize.rs` | 消息、工具描述和工具参数中的客户端指纹清洗 |
| `src/upstream/open.rs` | 带重试、故障转移、令牌刷新与风控处理的 `WorkBuddy` 通道 |
| `src/upstream/sse.rs` | 帧读取与非流式折叠 |
| `src/api/mod.rs` | 路由、共享状态、面向客户端的错误映射 |
| `src/api/openai.rs` | `GET /v1/models`、`POST /v1/chat/completions` |
| `src/api/claude.rs` | `POST /v1/messages`、`POST /v1/messages/count_tokens` |
| `src/api/admin.rs` | `/admin/*` 路由：登录、账号、设置、API Key、池模式、刷新、福利 |
| `src/api/responses.rs` | `OpenAI` Responses 路由及其翻译 |
| `src/api/credits.rs` | 积分路由 |
| `src/api/logs.rs` | 日志路由：尾行与实时流 |
| `src/api/stats.rs` | 计数器中间件与统计路由 |
| `src/api/models.rs` | 运维视角的目录：来源、倍率、上限与能力 |
| `src/api/cors.rs` | 浏览器来源策略 |
| `src/observe.rs` | 日志环，以及喂它的 `tracing` layer |
| `src/stats.rs` | 自启动以来的请求、令牌、积分与账号计数器 |
| `src/throttle.rs` | 按账号、按模型的冷却及其窗口 |
| `src/api/throttles.rs` | 冷却路由：读与解除 |
| `src/api/models_config.rs` | 对外模型列表：读、设、清 |
| `src/api/translate.rs` | Anthropic ⇄ Chat Completions 转换 |
| `src/api/stream.rs` | 两个面向客户端的 SSE 转换器 |
| `src/api/session.rs` | 会话键提取，以及用于账号亲和的稳定开场 |
| `src/welfare/mod.rs` | 周期 runner、例程结果与到账后的积分刷新 |
| `src/welfare/tasks.rs` | 任务目录及其调用 |
| `src/welfare/events.rs` | 点亮任务的事件 payload |
| `src/welfare/routines.rs` | 签到、活跃、旅行、盲盒、连登管家 |
| `src/welfare/business.rs` | 领取类上游业务拒绝的终态分类 |
| `src/welfare/schedule.rs` | 北京日福利进度、重试退避、夜间窗口开启时间与每日边界 |
| `src/welfare/ledger.rs` | 持久的每账号成长任务台账与扫描器状态 |
| `src/scheduler.rs` | 按到期状态运行的后台循环、动态令牌刷新与自动积分扫描 |
| `tests/cli.rs` | 二进制冒烟测试 |
| `tests/api.rs` | 基于桩上游通道的路由测试，含嵌入面板与福利摘要 |
| `build.rs` | 当 `web/` 输入变化时运行 `bun run build`；缺 Bun 或前端依赖时给出明确失败 |
| `web/` | 控制台源码（Vite、React、TypeScript、Tailwind）；`bun.lock` 锁定依赖，`public/theme-init.js` 在首次绘制前设置主题/语言 |
| `web/biome.json` | 严格的前端 lint/格式化配置（Biome），由 `just web-check` 与 `just fmt` 使用 |
| `.bun-version` | `just setup`、共享 CI setup 与发布构建安装的 Bun 版本 |
| `Cargo.toml` | 清单：严格 `[lints]`、调好的 release profile、包元数据 |
| `Cargo.lock` | 已提交（二进制工程的模板约定） |
| `rust-toolchain.toml` | `channel = "stable"` + clippy/rustfmt 组件 |
| `justfile` | `just setup`（hooks + Cargo 工具 + 固定版本 Bun + 前端依赖）/ `fmt` / `test` / `check`（本地 hooks）/ `verify`（CI/发布确定性门禁，含 `web-check`）/ `web-install` / `web-check` / `web-build` / `web-dev` / `build-release` / `image`（静态 musl + GHCR 冒烟）/ `deps` / `freshness` / `docs-gate-selfcheck` / `tag-check` / `tag` |
| `deny.toml` | cargo-deny 策略：许可证 / 禁用 / 公告 / 来源 |
| `githooks/pre-commit` | 快检：fmt、secrets、machete、docs、clippy；docs-only 改动走两门路径 |
| `githooks/pre-push` | 重检：audit、deny、test；docs-only 推送走 docs 门；推 `v*` tag 先跑发布评审 |
| `githooks/pre-tag` | 轻量发布评审：tag↔版本、`Cargo.lock`、changelog 形状、干净工作树 / tag 不存在、建议清单 |
| `githooks/docs-only` | 变更集分类器：全是 docs 路径 → 两门路径；CI 调用同一脚本 |
| `githooks/check-docs` | docs ↔ code 对齐门：双向命令、lint、recipe、镜像、CI/发布接线 |
| `githooks/check-secrets` | 对暂存变更（或 CI 里的提交区间）做密钥扫描 |
| `.github/actions/rust-setup/action.yml` | 复合 setup：Rust 工具链、缓存、cargo 工具、可选 `just`、固定版本 Bun 与前端依赖 |
| `.github/actions/rust-gates/action.yml` | 复合门禁：`just verify` / `build-release` / `deps` / `image` |
| `.github/targets.json` | 发布与 test-build 目标矩阵：Linux x86_64/arm64、macOS arm64/x86_64、Windows x86_64 |
| `.github/workflows/ci.yml` | CI：分类；diff 密钥扫描；共享 Rust 门禁；macOS/Windows 测试；actionlint/shellcheck/check-docs 自测；常驻的 `full check chain` 门 |
| `.github/workflows/release.yml` | 推 tag（`v*`）→ 预检 → 草稿 release + 五个归档/校验和 + SBOM + 受支持时构建证明 + GHCR 镜像 → 受保护发布 |
| `.github/workflows/test-build.yml` | 从共享目标配置手动发起的逐提交测试构建 |
| `.github/workflows/security.yml` | 每周/手动 `cargo audit` + `cargo deny`；建议性 `cargo outdated` |
| `.github/dependabot.yml` | 每周分组的 actions + cargo 依赖更新 |
| `AGENTS.md` | AI 编码智能体（以及人类）的规则 |
| `CONTRIBUTING.md` | 如何贡献 |
| `SECURITY.md` | 漏洞报告政策 |
| `LICENSE` | MIT |
| `Containerfile` | scratch 镜像；`BIN` 构建参数来自 `just image` |
| `.dockerignore` | 镜像构建上下文：只有二进制与 `Containerfile` |
| `deploy/wb2api.container` | 系统级 Podman Quadlet；从 GHCR 拉取 `ghcr.io/niyueee/wb2api:latest` |
| `deploy/compose.yaml` | Compose 服务；从 GHCR 拉取 `ghcr.io/niyueee/wb2api:latest` 并挂载 `./accounts` |
| `deploy/wb2api.service` | 直接运行发布二进制时使用的用户 systemd 单元 |
| `tests/check-docs.sh` | 自测：镜像坏掉必须失败 |
| `.editorconfig` | 跨编辑器格式化基础 |
| `.agents/skills/` | 项目级 skill 根：每个 `<name>/SKILL.md`（或 `<name>.md`）会被本仓库的会话发现；`.gitkeep` 让空目录被跟踪 |
| `docs/` | 模块化文档（本目录） |
| `accounts/` | 运行时凭证、管理口令摘要、面板设置与可选 `config.json`，已被 git 忽略 |

另见：[架构](architecture.zh.md) · [检查](checks.zh.md) · [Lint 策略](lint-policy.zh.md) · [发布](release.zh.md)
