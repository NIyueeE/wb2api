# 控制面板契约

> [English](panel.md) | 简体中文

这一页是浏览器控制面板的后端契约，说明哪些已经准备好、哪些还需要讨论；本仓库
目前不包含任何前端代码。

计划是面板优先配置：`wb2api serve` 在没有任何配置文件和必需环境变量时也能启动，
运维用首次启动打印的一次性口令登录，之后面板就是添加账号、创建 API Key、修改
偏好的首要入口；环境变量/配置文件继续承担部署与引导层。

## 不需要配置文件的首次启动

1. 在空的 `accounts/` 目录上启动 `wb2api serve`。它会创建 `accounts/auth.json`，
   并只打印一次一次性管理口令。
2. 用该口令调用 `POST /admin/session`，拿到会话令牌和 `mustChange: true`。
3. 用当前口令和新口令调用 `POST /admin/password`，替换口令并作废全部会话；重新
   登录。
4. 用设备码流程添加账号（`POST /admin/login`，轮询 `GET /admin/login/{state}`），
   或导入导出的凭证（`POST /admin/accounts`）。
5. `POST /admin/api-keys` 创建第一把客户端 Key。完整密钥只展示一次；此后 API 就
   要求带 Key。
6. 用 `PATCH /admin/pool` 或 `PATCH /admin/settings` 选择池模式和福利自动化；
   `GET /admin/models` 查看上游目录此刻提供的模型。

这些步骤都不需要写入或准备 `config.json`。面板管理的状态保存在
`accounts/panel/settings.json`（权限 `0600`，原子写入），在第一次面板改动时创建。

## 配置归属

| 类别 | 来源 | 例子 |
|------|------|------|
| 部署级 | 仅环境变量 / `config.json` | 监听地址、账号目录、管理密钥、CORS 来源、全局对话上限、上游测试接缝 |
| 面板管理 | 面板状态；新部署由环境变量/`config.json` 做种子 | 对外模型列表、池模式、福利开关、托管 API Key |
| 静态 API Key | 环境变量 / `config.json` | `WB_API_KEYS` / `api_keys`；与托管 Key 叠加，面板不显示完整值也不撤销 |

面板管理字段的生效顺序是：内置默认，然后 `config.json`，然后环境变量（启动种子），
最后是面板保存的值。因此面板保存的值跨重启存活并盖过种子；部署级字段不会被面板
写入。福利调度时间（00:05 重置保护点、23:30 截止、重试退避和 23:00–08:00 夜间
窗口）是内部的北京时间策略，不是面板字段；面板只暴露 `welfareEnabled` 开关。

账号目录下的状态布局：

| 路径 | 所有者 | 内容 |
|------|--------|------|
| `auth.json` | 网关 | 管理口令摘要 |
| `<uid>.json` | 网关 / 导入 | 一个账号凭证 |
| `panel/settings.json` | 网关 | 托管 API Key 和面板保存的偏好 |
| `config.json` | 运维，可选 | 引导/部署偏好和静态 Key |

备份账号目录时按整体备份；里面包含凭证、口令摘要、面板设置和托管 Key。

## API Key

- 面板创建的 Key 存在 `panel/settings.json`；完整值只在 `POST /admin/api-keys`
  的应答里出现。
- `GET /admin/api-keys` 返回掩码预览（`wb_abc…9f2c`）、id、名称、创建时间，以及
  静态/托管数量和 `open` 标志。
- 撤销走 `DELETE /admin/api-keys/{id}`。目前没有重命名或过期时间。
- `WB_API_KEYS` / `config.json` 的静态 Key 叠加生效，面板不列出完整值，也不能
  通过面板撤销。
- 没有静态 Key，且面板从未接管 Key 管理时，API 是开放的，对应裸首启；一旦有托管
  Key 或面板接管了 Key 管理，API 就要求 Key。撤销最后一个托管 Key 后 API 保持
  关闭，不会重新开放。
- API 路由接受 `Authorization: Bearer`、`x-api-key`、`api-key` 和
  `x-auth-token`。管理路由只读 `Authorization`，并且与 API Key 完全分开。

## 认证

- 管理路由接受口令会话令牌或静态 `WB_ADMIN_KEYS` 密钥；`WB_ADMIN_KEYS` 是部署
  自动化配置，不能从面板管理。
- `POST /admin/session` 返回 `{token, expiresInSecs, mustChange}`。
  `GET /admin/session` 为出示的会话令牌返回 `{valid, expiresInSecs, mustChange}`
  （管理密钥不是会话；面板使用口令会话）。
