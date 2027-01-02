# 控制面板

> [English](panel.md) | 简体中文

网关自带一个嵌入浏览器的控制面板。它是挂在 `/` 的中英双语单屏控制台，使用
Bun + Vite + React + TypeScript 与 Tailwind 构建并编译进二进制。空 `accounts/`
目录启动 `wb2api serve` 就是首要配置路径：用首次启动打印的一次性口令登录、更换
它、添加账户、创建 API Key 并修改面板托管偏好。部署配置仍由环境变量/可选的
`config.json` 负责；界面是单页加浮层，不是多页仪表盘。

## 无配置文件的首次启动

1. 空 `accounts/` 目录启动 `wb2api serve`。它会创建 `accounts/auth.json`，并
   打印一次一次性管理员口令。
2. 打开 `http://<bind>/`（默认 `http://127.0.0.1:8788/`）。登录卡片用
   `POST /admin/session` 换会话令牌；使用初始口令时会得到 `mustChange: true`。
3. 强制改密界面用当前口令和新口令调用 `POST /admin/password`。服务端会撤销全部
   会话；界面清除本地令牌并要求用新口令重新登录。
4. 用设备码流程（`POST /admin/login`、轮询 `GET /admin/login/{state}`）添加
   账户，或导入导出的凭证（`POST /admin/accounts`）。
5. 在 API Key 卡片创建第一把密钥。完整密钥只展示一次，之后 API 就要求密钥。
6. 服务设置卡片切换池模式、福利自动化和展示模型。不需要也不会写入
   `config.json`。

面板托管状态保存在 `accounts/panel/settings.json`（权限 `0600`，原子写入），
在第一次面板修改时创建。

## 配置归属

| 类型 | 来源 | 示例 |
|------|------|------|
| 部署 | 仅环境变量 / `config.json` | 绑定地址、账户目录、管理密钥、CORS 来源、全局并发上限、上游测试 seam |
| 面板托管 | 面板状态，全新安装时由环境变量/`config.json` 播种 | 展示模型、池模式、福利开关、托管 API Key |
| 静态 API Key | 环境变量 / `config.json` | `WB_API_KEYS` / `api_keys`；与托管密钥叠加，不在面板完整展示或撤销 |

面板托管字段的解析顺序是：内置默认值 → `config.json` → 环境变量（引导种子）→
保存的面板状态。面板保存的值跨重启生效并压过种子。部署字段永不由面板写入。
福利调度时间（00:05 重置保护、23:30 截止、重试退避和 23:00–08:00 夜间窗口）
是内部北京时间策略，不是面板字段；面板只暴露 `welfareEnabled` 开关。

主题（`system` / `light` / `dark`）和语言（`zh` / `en`）是浏览器本地偏好，
存在 `localStorage`，永不发送给网关或由网关保存。会话令牌在内存中，并镜像到
`sessionStorage`；登录表单勾选“记住登录（本浏览器）”后改存 `localStorage`。它
同样只有 12 小时有效期，退出登录、改密或网关重启后失效；退出会同时清空两处。
绝不放进 URL 或 Cookie。

账户目录下的状态布局：

| 路径 | 所有者 | 内容 |
|------|--------|------|
| `auth.json` | 网关 | 管理员口令摘要 |
| `<uid>.json` 或 `acct-<hash>.json` | 网关 / 导入 | 一个账户凭证，含内部 `welfare` 进度；保留名或不安全 uid 使用哈希名 |
| `panel/settings.json` | 网关 | 托管 API Key 与保存的面板偏好 |
| `config.json` | 运维，可选 | 引导/部署偏好与静态密钥 |

请把整个账户目录作为备份单位；它包含凭证、口令摘要、面板设置和托管密钥。

## API Key

- 面板创建的密钥保存在 `panel/settings.json`；完整值只在 `POST /admin/api-keys`
  的响应中返回一次，界面把它连同复制操作和接入信息展示一次。
- `GET /admin/api-keys` 返回掩码预览（`wb_abc…9f2c`）、id、标签、创建时间，
  以及静态/托管数量和 `open` 标志。
- 撤销使用 `DELETE /admin/api-keys/{id}`。暂不支持改名或过期时间。
- `WB_API_KEYS` / `config.json` 的静态密钥是叠加的，不在面板列出或撤销。
- 没有静态密钥也没有面板托管密钥范围时 API 是开放的，与裸首启一致。只要存在
  一个托管密钥，或面板接管过密钥管理，API 就要求密钥。撤销最后一把托管密钥会
  让 API 保持关闭而不会重新开放；界面在确认前会说明这一点。
