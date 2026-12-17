# 从本模板派生新项目

> [English](using-this-template.md) | 简体中文

`wb2api` 派生自
[`rust-agents-template`](https://github.com/NIyueeE/rust-agents-template)，
本仓库运行的严格 lint、分层 git hook、CI/CD 与发布流水线都来自它。本页记录
派生时改了什么，把模板机器和项目代码分开，方便同一套做法再用一次。

## 派生时改了什么

| # | 文件 | 改动 |
|---|------|------|
| 1 | `Cargo.toml` | `name` → `wb2api`，新的 `description` / `repository`，`version` 重置为 `0.1.0`。`[lints]` 与 `[profile.release]` 沿用模板，未动。 |
| 2 | `deny.toml` | license 白名单加 `CDLA-Permissive-2.0`：`reqwest` 的 `rustls-tls` 特性会带入 `webpki-roots`，它以数据许可发布内置的 Mozilla CA 根库。随后 `unused-allowed-license` 从 `allow` 改为 `deny`，并删掉两条什么都没覆盖的白名单项（`BSD-2-Clause`、`CC0-1.0`）：没人用的许可就是给未来某个同许可依赖留的常驻通行证。advisories ignore 记下 RUSTSEC-2026-0543：`chrono` 已无人维护，也没有修复版本。 |
| 3 | `justfile` | `image` 配方改为对二进制本身冒烟，而不是模板的那句问候语。最早只断言二进制名；这比模板的检查更弱——任何会打印自己名字的二进制都能过——所以现在跑 `--version` 并把输出钉在清单声明的版本上。 |
| 4 | `githooks/check-docs` | 随上面的 `justfile` 改动同步对应断言，仍然证明该配方真的运行了二进制。 |
| 5 | `tests/cli.rs` | 冒烟测试改为断言 `--help` 成功且输出含二进制名。 |
| 6 | `README.md` / `README.zh.md` | 项目标题、徽章、clone URL、范围与文档索引。 |
| 7 | `CHANGELOG.md` | 历史重置，项目从 `## [Unreleased]` 起步。 |
| 8 | `LICENSE` | MIT 许可与版权持有人。 |
| 9 | `.gitignore` | 增加 `/accounts/`（运行时凭证）与 `/reference/`（上游参考工程的本地 clone）。 |
| 10 | `web/`、`.bun-version`、`build.rs` | 项目界面：由 Bun 构建并嵌入二进制的 Vite + React + TypeScript + Tailwind 控制面板。`.bun-version` 固定 Bun；`web/biome.json` 是严格 Biome lint/格式化配置；`web/dist` 与 `web/node_modules` 不入仓。 |
| 11 | `deploy/` | 部署清单：从 GHCR 拉取镜像的 Podman Quadlet 与 Compose 文件，以及直接运行二进制的用户 systemd 单元。 |

其余全部是模板原样：`rust-toolchain.toml`、`deny.toml` 中除上面列出之外的
策略、`Containerfile`、`.editorconfig`、`githooks/*`（除上面那一处断言）、
`.github/**`（workflow、composite action、`targets.json`、`dependabot.yml`，
仅共享 Rust setup 增加安装固定版本 Bun）与 `tests/check-docs.sh`。继续保留
控制台的派生项目要把 `web/`、`.bun-version` 与 `build.rs` 一起带走，并保持
`web/dist` 不入仓。

## 再从本工程派生

同一份清单照样适用。二进制名、发布归档路径、test-build 产物路径与镜像构建
参数都来自 `Cargo.toml`；`tests/cli.rs` 的环境名用 `CARGO_PKG_NAME`。查找残留：

```bash
grep -rn "wb2api" . --exclude-dir={.git,target,accounts,reference}
```

然后：

```bash
just setup        # 激活 hooks + 安装工具
just check        # 完整检查链——会抓住任何漏掉的改名
git add -A && git commit -m "chore: rename project"   # pre-commit 在这里跑
```

## 日常开发

- 提交跑快检，推送跑重检（见 [Checks](checks.zh.md)）
- 门禁拦住改动时，先改代码。豁免只发生在代码层且需要理由
  （[Lint policy](lint-policy.zh.md)）
- 要出二进制，先 `just tag` 做本地评审并打 tag，再推送 `v*` tag
  （[Release](release.zh.md)）
- GHCR 镜像名跟随仓库名自动变化；如果派生项目要公开发布，记得在包的设置里
  把它改成 public
