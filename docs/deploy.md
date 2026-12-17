# Deployment

> English | [简体中文](deploy.zh.md)

`wb2api` ships as one static binary with the control panel embedded. There are
three supported deployment paths:

| Method | Use it when | Manifest |
|--------|-------------|----------|
| Podman Quadlet | a Linux host running Podman and systemd | `deploy/wb2api.container` |
| Compose | Docker Compose, or rootful Podman Compose | `deploy/compose.yaml` |
| Standalone binary | no container engine, or a user-level systemd service | `deploy/wb2api.service` |

Both container manifests pull the published image directly from GitHub
Container Registry (`ghcr.io/niyueee/wb2api`); they never build a local image. Images and
release archives are created by `v*` releases ([Release](release.md)); the
current release is `v0.1.0`. The repository is private, so its GitHub Release,
download links, SBOM and attestations are visible only to users with repository
access. The GHCR image is public, so container hosts can pull it without a
GitHub login. `:latest` follows stable releases, while prereleases publish only
their `vX.Y.Z-rc.N` tag. Pin a version tag for production.

## Before you start

- **Registry access.** The GHCR image is public, so the engine can pull it
  without a registry login. Release assets (archives, checksums, SBOM) remain
  private with the repository; sign in to GitHub to download them.
- **State directory.** Everything that must survive a restart lives in the
  accounts directory: OAuth credentials, the admin password digest, panel
  settings, managed API keys and optional `config.json`. Back it up as one
  unit and keep it mode `0700`. A fresh directory mints a new admin password
  on first start.
- **Container user.** The image runs as UID/GID `1000`, so a bind-mounted
  accounts directory must be writable by UID `1000`. The Quadlet example
  creates `/var/lib/wb2api/accounts` with that ownership; Compose users chown
  their bind directory; the standalone binary runs as the systemd user and the
  directory belongs to that user.
- **Networking and first start.** The process defaults to loopback
  `127.0.0.1:8788`. Containers set `WB_HOST=0.0.0.0` so the published port can
  reach the process; the examples publish only on host loopback
  `127.0.0.1:8788`. Put a TLS reverse proxy in front before exposing the admin
  panel to a network. On first start read the generated password from the
  service logs, open `http://127.0.0.1:8788/`, and replace it at the forced
  password-change screen. Health check:
  `curl -fsS http://127.0.0.1:8788/health`.
- **Configuration.** No config file is required. Pass `WB_*` environment
  variables in the service environment (`WB_API_KEYS`, `WB_ADMIN_KEYS`,
  `WB_CORS_ORIGINS`, `WB_MODELS`, `WB_POOL_MODE`, `WB_WELFARE_ENABLED`, ...) or
  mount `config.json` in the accounts directory. Panel-managed values are saved
  in that directory and win over environment seeds. The full settings reference
  is in [Architecture](architecture.md).

## Quadlet (Podman)

`deploy/wb2api.container` is a system-level Quadlet that pulls
`ghcr.io/niyueee/wb2api:latest`, runs `serve`, and bind-mounts
`/var/lib/wb2api/accounts`:

```bash
sudo install -d -o 1000 -g 1000 -m 700 /var/lib/wb2api/accounts
sudo cp deploy/wb2api.container /etc/containers/systemd/
sudo systemctl daemon-reload
sudo systemctl start wb2api.service
sudo journalctl -u wb2api.service -f
```

- Quadlet applies `[Install] WantedBy=multi-user.target` while the generator
  runs, so the service starts at boot without `systemctl enable`.
- If the GHCR package is private, run `sudo podman login ghcr.io` before
  starting. To pin a release, change `Image=` to
  `ghcr.io/niyueee/wb2api:vX.Y.Z`, then run
  `sudo systemctl daemon-reload && sudo systemctl restart wb2api.service`.
- The example publishes `127.0.0.1:8788:8788`. Change `PublishPort` to
  `0.0.0.0:8788:8788` only when a firewall and reverse proxy protect it.
- Add other environment variables as more `Environment=WB_API_KEYS=...` lines,
  or point `EnvironmentFile=` at a `0600` file.
- For a rootless user unit, install under `~/.config/containers/systemd/`, use
  a `%h` accounts path, `WantedBy=default.target` and
  `PodmanArgs=--userns=keep-id` (with the host login UID matching the image's
  UID 1000), then run the same commands with `systemctl --user` and
  `journalctl --user`. The system unit above avoids that UID mapping.

