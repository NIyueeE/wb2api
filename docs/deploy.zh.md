# 部署

> [English](deploy.md) | 简体中文

`wb2api` 以单个静态二进制发布，控制面板已嵌入其中。共有三种受支持的部署
方式：

| 方式 | 适用场景 | 部署文件 |
|------|----------|----------|
| Podman Quadlet | 使用 Podman 与 systemd 的 Linux 主机 | `deploy/wb2api.container` |
| Compose | Docker Compose，或 rootful Podman Compose | `deploy/compose.yaml` |
| 直接运行二进制 | 没有容器引擎，或使用用户级 systemd 服务 | `deploy/wb2api.service` |

两个容器部署文件都直接从 GitHub Container Registry 拉取已发布镜像
（`ghcr.io/niyueee/wb2api`），不会在本地构建镜像。镜像与发布归档由 `v*` tag 生成
（见[发布](release.zh.md)）；当前发布是 `v0.1.0`。仓库是私有的，所以 GitHub
Release、下载链接、SBOM 与 attestation 只对拥有仓库访问权限的用户可见；GHCR 包
也是私有。`:latest` 跟随稳定版发布，预发布只发布自己的 `vX.Y.Z-rc.N` tag。
生产环境请固定版本 tag。

## 开始之前

- **镜像仓库访问。** GHCR 包与发布产物都是私有的。拉取前先让容器引擎登录
  （`podman login ghcr.io` / `docker login ghcr.io`），下载发布产物前先登录
  GitHub。请保持本仓库的包为私有。
- **状态目录。** 需要跨重启保留的内容全部在 accounts 目录里：OAuth 凭证、
  管理口令摘要、面板设置、托管 API Key 和可选的 `config.json`。请把整个目录
  作为一个单位备份并保持权限 `0700`。全新的空目录会在首次启动时生成新的
  管理口令。
- **容器用户。** 镜像以 UID/GID `1000` 运行，所以绑定挂载的 accounts 目录
  必须对 UID `1000` 可写。Quadlet 示例按该属主创建
  `/var/lib/wb2api/accounts`；Compose 用户需要 chown 自己的绑定目录；直接
  运行二进制时，目录属于运行 systemd 服务的用户。
- **网络与首次启动。** 进程默认只绑定回环 `127.0.0.1:8788`。容器必须设置
  `WB_HOST=0.0.0.0`，发布端口才能到达进程；示例只发布到宿主机回环
  `127.0.0.1:8788`。对外暴露管理面板前请在前面放 TLS 反向代理。首次启动时
  从服务日志读取生成的口令，打开 `http://127.0.0.1:8788/`，在强制改密页替换
  它。健康检查：`curl -fsS http://127.0.0.1:8788/health`。
- **配置。** 不需要配置文件。在服务环境里传入 `WB_*` 环境变量
  （`WB_API_KEYS`、`WB_ADMIN_KEYS`、`WB_CORS_ORIGINS`、`WB_MODELS`、
  `WB_POOL_MODE`、`WB_WELFARE_ENABLED` 等），或把 `config.json` 挂载进
  accounts 目录。面板保存的值会写入该目录，并覆盖环境变量种子。完整设置表
  见[架构](architecture.zh.md)。

## Quadlet（Podman）

`deploy/wb2api.container` 是系统级 Quadlet，从
`ghcr.io/niyueee/wb2api:latest` 拉取镜像，运行 `serve`，并把
`/var/lib/wb2api/accounts` 绑定挂载进容器：

```bash
sudo install -d -o 1000 -g 1000 -m 700 /var/lib/wb2api/accounts
sudo cp deploy/wb2api.container /etc/containers/systemd/
sudo systemctl daemon-reload
sudo systemctl start wb2api.service
sudo journalctl -u wb2api.service -f
```

- Quadlet 会在 generator 运行时应用 `[Install] WantedBy=multi-user.target`，
  所以无需 `systemctl enable` 就会在开机时启动。
- 如果 GHCR 包是私有的，启动前执行 `sudo podman login ghcr.io`。要固定版本，
  把 `Image=` 改成 `ghcr.io/niyueee/wb2api:vX.Y.Z`，然后运行
  `sudo systemctl daemon-reload && sudo systemctl restart wb2api.service`。
- 示例发布 `127.0.0.1:8788:8788`。只有在防火墙和反向代理保护下，才把
  `PublishPort` 改成 `0.0.0.0:8788:8788`。
- 其他环境变量可追加 `Environment=WB_API_KEYS=...` 行，或用
  `EnvironmentFile=` 指向权限为 `0600` 的文件。
- 如需 rootless 用户单元，把文件安装到 `~/.config/containers/systemd/`，使用
  `%h` 下的 accounts 路径、`WantedBy=default.target` 和
  `PodmanArgs=--userns=keep-id`（宿主机登录 UID 需与镜像的 UID 1000 一致），
  然后使用 `systemctl --user` 与 `journalctl --user` 执行同样的命令。上面的
  系统级单元避开了这层 UID 映射。