- 会话只在进程内，寿命 12 小时，最多同时 16 个。
- `POST /admin/password` 即使带管理密钥也要当前口令，修改后作废全部会话。
- 所有 `/admin/*` 应答都带 `Cache-Control: no-store`。不要把会话令牌放在 URL
  或查询串里。

## 约定

- 管理错误是 JSON `{"error": "..."}`，并带匹配的 HTTP 状态：输入非法 `400`；缺少
  或错误凭证 `401`；未知账号/Key/资源 `404`；风控暂停或登录预算 `429` 加
  `Retry-After`；持久化失败 `500`；上游登录失败 `502`。单账号刷新和积分扫描等
  命令本身成功但内部失败时，可以是 `200` 带 `ok: false` 字段。
- JSON 请求体上限是固定的 16 MiB，且必须是合法 JSON；畸形或超大请求体使用和公共
  API 相同的按家族错误形状（管理侧是 `{"error": ...}`）。
- 列表接口用 `data` 放行，需要时带计数（`count`、`managed`、`static`）。
  `GET /admin/models-config` 另外带 `advertising`、`shown`、`total`。
- 除字段名以 `Iso` 结尾外，时间戳是 Unix 秒；登录的 `ageSecs` 是已存在秒数。

## 端点总表

### 会话与配置

| 方法 | 路径 | 用途 |
|------|------|------|
| `POST` | `/admin/session` | 用管理口令换会话令牌 |
| `GET` | `/admin/session` | 检查会话令牌和 `mustChange` |
| `DELETE` | `/admin/session` | 作废当前会话 |
| `POST` | `/admin/password` | 修改口令并作废已有会话 |
| `GET` | `/admin/config` | 已解析部署设置、版本、Key 数量和 open 标志 |
| `GET` | `/admin/settings` | 当前生效的面板管理偏好 |
| `PATCH` | `/admin/settings` | 保存 models / pool mode / welfare 开关 |

`GET /admin/config` 返回面向运维的契约，而不是内部常量：

```json
{
  "version": "0.1.0",
  "bind": "127.0.0.1:8788",
  "accountsDir": "./accounts",
  "accounts": 1,
  "apiKeys": {"open": false, "static": 1, "managed": 1},
  "adminKeys": 0,
  "corsOrigins": [],
  "maxConcurrentChat": 8,
  "poolMode": "auto",
  "welfareEnabled": true
}
```

`GET /admin/settings` 和成功的 `PATCH` 返回同一形状；`PATCH` 接受 `models`、
`poolMode`、`welfareEnabled` 的任意子集，先校验再保存。切换池模式会清空对话绑定。

### API Key

| 方法 | 路径 | 用途 |
|------|------|------|
| `GET` | `/admin/api-keys` | 掩码托管 Key、静态数量和 `open` |
| `POST` | `/admin/api-keys` | 创建 Key（`{"name": "laptop"}` 可选）；完整 key 只返回一次，`201` |
| `DELETE` | `/admin/api-keys/{id}` | 撤销托管 Key |

### 账号与登录

| 方法 | 路径 | 用途 |
|------|------|------|
| `GET` | `/admin/accounts` | 完整账号池及其状态、积分和开关 |
| `POST` | `/admin/accounts` | 导入导出凭证；`201` |
| `PATCH` | `/admin/accounts/{uid}` | `enabled`、`tasksEnabled`、`priority` |
| `DELETE` | `/admin/accounts/{uid}` | 退役并删除凭证；`204` |
| `POST` | `/admin/accounts/{uid}/refresh` | 轮换一个账号的令牌 |
| `POST` | `/admin/accounts/refresh` | 轮换所有需要刷新的账号 |
| `GET` | `/admin/login` | 重新加载的面板找回待处理设备码登录 |
| `POST` | `/admin/login` | 发起设备码登录 |
| `GET` | `/admin/login/{state}` | 轮询一个登录（`pending`、`completed`、`expired`、`failed`） |
| `DELETE` | `/admin/login/{state}` | 取消登录 |
| `POST` | `/admin/welfare` | 立即跑一轮福利或指定例程；返回 `completed`、`deferred`、`failed` |

`GET /admin/login` 列出 `{state, authUrl, realm, platform, ageSecs}`。登录 state
有效十分钟，且只在内存中。

### 池、模型与积分