## Compose

`deploy/compose.yaml` defines one service that pulls
`ghcr.io/niyueee/wb2api:latest` and bind-mounts `./accounts` (relative to the Compose file)
to `/accounts`:

```bash
sudo install -d -o 1000 -g 1000 -m 700 deploy/accounts
docker compose -f deploy/compose.yaml up -d
docker compose -f deploy/compose.yaml logs -f wb2api
```

- Use `podman compose` instead of `docker compose` on a rootful Podman host.
- `deploy/accounts` is ignored by git. On SELinux hosts add `:Z` to the volume
  (`./accounts:/accounts:Z`).
- To pin a release, change `image:` to `ghcr.io/niyueee/wb2api:vX.Y.Z`
  and run `docker compose -f deploy/compose.yaml pull` followed by
  `docker compose -f deploy/compose.yaml up -d`.
- Bind paths are relative to the Compose file. For a production layout, copy
  the file to a deployment directory such as `/srv/wb2api/compose.yaml` and
  keep its `accounts` directory beside it (or use an absolute bind path).
- Rootless Podman Compose does not map UID 1000 identically; use the Quadlet
  path for rootless Podman. Docker Desktop maps bind ownership itself, so the
  `chown` step is Linux-specific.

## Standalone binary

Release archives are built by `v*` tags. Each target has an archive and a
matching checksum named `<name>.sha256` (for example
`wb2api-x86_64-unknown-linux-musl.sha256`); the Linux binaries are static musl:

| Platform | Archive |
|----------|---------|
| Linux x86_64 | `wb2api-x86_64-unknown-linux-musl.tar.gz` |
| Linux arm64 | `wb2api-aarch64-unknown-linux-musl.tar.gz` |
| macOS arm64 | `wb2api-aarch64-apple-darwin.tar.gz` |
| macOS x86_64 | `wb2api-x86_64-apple-darwin.tar.gz` |
| Windows x86_64 | `wb2api-x86_64-pc-windows-msvc.zip` |

Download, verify and install the Linux x86_64 archive (replace `v0.1.0` with
the release tag you are deploying):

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

The archive contains the `wb2api` binary plus `LICENSE`, `README.md` and
`CHANGELOG.md`. For a foreground run, use:

```bash
~/.local/bin/wb2api serve --accounts-dir ~/.local/share/wb2api/accounts
```

To keep it running as a user service, install `deploy/wb2api.service`:

```bash
mkdir -p ~/.config/systemd/user ~/.config/wb2api ~/.local/share/wb2api/accounts
chmod 700 ~/.local/share/wb2api/accounts
cp deploy/wb2api.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now wb2api.service
loginctl enable-linger "$USER"   # start at boot without an open login
journalctl --user -u wb2api.service -f
```

- The unit runs `wb2api serve --accounts-dir %h/.local/share/wb2api/accounts`
  and reads optional key/value variables from
  `~/.config/wb2api/wb2api.env` (`EnvironmentFile=-` ignores the file if it is
  absent). Keep it mode `0600` if it contains API or admin keys, for example
  `WB_HOST=127.0.0.1` and `WB_API_KEYS=...`.
- The default bind is loopback. To expose the service directly, add
  `WB_HOST=0.0.0.0` to the environment file and place a firewall/reverse proxy
  in front.
- To update, repeat the download and `install`, then run
  `systemctl --user restart wb2api.service`.
- On macOS and Windows, run the extracted `wb2api serve` directly (or wrap it
  in launchd / Task Scheduler); the systemd examples are Linux-only.

## Backups and upgrades

- Stop the service (or snapshot the directory atomically) before copying the
  accounts directory. It contains credentials, the password digest, panel
  settings and managed API keys; treat backups as secrets and keep mode `0700`.
- Never let two containers or processes share one accounts directory: the pool
  state and token refreshes are process-local.
- Upgrades keep the accounts directory. Container upgrades pull the new tag
  and recreate the container/unit; binary upgrades replace `wb2api` and restart
  the service. Pin a release tag and read the [CHANGELOG](../CHANGELOG.md)
  before upgrading.
- Verify the service after every change:
  `curl -fsS http://127.0.0.1:8788/health` and `GET /admin/session`.
