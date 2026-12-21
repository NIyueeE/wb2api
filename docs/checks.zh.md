# 检查

> [English](checks.md) | 简体中文

检查在五个时机运行:

| 时机 | 检查门 | 重量 | 守护什么 |
|------|--------|------|----------|
| 每次提交 | `githooks/pre-commit` | 快 | 代码质量:fmt、secrets、machete、docs 同步、前端检查、clippy |
| 每次分支推送 | `githooks/pre-push` | 重 | 安全、依赖策略、测试 |
| 每个发布标签 | `githooks/pre-tag` | 轻 | 发布状态:标签↔版本、changelog 形态、干净树、人工清单 |
| 每次 PR / main 推送 | `ci.yml` | 全 | 确定性门、release 构建、三平台测试、镜像 smoke test、workflow/hook lint |
| 每周 / 手动 | `security.yml` | 审计 | 代码未变时的安全通告与依赖策略 |

pre-commit 是每次提交的快循环;pre-push 运行重检查;pre-tag 是简短的发布
就绪审查。只推标签时,审查跑完就停。被标记 commit 的重检查在它推分支时已经
跑过,在标签上重跑会让发布依赖本地机器。远端 release 流程不依赖本地 hook:
它证明标签的 commit 在 `main` 上,重跑确定性门与依赖策略,然后才构建产物。

`githooks/pre-tag` 不属于 `just check`:它需要发布态(带日期的 changelog 小节、
空的 `[Unreleased]`),在普通开发提交上必然失败。

## 工具

检查门依赖四个 cargo 工具外加 Bun 和 Biome;`just setup` 会自动安装缺失的
(并激活 git hook)、按 `.bun-version` 安装固定版本的 Bun,并在 `web/` 执行
`bun install --frozen-lockfile`:

```bash
cargo install cargo-machete cargo-audit cargo-outdated cargo-deny --locked
export BUN_INSTALL="$HOME/.local"
curl -fsSL https://bun.sh/install | bash -s "bun-v$(cat .bun-version)"
export PATH="$HOME/.local/bin:$PATH"
```

`cargo fmt` 和 `cargo clippy` 由 `rust-toolchain.toml` 声明的工具链自带。CI
安装 `cargo-machete`、`cargo-audit` 和 `cargo-deny`;定时安全流程还会安装
`cargo-outdated`,用于提示依赖新鲜度。每个使用共享
`.github/actions/rust-setup` action 的 job 还会经 `setup-bun` 安装固定版本的
Bun、读取 `.bun-version` 并执行 `bun install --frozen-lockfile`。
`build.rs` 在前端源码变化时运行 `bun run build`,所以 `cargo build`、
`cargo test`、`just verify`、`just build-release`、`just image` 和
`just web-check` 都需要同一套 setup。编译后的二进制内嵌构建好的控制台;
生产环境不需要 Bun、Node 或静态目录。

`bun install` 同时安装控制台的 lint 与格式化工具 Biome(由 `web/bun.lock`
固定,配置在 `web/biome.json`)。`just web-check` 运行 `tsc --noEmit`、
`biome ci --error-on-warnings .` 和 `bun test`;任何警告都是硬失败,对应
`cargo clippy -- -D warnings`。`just fmt` 运行 `cargo fmt` 加 Biome 的
`check --write` 修复。前端规则配置和放行规则见
[Lint 策略](lint-policy.zh.md)。

镜像 recipe(`just image`)额外需要 `musl-gcc`(Debian/Ubuntu 上的
`musl-tools` 包)、`rustup`,以及 `docker` 或 `podman`;它只能在 Linux 上运行。
CI 与 release 的镜像 job 会安装 `musl-tools`。

## 仅文档改动的快车道(`pre-commit` / `pre-push`)

当一次改动的所有路径都是 markdown、`docs/**` 或 `assets/**` 时,它动不了代码
门,所以两个 hook 在运行任何东西之前先用 `githooks/docs-only` 分类,改走两门
路径:

| 位置 | 运行 | 跳过 |
|------|------|------|
| `githooks/pre-commit` | `githooks/check-secrets`、`githooks/check-docs` | `cargo fmt`、`cargo machete`、`just web-check`、`cargo clippy` |
| `githooks/pre-push` | `githooks/check-docs` | `cargo audit`、`cargo deny`、`cargo test` |
| CI docs job | `githooks/check-secrets`(diff range)、`githooks/check-docs` | Rust 工具链与测试 |
| CI lint job | `actionlint`、`shellcheck`、`tests/check-docs.sh` | 无 |

这条快车道读取真实改动集。hook 读取暂存路径或推送的 commit 范围,`ci.yml`
调用同一个 `githooks/docs-only` 脚本,所以 hook 与 CI 对一次改动的分类一致。

仅文档改动仍会运行它可能弄坏的门:密钥扫描、文档对齐检查,以及
workflow/hook lint。

有歧义的情况一律走全链:空的改动集、没有远端可比的新分支、标签推送,以及
文档和代码混在一起的提交。

## 每次提交:`githooks/pre-commit`

| # | 检查 | 命令 | 用途 |
|---|------|------|------|
| 1 | fmt | `cargo fmt --all -- --check` | 代码格式 |
| 2 | secrets | `githooks/check-secrets` | 暂存区密钥扫描 |
| 3 | machete | `cargo machete` | 未使用的依赖 |
| 4 | docs | `githooks/check-docs` | 文档与代码对齐 |
| 4b | 前端 | `just web-check` | 严格 TypeScript + Biome lint/format + Bun 测试 |
| 5 | clippy | `cargo clippy --all-targets --all-features -- -D warnings` | 严格 lint |