- API 路由接受 `Authorization: Bearer`、`x-api-key`、`api-key` 和
  `x-auth-token`。管理路由只读 `Authorization`，与 API Key 分离。

## 认证

- 管理路由接受口令会话令牌或 `Authorization` 里的静态 `WB_ADMIN_KEYS`。
  `WB_ADMIN_KEYS` 是部署自动化配置，不在面板编辑。
- `POST /admin/session` 返回 `{token, expiresInSecs, mustChange}`。
  `GET /admin/session` 对已出示的会话令牌返回
  `{valid, expiresInSecs, mustChange}`（管理密钥不是会话；面板用口令会话）。
- 会话保存在进程内存，存活 12 小时，最多保留 16 个。
- `POST /admin/password` 即使调用方持有管理密钥也要求当前口令，成功后撤销全部
  会话。写盘失败时仍返回 `ok: true` 并带 `warning`；界面会在登录页突出该警告。
- 每个 `/admin/*` 响应都带 `Cache-Control: no-store`。绝不要把会话令牌放进
  URL 或查询串。
- 面板把普通管理调用返回的 401 视为会话过期：清除令牌并带提示回到登录页。
  `POST /admin/password` 的 401 是当前口令错误的字段错误，不清会话；
  400/403/429/5xx 都保留会话。

## 约定

- 管理错误是 JSON `{"error": "..."}`，HTTP 状态匹配：`400` 输入非法、`401`
  缺少/错误凭证、`404` 未知账户/密钥/路径资源、`429` 限制保持或登录预算并带
  `Retry-After`、`500` 持久化失败、`502` 上游登录失败。逐账户刷新与积分扫描的
  结果可能是 `200` 加 `ok: false` 字段，因为命令本身成功。
- JSON 请求体上限固定 16 MiB，且必须是合法 JSON；畸形或超限的请求体与公开 API
  一样按路由家族返回错误（管理路由的词汇是 `{"error": ...}`）。
- 列表端点用 `data` 放行，并在有用处带计数（`count`、`managed`、`static`）。
  `GET /admin/models-config` 另有 `advertising`、`shown`、`total`。
- 除字段名以 `Iso` 结尾外，时间戳是 Unix 秒；登录 `ageSecs` 是年龄。界面显示
  时间统一按北京时间（UTC+8）渲染，与调度器和日志一致。
- 面板保留后端 `error` 原文用于排查，并在外层套本地化说明。它不缓存管理响应。

## 端点地图

### 会话与配置

| 方法 | 路径 | 用途 |
|------|------|------|
| `POST` | `/admin/session` | 用管理员口令换会话令牌 |
| `GET` | `/admin/session` | 检查已出示会话令牌与 `mustChange` |
| `DELETE` | `/admin/session` | 撤销已出示会话 |
| `POST` | `/admin/password` | 更换口令并撤销已有会话 |
| `GET` | `/admin/config` | 已解析的部署设置、版本、密钥计数与开放标志 |
| `GET` | `/admin/settings` | 当前生效的面板偏好 |
| `PATCH` | `/admin/settings` | 保存展示模型 / 池模式 / 福利开关 |

`GET /admin/config` 返回运维契约而非内部常量：