| 方法 | 路径 | 用途 |
|------|------|------|
| `GET` | `/admin/pool` | 模式、生效顺序、绑定与风控暂停 |
| `PATCH` | `/admin/pool` | 设模式、`clearAffinity`、`clearRestrictionHold` |
| `GET` | `/admin/models` | 最新上游目录、来源和倍率 |
| `GET` | `/admin/models-config` | 对外模型列表和目录预览 |
| `POST` | `/admin/models-config` | 替换对外模型列表 |
| `DELETE` | `/admin/models-config` | 恢复显示全部 |
| `GET` | `/admin/credits` | 池子的积分汇总快照 |
| `POST` | `/admin/credits` | 刷新快照；已有扫描在跑时 `busy: true` |
| `GET` | `/admin/credits/{uid}` | 一个账号的资源包；`?refresh=1` 先抓取 |

### 可观测与诊断

| 方法 | 路径 | 用途 |
|------|------|------|
| `GET` | `/admin/stats` | 自启动计数器、在飞 gauge 和路由耗时 |
| `GET` | `/admin/logs?since=&limit=` | 尚未看过的日志行，有界环 |
| `GET` | `/admin/logs/stream` | SSE 实时日志尾流 |
| `GET` | `/admin/throttles` | 在生的按账号/模型冷却 |
| `DELETE` | `/admin/throttles` | 解除全部冷却 |
| `GET` | `/admin/quotas` | 上游回报的配额窗口 |

### 面板用到的公共路由

`GET /health`（返回 `{status, version}`）、`GET /v1/models`、聊天与
Messages/Responses 路由，以及 `GET /v1/balance-summary`（用 API Key 而不是管理
凭证）。公共模型列表是显示筛选，不是访问控制；把模型藏起来不会禁用按其 id 的请求。

## 建议的面板形态（供讨论）

这不是承诺，只是按现有 API 最自然的页面集合：

1. **首次启动 / 登录**——口令页；`mustChange` 时进入改密页；刷新后恢复待处理登录。
2. **总览**——账号就绪度、`open`/Key 状态、池模式、余额快照、计数器与最近日志。
3. **账号**——设备码登录（展示 `authUrl` 并轮询）、导入、启停/任务/优先级开关、
   单账号刷新、删除确认、积分明细、手动福利。
4. **API Key**——带名称创建、一次性展示完整 Key 并提供复制、掩码列表、确认后撤销；
   `open` 为 true 或将要撤销最后一把 Key 时给出警告。
5. **设置**——对外模型选择器、池模式（注明切换会清空绑定）、福利开关；没有锁定
   项：面板保存值盖过环境种子。
6. **模型**——目录来源、免费/计费数量和倍率。
7. **日志 / 诊断**——日志尾流（`since` 轮询或 SSE）、可解除的冷却、配额窗口、计数器。

客户端注意：会话令牌放在内存或 `sessionStorage`，不要放 URL；发送
`Authorization: Bearer`；日志轮询用 `since=seq`；登录 state 每 1–2 秒轮询一次，
在 `completed`/`expired`/`failed` 时停止；管理调用 `401` 视为重新登录，但不要因为
`403`/`400` 自动清令牌；不要缓存 `/admin/*` 应答。

## 下次讨论的开放问题

1. **部署形态**：由网关直接托管构建后的面板（同源、免 CORS、目前还没有静态路由），
   还是单独部署并把 `WB_CORS_ORIGINS` 继续当部署配置？建议同源。
2. **开放 API 的开关**：当前规则是撤销最后一个托管 Key 后 API 保持关闭。是否要让
   面板提供明确的“回环无需 Key”开关，还是保持“只有从未配置 Key 时才开放”？
3. **管理自动化密钥**：`WB_ADMIN_KEYS` 继续只从环境变量读，还是允许面板创建/撤销
   带名字的管理自动化 Key？
4. **更多面板字段**：`maxConcurrentChat` 和 CORS 来源是否也要进面板（热生效或重启
   生效）？当前建议继续只做部署配置。
5. **Key 生命周期**：托管 Key 是否需要重命名、过期、权限范围或最后使用时间？
   当前只有名称、id、预览、创建时间和撤销。
6. **口令找回**：忘记管理口令目前仍要靠文件系统（删掉 `accounts/auth.json` 重启会
   生成新口令）。面板要不要提供恢复码，或者只要求手工备份？
7. **静态 Key 可见性**：静态 Key 目前只显示数量。是否需要提供掩码视图，还是数量
   就够了？

## 本次准备之外

没有前端代码，没有静态资源路由，没有聚合 dashboard 端点，没有管理 Key 管理，也
没有 Key 过期/权限范围。这些放在上面的讨论之后。