某一行必须出现密钥形态的字符串时(如密钥格式说明文档),在该行加
`security-scan:allow` 标记并注明原因;`check-secrets` 会跳过它。仅文档改动
只运行第 2、4 道。

`githooks/check-docs` 还会校验 CHANGELOG 的骨架:恰好一个 `[Unreleased]`
小节、Keep a Changelog / Semantic Versioning 头部、每个版本小节都带日期。

## 每次分支推送:`githooks/pre-push`

| # | 检查 | 命令 | 用途 |
|---|------|------|------|
| 6 | audit | `cargo audit` | RustSec 安全通告 |
| 7 | deny | `cargo deny check` | 许可证 / 禁用项 / 通告策略 |
| 8 | test | `cargo test --quiet` | 测试套件 |

仅文档推送只运行文档门。携带 `v*` 标签的推送先跑发布审查;只推标签时到此
为止。新鲜度检查不再阻塞:它变成定时安全流程里的一行建议,因为上游发布新
版本不是本代码树的缺陷。

## 每个发布标签:`githooks/pre-tag`

`githooks/pre-tag` 是简短的发布审查。`just tag` 在本地创建标签前运行它,
`githooks/pre-push` 对推送里的每个 `v*` 标签运行它。推送路径针对标签的
commit,所以重推旧标签审查的是那个标签的状态,不是工作树。

| # | 检查 | 用途 |
|---|------|------|
| 9 | 标签名 ↔ `Cargo.toml` 版本;`Cargo.lock` 同步 | 发布身份 |
| 10 | 恰好一个带日期的 `## [x.y.z] - YYYY-MM-DD` 小节、有正文、`[Unreleased]` 为空 | 发布说明唯一来源 |
| 11 | 工作树干净、标签不存在(仅本地 `just tag`) | 标签就是发布状态 |
| 12 | 人工清单:changelog 审阅、docs 审阅、门全绿、发布是显式决定 | 人/agent 审阅 |

只推标签时,审查完就停。远端 release 流程不依赖本地 hook:它证明标签的
commit 在 `main` 上,重跑确定性门与依赖策略,然后才构建产物。

## CI:一个必需的检查门

`ci.yml` 在每次 PR 和每次推送到 `main` 时运行。`changes` job 用
`githooks/docs-only` 分类 diff 并发布 commit range。代码改动时:

- `rust gates` 扫描 range 里的密钥,然后运行 `.github/actions/rust-gates`:
  `just verify`、`just build-release`、`just deps`,并用 `just image` 构建
  静态 musl GHCR 镜像;共享 setup 同时安装固定版本 Bun 与前端依赖;
- `platform tests` 在 `macos-26` 和 `windows-2022` 上运行
  `cargo test --locked`,并用 `cargo build --release --locked` 构建 release
  配置;
- `lint` 运行 `actionlint`、`shellcheck -x githooks/* tests/check-docs.sh` 和
  `check-docs` 自测,两者都安装固定版本的发布二进制,不依赖 runner 的 apt 源。

Rust setup 与 gate 步骤是 `.github/actions/` 下的 composite action。CI、
release 和 test-build 共用同一条 setup 路径,工具链、缓存和工具安装不会在
工作流之间漂移。

仅文档改动时,`docs alignment` 扫描 range 里的密钥并运行
`githooks/check-docs`;`lint` job 仍然运行。所有路径都通过始终运行的
`full check chain` job 汇报,它就是分支保护里的必需 context,所以仅文档的
PR 不会因为等一个永远不会出现的检查而卡住。同样出于这个原因,工作流没有使用
workflow 级 `paths-ignore`:必需的 context 必须在每个 PR 上存在。

`just check` 是本地 hook 入口(pre-commit + pre-push)。`just verify` 是 CI 与
release preflight 使用的、无 Git 上下文的子集:fmt、docs、`just web-check`
(含 Biome)、clippy、带锁文件的测试。它不包含依赖网络的审计与新鲜度门。

## 定时安全

`.github/workflows/security.yml` 每周一 03:00 UTC 和手动触发。它在代码未变的
树上重跑 `cargo audit` 和 `cargo deny check`,所以最后一次 PR 之后发布的通告
仍会浮现。`cargo outdated --root-deps-only` 作为 `continue-on-error` 的建议
步骤运行,不阻塞。

## 一键运行

```bash
just check              # 本地 hook:pre-commit + pre-push
just verify             # CI/release 确定性门(不含网络审计)
just web-check          # 嵌入控制台:类型检查 + Biome + Bun 测试
just build-release      # release profile(LTO/panic=abort/strip)
just image              # 静态 musl 二进制 + scratch GHCR 镜像(smoke test)
just deps               # machete + audit + deny
just freshness          # 建议:直接依赖是否过期
just docs-gate-selfcheck # 坏掉的文档镜像必须失败
just tag-check          # 只跑发布审查,不创建标签
just tag                # 发布审查 + 创建本地 annotated v* 标签
```

`just check` 不包含发布审查:它是给普通开发提交用的。其他 recipe:`just fmt`
(自动修复)、`just test`。

## 检查门拦住改动时

先修代码。放行是最后手段,而且只作用于代码:优先 `#[expect(...)]` 而非
`#[allow]`,范围尽量小,并附原因注释。禁止削弱 `[lints]`、hook 或 CI。
详见 [Lint 策略](lint-policy.zh.md) 与 [AGENTS.md](../AGENTS.md)。