## Compose

`deploy/compose.yaml` 定义一个服务，从
`ghcr.io/niyueee/wb2api:latest` 拉取镜像，并把相对于 Compose 文件的
`./accounts` 绑定挂载到 `/accounts`：

```bash
sudo install -d -o 1000 -g 1000 -m 700 deploy/accounts
docker compose -f deploy/compose.yaml up -d
docker compose -f deploy/compose.yaml logs -f wb2api
```

- 在 rootful Podman 主机上用 `podman compose` 替代 `docker compose`。
- `deploy/accounts` 已被 git 忽略。SELinux 主机给卷加上 `:Z`
  （`./accounts:/accounts:Z`）。
- 要固定版本，把 `image:` 改成 `ghcr.io/niyueee/wb2api:vX.Y.Z`，再运行
  `docker compose -f deploy/compose.yaml pull` 和
  `docker compose -f deploy/compose.yaml up -d`。
- 绑定路径相对于 Compose 文件。生产布局可以把文件复制到
  `/srv/wb2api/compose.yaml` 之类的部署目录，并把 `accounts` 目录放在它旁边
  （或使用绝对绑定路径）。
- rootless Podman Compose 对 UID 1000 的映射不同；rootless Podman 请使用
  Quadlet 方式。Docker Desktop 会自行映射绑定文件属主，所以 `chown` 步骤
  针对 Linux。

## 直接运行二进制

发布归档由 `v*` tag 构建。每个目标都有一个归档及匹配的校验和文件
`<name>.sha256`（例如 `wb2api-x86_64-unknown-linux-musl.sha256`）；Linux 二进制
为静态 musl：

| 平台 | 归档 |
|------|------|
| Linux x86_64 | `wb2api-x86_64-unknown-linux-musl.tar.gz` |
| Linux arm64 | `wb2api-aarch64-unknown-linux-musl.tar.gz` |
| macOS arm64 | `wb2api-aarch64-apple-darwin.tar.gz` |
| macOS x86_64 | `wb2api-x86_64-apple-darwin.tar.gz` |
| Windows x86_64 | `wb2api-x86_64-pc-windows-msvc.zip` |

以 Linux x86_64 归档为例下载、校验并安装（把 `v0.1.0` 换成实际部署的发布
tag）：

```bash
tag=v0.1.0
release=wb2api-x86_64-unknown-linux-musl
base="https://github.com/NIyueeE/wb2api/releases/download/${tag}"
curl -fsSLO "${base}/${release}.tar.gz"
curl -fsSLO "${base}/${release}.sha256"
sha256sum -c "${release}.sha256"
tar -xzf "${release}.tar.gz"
install -Dm755 wb2api ~/.local/bin/wb2api
```

归档里包含 `wb2api` 二进制以及 `LICENSE`、`README.md`、`CHANGELOG.md`。前台
运行：

```bash
~/.local/bin/wb2api serve --accounts-dir ~/.local/share/wb2api/accounts
```

要作为用户服务常驻运行，安装 `deploy/wb2api.service`：

```bash
mkdir -p ~/.config/systemd/user ~/.config/wb2api ~/.local/share/wb2api/accounts
chmod 700 ~/.local/share/wb2api/accounts
cp deploy/wb2api.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now wb2api.service
loginctl enable-linger "$USER"   # 无需登录也随开机启动
journalctl --user -u wb2api.service -f
```

- 该单元运行 `wb2api serve --accounts-dir %h/.local/share/wb2api/accounts`，
  并从 `~/.config/wb2api/wb2api.env` 读取可选的键值变量
  （`EnvironmentFile=-` 会在文件不存在时忽略）。如果其中含有 API 或管理
  密钥，保持权限 `0600`，例如 `WB_HOST=127.0.0.1` 与 `WB_API_KEYS=...`。
- 默认只绑定回环。如需直接对外暴露，在环境文件里加 `WB_HOST=0.0.0.0`，并在
  前面放置防火墙/反向代理。
- 升级时重复下载和 `install`，然后运行
  `systemctl --user restart wb2api.service`。
- 在 macOS 与 Windows 上直接运行解压出的 `wb2api serve`（或用 launchd /
  Task Scheduler 包装）；systemd 示例仅适用于 Linux。

## 备份与升级

- 复制 accounts 目录前先停止服务（或原子地给目录做快照）。它包含凭证、管理
  口令摘要、面板设置与托管 API Key；把备份当成密钥对待并保持权限 `0700`。
- 不要让两个容器或进程共用同一个 accounts 目录：池状态与令牌刷新都只存在于
  进程内。
- 升级时保留 accounts 目录。容器升级拉取新 tag 并重新创建容器/单元；二进制
  升级替换 `wb2api` 并重启服务。固定发布 tag，升级前阅读
  [CHANGELOG](../CHANGELOG.md)。
- 每次变更后检查服务：`curl -fsS http://127.0.0.1:8788/health` 以及
  `GET /admin/session`。