```json
{
  "version": "0.1.5",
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

`GET /admin/settings` 和成功的 `PATCH` 返回 `{models, poolMode,
welfareEnabled}`。`PATCH` 接受这些字段的任意非空子集，保存前校验。修改池模式会
清空会话绑定。

### API Key

| 方法 | 路径 | 用途 |
|------|------|------|
| `GET` | `/admin/api-keys` | 掩码托管密钥、静态数量与 `open` |
| `POST` | `/admin/api-keys` | 创建密钥（`{"name": "laptop"}` 可选）；完整密钥只返回一次，`201` |
| `DELETE` | `/admin/api-keys/{id}` | 撤销一把托管密钥 |

### 账户与登录

| 方法 | 路径 | 用途 |
|------|------|------|
| `GET` | `/admin/accounts` | 完整账号池：实时状态、积分、开关与福利进度 |
| `POST` | `/admin/accounts` | 导入导出的凭证；`201` |
| `PATCH` | `/admin/accounts/{uid}` | `enabled`、`tasksEnabled`、`priority` |
| `DELETE` | `/admin/accounts/{uid}` | 退役并删除凭证；`204` |
| `POST` | `/admin/accounts/{uid}/refresh` | 轮换一个账户的令牌 |
| `POST` | `/admin/accounts/refresh` | 轮换所有需要刷新的账户（含被拒凭证与到期时间未知的令牌） |
| `GET` | `/admin/login` | 供重载面板恢复的待完成设备码登录；重新登录时带目标 `uid` |
| `POST` | `/admin/login` | 发起设备码登录；可选 `uid` 表示重新登录该已有账号 |
| `GET` | `/admin/login/{state}` | 轮询一次登录（`pending`、`completed`、`expired`、`failed`；重新登录授权了别的账号时带 `mismatch: true`） |
| `DELETE` | `/admin/login/{state}` | 取消一次登录 |
| `POST` | `/admin/welfare` | 立即运行一轮或选定例程；报告 `completed`、`deferred`、`failed` |

`GET /admin/accounts` 每行带一份由内部逐账户进度派生的只读福利摘要（始终存在；
从未运行过福利时为空）、`personalWelfare` 资格字段，以及顶层活动任务台账
`tasks: {entries, scan}`。每行还带实时的账号级窗口（`cooldownUntil`/
`cooldownSecondsLeft`、`restrictedUntil`/`restrictedSecondsLeft`）、
`modelCooldowns`（该账号在 `GET /admin/throttles` 中的子集）与
`modelQuotas`（派发正在跳过的已满配额窗口）：

`hasRefreshToken` 表示凭证能否自行续期；没有它的账号会在展开详情里提示访问令牌
到期后需要重新登录。账号的 `state` 与 `lastError` 区分真正失效的登录和临时失败，
被拒凭证会保留上游给出的原因（例如 `code 12153`、`invalid_grant`），而不是一张
笼统的错误页。

```json
"welfare": {
  "day": "2026-12-17",
  "done": ["checkin", "activity"],
  "attempts": {
    "travel": {"lastAt": 1766000000, "failures": 1, "nextAt": 1766000600}
  }
},
"tasks": {
  "entries": [{
    "code": "first_buddy", "title": "领取一只 Buddy", "reward": 300,
    "target": 1, "progress": 1, "status": "claimed", "disposition": "auto",
    "present": true, "claimedAt": 1766000100
  }],
  "scan": {"lastAt": 1766000000, "lastOk": true, "nextAt": 1766000900,
           "failures": 0, "lastError": ""}
}
```

`day` 是该份持久化进度所属的北京日期。界面把不同日期视为“今日尚未开始”，绝不
把旧的 `done` 当作今日进度。`attempts` 是五个每日例程的重试退避；`nextAt` 是 Unix
时刻。示例里的任务记录做了缩写；完整台账字段与扫描规则见
[使用](usage.zh.md#活动任务台账与扫描器)。`personalWelfare` 只对中国区、有个人
（非企业、非静态 Key）福利体系的账号为真。只作用于某个模型的 `429` 会让该行对
其他模型保持 `ready`；`modelCooldowns` 正是面板展示这项限制、而不是把它藏进诊断
抽屉的字段。`modelQuotas` 对上游声明已满的配额窗口做同样的事。登录状态只存在
内存中，有效期十分钟；凭证只在登录完成后写入。
摘要绝不包含凭证或令牌。

### 池、模型与积分

| 方法 | 路径 | 用途 |
|------|------|------|
| `GET` | `/admin/pool` | 模式、有效账户顺序、绑定与限制保持 |
| `PATCH` | `/admin/pool` | 设置模式、`clearAffinity`、`clearRestrictionHold` |
| `GET` | `/admin/models` | 新鲜上游模型目录，含来源、是否过期回退、快照日期、倍率、上限、输入类型与思考档位 |
| `GET` | `/admin/models-config` | 展示模型列表与目录预览 |
| `POST` | `/admin/models-config` | 替换展示模型列表 |
| `DELETE` | `/admin/models-config` | 重新展示全部模型 |
| `GET` | `/admin/credits` | 账号池的聚合快照 |
| `POST` | `/admin/credits` | 刷新快照；已在刷新时带 `busy: true` |
| `GET` | `/admin/credits/{uid}` | 单个账户的资源包；`?refresh=1` 先抓取 |

模型语义：空列表表示“展示全部”；保存非空列表就固定展示集合。面板的模型对话框
禁止提交空选区，并提供显式的“全部展示”操作（`DELETE`）。已选但不在当前目录里
的 ID 会保留并提示。隐藏模型只是展示过滤器，不会禁用对该 id 的调用。

### 可观测性与诊断

| 方法 | 路径 | 用途 |
|------|------|------|
| `GET` | `/admin/stats` | 自启动以来的计数、已用积分、进行中仪表与按路由耗时 |
| `GET` | `/admin/logs?since=&limit=` | 尚未看过的日志行，有界环 |
| `GET` | `/admin/logs/stream` | SSE 实时日志尾（留给 shell；面板用轮询） |
| `GET` | `/admin/throttles` | 实时的逐账户/逐模型冷却 |
| `DELETE` | `/admin/throttles` | 解除全部冷却 |
| `GET` | `/admin/quotas` | 上游报告的配额窗口 |

`GET /admin/logs` 返回 `{seq, lines}`；`since` 排他，`limit` 受 500 行环限制。
`seq` 是本页最后返回的行的序号（空页时为当前尾部），所以小 limit 分页也不会跳
行。面板从控制台加载起按 `since=seq` 轮询，诊断抽屉打开时更频繁；日志尾暂停或
标签页隐藏时停止。SSE 端点仍留给 shell（`curl -N`）。日志仅存在于进程内且有界；
没有历史、下载或服务端搜索。

## 控制面板行为

界面是挂在 `/` 的单页，没有客户端路由或侧栏。它由顶栏（品牌、版本、API 状态、
语言与主题控件、修改密码/退出菜单）、两栏主体（左账户；右 API Key、服务设置与
运行概览）、底部状态条（进行中、失败、冷却、最新日志行、诊断按钮）与浮层组成。
浮层组件是可访问的模态框（`role="dialog"`、焦点陷阱、Esc/遮罩规则、焦点归还）；
诊断视图是底部抽屉。

- **登录与口令**：首次启动提示、口令错误映射、429 等待、初始口令的强制改密、
  顶栏菜单里的后续改密、退出登录，以及会话过期回登录页。登录表单有可选的
  “记住登录（本浏览器）”复选框，勾选后把会话存进当前浏览器的 `localStorage`；
  12 小时有效期、退出登录、改密和网关重启仍会结束它，退出时会同时清空两处。
  改密表单在调用服务端前校验长度（≥12）、确认一致和新旧不同；服务端仍是权威。
- **账户**：空态提供设备码登录/导入入口；待完成登录以便条显示（继续/取消），由
  `GET /admin/login` 恢复并由同一个五秒轮询刷新；行内显示状态、福利摘要、积分、
  启用/任务开关、刷新与溢出菜单。某个模型冷却中的账号会在行内显示“模型冷却”
  标签，展开后按模型列出剩余窗口；被上游已满配额窗口停用的模型显示“模型额度
  耗尽”标签，展开后列出受影响的模型与重置时间；重置时间以实时倒计时展示剩余
  等待（北京时间作为次要信息保留；已到点显示“即将重置”，未知时刻会明确写出）。
  账号级冷却会在状态标签里显示剩余秒数，并在五秒轮询之间每秒滴答；模型冷却同样
  如此。工具栏的“刷新全部令牌”覆盖续期窗口内的账号，以及被上游拒绝或到期时间
  未知的凭证；每行的刷新动作则总会尝试轮换。没有 refresh token 的账号会在展开
  详情里显示“无法自动续期”警告。处于“登录过期”或“令牌过期”的账号会在行内显示主按钮“重新登录”，
  展开详情里也有对应提示；其他账号也能在溢出菜单里找到同一个动作。
  账户行按优先级从高到低排列，
  每行都有拖动手柄：把块拖到另一行上方或
  下方（或聚焦手柄后按 ↑/↓）即可移动，并通过逐账户 `PATCH` 保存从高到低的整数优先级
  （最上 +100，最下 −100，最多 201 个账户保持互不相同）。展示顺序会先乐观更新，
  在写入完成并读到新账户列表前锁定，失败时回滚，同时向辅助技术播报新位置。展开行
  显示 UID（可复制）、区域/客户端/来源、令牌到期、最近签到/活跃、最近错误、五个每日
  例程的福利明细、该账户的活动任务与额度包（按需加载；单账户资源包支持显式刷新）。
  删除账户需要确认。
- **添加账户**：同一对话框含设备码和导入两块。设备登录显式开始，展示授权链接的
  打开/复制控件，每 1.5 秒轮询；遇到瞬时传输错误或 5xx 会退避到最多 10 秒并继续
  轮询，同时给出重试提示，硬性 4xx 或终态才停止；支持取消/重新开始并报告过期/失败。导入支持粘贴
  JSON 或选择 `.json` 文件；凭证只发给网关，并在表单中清空。同一个对话框也承担
  指定账号的重新登录：带上账号打开时只显示设备码面板，发起时提交该 `uid`，成功后
  提示替换了该账号；如果授权的是别的账号，则提示不匹配且不保存任何内容。
- **活动任务**：每个开启任务且有个人福利的中国区账号，在自己展开的详情里显示持久
  成长任务台账；折叠的账户行带紧凑摘要（未检查、无待处理或待处理/需人工数量）。
  活跃任务显示奖励、进度、截止时间、实时说明和自动/手动/桌面端处理方式；已领取、
  已过期和已下架任务默认收进历史组。该区域每个账号只有一个“检查任务”按钮和
  上次/下次扫描摘要。扫描器每 15 分钟独立于每日例程运行，夜间任务被延后时仍继续
  发现新活动；已领取的一次性任务保留为历史，不会因滞后扫描改变状态。
- **手动福利**：对话框可选择五个每日例程的任意子集及是否领取奖励；目标可以是单个
  账户，也可以是所有开启任务且有个人福利的中国区账户。结果按账户列出完成/延后/
  失败例程、获得积分和错误；429 限制保持会被解释。活动任务从账号的任务区域单独
  检查。登录过期、受限或冷却中的账号会禁用逐账号运行动作，批量运行也会跳过它们，
  而不是继续花请求换拒绝。请求运行期间锁定，避免重复提交。
- **API Key**：可带可选标签创建；完整密钥只展示一次，含复制、Base URL 与 curl
  示例，且对话框不能被 Esc/遮罩关闭。开放 API 时显示警告；静态密钥说明为仅计数。
  撤销需要确认，并在撤销最后一把托管密钥且无静态密钥时警告（API 保持关闭）。
  顶栏胶囊在 API 开放时显示“API 开放”，配置密钥后显示“API 已保护”。
- **服务设置**：池模式分段控件（附清空绑定说明）、福利自动化开关与模型管理。
  模型管理加载新鲜目录和当前列表，支持搜索，并保存显式列表或“全部展示”。每个模型
  在名称下用两行显示元数据：第一行是输入类型与思考档位（可选档位、默认值以及是否
  可关闭，或固定单档），第二行是上下文/输出上限、工具调用与推理能力。顶部标明目录
  来源与抓取时间；快照兜底会显示快照日期和警告，刷新失败会说明显示的是上次成功的
  目录，不会把它当成新鲜目录。以前保存、但不在当前目录里的条目会单独列在“已失效”
  区，每条保留自己的勾选框；至少还选中一个当前模型时，取消勾选并保存即可移除，
  一个都没选时对话框会要求先做选择，而不会悄悄清空列表。只有当前目录里实际存在的
  模型才计入“已选 N / M”；已经保存的指定列表即使碰巧覆盖全部当前模型，也继续按
  指定列表保存，不会悄悄变成“全部展示”。`前缀*` 规则会展开显示，并在匹配项未改动
  时继续作为规则保存。目录没有提供的字段不会编造。
- **运行概览**：服务设置下方的紧凑卡片，显示自启动以来的对话请求/失败、输入/输出
  Token、进行中（含面板自身轮询）、运行时间、按 Token 排名靠前的模型，以及按上游
  报告的已用积分排名靠前的账号；模型与账号各显示前 4 名，其余在下方汇总说明，
  不会悄悄消失。按账号只统计已归属到账号的请求，所以可能小于对话请求总数。
  账号行显示请求数和积分；没有报告时显示“未报告”，
  不会被估算成 0。它复用现有 5 秒统计轮询，并明确说明重启清零；按路由的明细留在
  诊断抽屉。
- **池暂停**：控制台与其他五秒资源一起轮询 `GET /admin/pool`。风控波次挂起整个池
  时，工作区上方显示剩余秒数（基于上次轮询的结果本地每秒倒计时）与“立即解除暂停”按钮；按钮发出
  `PATCH /admin/pool {"clearRestrictionHold":true}`。暂停到期或被解除后提示条
  消失；按账号的 `restrictedUntil` 仍显示在各自账户上。
- **活动与诊断**：日志尾的暂停/继续、级别过滤与文本过滤、滚动到底部时自动跟随，
  环跳过日志时给出溢出提示。右侧显示按路由统计（注明包含面板自身轮询）、模型冷却
  及就地“解除全部”确认、配额窗口（重置时间实时倒计时）与只读部署信息。某个区块
  已有数据后若轮询失败，会在上次值旁显示“显示的是上次数据”提示，而不是把错误藏掉；
  顶部提示条覆盖账号、积分、设置、密钥、统计、冷却、池、待完成登录、日志尾与一次性
  部署配置读取，诊断表打开时还包括配额。重试操作会刷新这些资源；设置和 API Key
  列表改由各自的修改操作刷新，不再每五秒轮询。
- **主题与语言**：主题是 `localStorage` 保存的三态“跟随系统/浅色/深色”；系统
  `prefers-color-scheme` 变化实时生效，控件是指定样式的菜单。阻塞式
  `theme-init.js` 在首次绘制前设置
  初始主题和 `<html lang>`。语言为中文/英文，默认跟随浏览器；日期用 `Intl`
  固定 Asia/Shanghai。标志是原创的圆角方形黄猫，猫形轮廓取自官方猫形基准并改造。

## 嵌入托管与静态资源

`web/` 由 `bun run build` 构建（严格类型检查，然后 Vite）。`build.rs` 监听前端
源码，在缺 Bun 或缺 `web/node_modules` 时给出可操作失败信息，运行构建，Rust crate
用 `include_dir!` 嵌入 `web/dist`。`web/dist` 和 `node_modules` 不提交。因此
`cargo build`、`cargo test`、`cargo clippy` 与 release/image recipe 在构建期都需要
Bun 和前端依赖；产出的二进制运行时都不需要。

嵌入路由合并在 API 的 stats、CORS 和 auth 层之外：

- `GET /` 提供 `index.html`，`Cache-Control: no-cache`。
- `GET /theme-init.js` 提供首次绘制前的引导脚本，`no-cache`。
- `GET /assets/*` 提供带内容哈希的 Vite 产物，
  `Cache-Control: public, max-age=31536000, immutable`。
- 未知路径返回 404；没有 SPA fallback，也没有 `/panel/` 路由。

静态响应增加 `X-Content-Type-Options: nosniff`、`Referrer-Policy: no-referrer`
和 `X-Robots-Tag: noindex, nofollow`（外壳 HTML 同时带同名 robots meta），HTML 还带仅 self 的 CSP：
`default-src 'self'; script-src 'self'; style-src 'self'
'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self';
base-uri 'none'; form-action 'self'; frame-ancestors 'none'; object-src 'none'`。
没有外部字体、脚本、分析或资源。面板同源，所以不需要为它配置 CORS；
`WB_CORS_ORIGINS` 仍保留给其他浏览器客户端。

开发时，在 `wb2api serve`（默认 `127.0.0.1:8788`）旁运行 `just web-dev`
（Vite 在 `127.0.0.1:5173`）；Vite 把 `/admin`、`/v1`、`/models`、`/chat`、
`/messages`、`/responses` 与 `/health` 代理到 `WB_DEV_PROXY`（默认
`http://127.0.0.1:8788`）。生产同源路径就是网关本身。`just web-check` 运行
`tsc --noEmit`、`biome ci --error-on-warnings .` 和 `bun test`；纯逻辑测试覆盖
API 错误/会话语义、消息键一致性、北京时间格式化和福利进度。`just fmt` 也会用
Biome 格式化控制台。前端 lint 严格程度与后端 clippy 配置对齐（见
[Lint 策略](lint-policy.zh.md)）；浏览器检查为人工执行。

## v1 不包含

- 不做开放 API 开关：现有规则（只有没有静态和托管密钥范围时才开放；撤销最后一
  把托管密钥后 API 保持关闭）不变。
- 面板不做管理密钥管理、密钥改名/过期/范围、静态密钥展示、CORS/全局并发上限
  编辑或口令找回；这些仍是部署配置或文件系统恢复。
- 不做服务端主题/语言偏好、多页面路由、日志持久化、导出或服务端搜索。
- 前端除纯逻辑的 `bun test` 外不引入测试框架；v1 没有 Playwright 套件。
