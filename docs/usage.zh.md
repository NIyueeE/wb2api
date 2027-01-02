# 使用

> [English](usage.md) | 简体中文

本页是运维者的操作路径：把服务跑起来、把凭证放进去、问它能服务什么、然后调用
它。页面上每条命令和请求都在本项目验证期间真实跑通过——登录、目录和 API 调用
是对着本地桩上游跑的。配置参考见[架构](architecture.zh.md)。

这个服务本来就该一直开着，所以运维能做的事全是 HTTP 路由，不是命令。二进制只
有一个子命令 `serve`，它的参数只有绑定选项。

## 启动服务

```bash
wb2api serve                       # 127.0.0.1:8788
wb2api serve --host 0.0.0.0 --port 9000
```

```
wb2api: serving 0 account(s) from ./accounts on 127.0.0.1:8788
wb2api: control panel at http://127.0.0.1:8788/
wb2api: API is open — no API key is configured; create one in the control panel or set WB_API_KEYS
wb2api: no admin key configured — the panel signs in with the admin password; set WB_ADMIN_KEYS for automation keys
```

全新启动不需要配置文件，也不需要环境变量。下面打印出的管理口令就是首启登录凭据；
之后管理 API（控制面板的后端）就是添加账号、创建 API Key、修改面板偏好的首选入口。
监听地址、CORS 来源这类部署覆盖仍归环境变量/配置；详见[面板契约](panel.zh.md)。

`--host` 和 `--port`（或 `WB_HOST` / `WB_PORT`）决定监听位置；默认是回环地址，
单机部署正需要这样，而对外暴露则必须是刻意为之的改动。

两套密钥守着两半界面，而且是刻意分开的：

| 变量 | 守什么 |
|------|--------|
| `WB_API_KEYS` | 静态 LLM 密钥（`/v1/*`）；与面板里创建的 Key 叠加 |
| `WB_ADMIN_KEYS` | `/admin/*` 自动化密钥，给没法用会话登录的调用方 |

```bash
WB_API_KEYS=key-one WB_ADMIN_KEYS=admin-key wb2api serve
```

API 密钥永远开不了管理路由，管理密钥也永远开不了聊天：两半的爆炸半径不同——
一半花的是一次对话，另一半能导入和退役账号。没有任何静态或面板托管的 API Key 时，LLM 路由是敞开的（回环绑定没问题，公网
绑定绝对不行）；管理路由在口令会话打开之前是关着的——这正是下一节要讲的事。

`Ctrl-C` 会干净地关停：HTTP 服务排空，福利循环取消，进程打印
`wb2api: stopped`。

## 让浏览器页面调得动网关

内置控制面板由网关同源托管，不需要 CORS 策略。如果另有一个浏览器客户端放在
别处——开发服务器、静态托管，有时候还是一个 `file://` 页面——它和网关就是不同源，
浏览器不会让这样的页面读取跨源响应，除非网关明确说可以。允许哪些页面，是一项配置：

```bash
WB_CORS_ORIGINS=http://localhost:5173,https://panel.example wb2api serve
```

条目按整个 `scheme://host[:port]` 比较，忽略大小写和结尾的斜杠——这正是浏览器
发出来的形式，也是运维从地址栏复制出来的形式。`*` 覆盖任意来源。没列进来的来源
一个策略头都拿不到，浏览器自己就会拒掉响应：

```bash
# 浏览器在真正请求之前发的预检
curl -i -X OPTIONS -H 'Origin: http://localhost:5173' \
  http://127.0.0.1:8788/admin/accounts
```

```
HTTP/1.1 204 No Content
access-control-allow-origin: http://localhost:5173
access-control-allow-methods: GET, POST, PATCH, DELETE, OPTIONS
access-control-allow-headers: Authorization, Content-Type
access-control-max-age: 600
vary: Origin
```

什么都不配时，网关的行为和以前完全一样：只许同源，这样全新安装不会悄悄变成
一个跨源 API。会话令牌走 `Authorization` 头而不是 cookie，所以放开一个来源只是
让那个来源的页面**发送**它已经持有的令牌——和从那台机器上 `curl` 一遍的权力
相同。这里刻意没有 `Allow-Credentials`。

## 使用内置控制面板

`wb2api serve` 启动后，打开 `http://127.0.0.1:8788/`（或实际绑定地址）。控制台是
编译进二进制的单页应用：运行时不需要静态目录、Bun 或 Node。界面中英双语（默认跟随
浏览器语言），主题有跟随系统/浅色/深色（默认跟随系统）。

- 用首次启动打印的口令登录；首次登录会强制改密，之后界面回到登录页，用新口令登录。
- “账户”卡片可通过设备码登录或导入凭证添加账户，刷新后恢复待完成登录，并提供启用/
  任务开关、拖动排序的优先级、刷新令牌、删除、额度包、福利进度和手动运行福利（可
  勾选例程、是否领奖，可针对单账户或所有合格账户）。
- “API 密钥”卡片创建只展示一次的密钥，在 API 开放时警告，并处理最后一把托管密钥
  的规则。“服务设置”修改池模式、福利自动化和展示模型。
- 底部状态条汇总实时计数与最新日志；“活动与诊断”抽屉按 `since=seq` 轮询最近 500 行
  日志，带级别/文本过滤和暂停/继续，旁边是按路由统计、模型冷却（可一键解除）、
  配额窗口与只读部署信息。运行概览卡片（请求、Token、进行中、运行时间、头部模型与
  按报告积分排序的账号）在服务设置下方。SSE 端点仍留给 shell。
- 主题与语言偏好存在 `localStorage`；会话令牌在内存中并镜像到 `sessionStorage`，
  绝不放进 URL。登录表单可选择在当前浏览器把会话保存在 `localStorage`。

面板由 `web/` 用 Bun 与 Vite 构建，所以 `cargo build` 和 `cargo test` 需要固定版本
的 Bun 与已安装的前端依赖（`just setup` 一并处理），产出的二进制运行时不需要。完整
契约、设计决策与开发流程（`just web-dev`、`just web-check`、`just web-build`）见
[控制面板](panel.zh.md)。

## 登录

全新安装既没有密钥也没有密码，所以第一次启动会生成一个：

```
wb2api: no admin password was set, so one was generated. It is shown once:
wb2api:   951737ec04b24a4ebf2a016ae730edd0
wb2api: sign in with POST /admin/session {"password":"…"}, then change it with POST /admin/password
```

它是随机的（122 bit），只打印一次，落盘时只有 PBKDF2-HMAC-SHA256 摘要——
600,000 轮、每个密码独立盐值，永远不存明文。参考实现给的是一个默认口令
`admin`；端口映射出去的服务上一个众所周知的凭证不叫管控，所以本网关没有默认
口令。

监听端口在生成口令之前就已绑定，所以启动失败（例如端口被占）不会消耗那次
只打印一次的提示。已存在的 `accounts/auth.json` 如果读不了或解析失败，启动会
报错退出，而不会悄悄换成一个新口令；修好文件或权限再重启即可。只有主动删掉它
才会重新生成口令。

拿它换一个会话令牌：

```bash
curl -s -X POST localhost:8788/admin/session \
  -H 'Content-Type: application/json' -d '{"password":"…"}'
```

```json
{"token":"f2cd407ca5a94115…","expiresInSecs":43200,"mustChange":true}
```

令牌只放在之后每次管理调用的 `Authorization` 头里，别的地方都不收。重新加载的
面板可以调 `GET /admin/session` 检查它，应答为
`{"valid":true,"expiresInSecs":…,"mustChange":true|false}`；`mustChange` 为
true 时，先让运维走 `POST /admin/password`，再使用面板其余部分。会话放进查
询串会从浏览器历史、`Referer` 头和链路上每一个代理的访问日志里漏出去，所以没
有一条路由接受那种形式。

在它之上搭看板之前，有三个性质值得知道：

- **十二小时，不是七天。** 看板会话不是刷新令牌；窗口越短，漏出去的令牌越不
  值钱。12 小时寿命是固定的；需要长期跑的自动化请用管理密钥。
- **重启即失效。** 会话按设计只在进程内，所以重启网关会把每个浏览器登出。密
  码倒是能留下——死的只是令牌。
- **最多同时十六个。** 忘了关的看板不会把运维者锁在自己的网关外面；被淘汰的是
  最快过期的那个会话。

登录表单里可选的“记住登录（本浏览器）”复选框把同一个会话令牌存进
`localStorage` 而不是 `sessionStorage`。它不会延长固定的 12 小时有效期，改密会
像其他会话一样撤销它，网关重启后也仍然会退出登录。退出登录会同时清空两处。

`mustChange: true` 表示在用的还是第一次启动那个口令。只要它还是 `true` 并且绑
定不是回环，每次启动都会重复这个警告——因为"公网绑定 + 没改过的口令"正是这套
机制唯一要防的配置。

查一个令牌，或者作废一个：

```bash
curl -s -H 'Authorization: Bearer <token>' localhost:8788/admin/session
curl -s -X DELETE -H 'Authorization: Bearer <token>' localhost:8788/admin/session
```

改密码：

```bash
curl -s -X POST localhost:8788/admin/password \
  -H 'Authorization: Bearer <token>' -H 'Content-Type: application/json' \
  -d '{"current":"…","new":"a much longer passphrase"}'
```

即使调用方拿着管理密钥，也必须提供当前口令：换门应该用已经在门里的那把钥
匙。新口令唯一的规则是长度——至少十二个字符——因为组合规则会把人推向可预测的
替换，而一个长口令既好记又难猜。密码一改，所有会话全部作废，所以在它之前签发
的令牌活不过这次修改。

失败登录按一个全局预算限流：每滚动分钟五次，跨所有客户端累计，成功一次就清
零。按对端地址记预算意味着相信套接字说的任何话——或者，在反代后面，相信一个攻
击者能控制的头。全局预算没法靠轮换源地址绕过去。这个选择的代价是：正当运维者
连错五次要等一分钟；答案是带 `Retry-After` 的 `429`，不是悄悄锁死。

派生跑在阻塞线程上，所以 600,000 轮 PBKDF2 永远不会占住 async worker——这点
要紧，因为登录和别的请求一样，网关在核对它的同时照常服务聊天。`POST /admin/password`
的当前密码不对会回 `401` 并说明原因；所有 `/admin/*` 应答都带
`Cache-Control: no-store`。

## 创建和管理 API Key

API 路由接受 `WB_API_KEYS` / `config.json` 的静态 Key，也接受任何通过面板创建的
Key。首启两者都没有，回环上是开放的；创建第一把托管 Key 之后 API 就要求带 Key。
托管 Key 存在 `accounts/panel/settings.json`（权限 `0600`），列表只显示短预览，
按 id 撤销；完整密钥只在创建应答里出现一次。

```bash
# 列表（管理会话或管理密钥）
curl -s -H 'Authorization: Bearer <token>' localhost:8788/admin/api-keys

# 创建；完整 key 只返回一次
curl -s -X POST -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' -d '{"name":"laptop"}' \
  localhost:8788/admin/api-keys

# 按 id 撤销
curl -s -X DELETE -H 'Authorization: Bearer <token>' \
  localhost:8788/admin/api-keys/<id>
```

```json
{"id":"key_…","name":"laptop","key":"wb_…","preview":"wb_abc…9f2c",
 "createdAt":1797444000}
```

列表应答 `{"data":[{"id","name","preview","createdAt"}],"managed":N,
"static":N,"open":false}`。只有没有任何静态 Key、且面板从未接管 Key 管理时
`open` 才为 true。撤销最后一个托管 Key 会让 API 保持关闭（创建新 Key，或加一个
静态 Key），不会悄悄重新开放。静态 Key 和 `WB_ADMIN_KEYS` 属于部署配置，不在这里
列出或撤销。

## 登录账号

```bash
curl -s -X POST http://127.0.0.1:8788/admin/login \
  -H 'Authorization: Bearer <token>' -H 'Content-Type: application/json' \
  -d '{"realm":"cn","platform":"CLI"}'
```

```json
{"state":"st-…","authUrl":"https://copilot.tencent.com/authorize?state=st-…",
 "realm":"cn","platform":"CLI","uid":null}
```

在浏览器里打开这个 URL 并确认，然后轮询这个 state：

```bash
curl -s -H 'Authorization: Bearer <token>' \
  http://127.0.0.1:8788/admin/login/st-…
```

```json
{"status":"completed",
 "account":{"uid":"demo-uid-0001","nickname":"演示账号","realm":"cn",
            "product":"workbuddy","enabled":true,"tasksEnabled":true,
            "ready":true,"state":"ready"}}
```

浏览器确认之前 `status` 一直是 `pending`，十分钟窗口过了是 `expired`，上游拒绝
则是带原因的 `failed`。在 `completed` 之前什么都不落盘，所以起了头又放弃的登
录不会污染池子——`DELETE /admin/login/{state}` 则是主动放弃。

`platform` 是上游记录的字符串；存下来的身份永远是桌面端
（`"product": "workbuddy"`）。决定出站身份的是凭证自己的 `product` 字段，所以
把凭证改成 `cli` 或 `vscode`，就会按那个客户端派发——请求头、对话主机和请求体
压缩都跟着变。

重新加载的面板可以用 `GET /admin/login` 找回已发起的登录：它列出待处理的
`state`、`authUrl`、`realm`、`platform`、目标 `uid`（普通添加账户登录为 null）
和 `ageSecs`，再按上面的方式轮询 `GET /admin/login/{state}`。

要重新登录一个已有账号，发起登录时带上它的 `uid`：

```bash
curl -s -X POST http://127.0.0.1:8788/admin/login \
  -H 'Authorization: Bearer <token>' -H 'Content-Type: application/json' \
  -d '{"realm":"cn","platform":"CLI","uid":"demo-uid-0002"}'
```

这个 `state` 会绑定到该账号：如果浏览器里授权的是别的账号，轮询会返回
`{"status":"failed","mismatch":true,...}` 且不保存任何东西；等待期间账号被删除
也会失败。重新登录成功会替换凭证，同时保留运维的启停开关、优先级、风控窗口和
福利进度。控制台把同一流程做成账号行上的“重新登录”入口：处于“登录过期”状态的
账号会直接显示按钮，其他账号也可在溢出菜单里找到。

## 不重启地加账号

`POST /admin/accounts` 收的就是磁盘上那个 camelCase 形状，所以从桌面端导出的凭
证可以原样发过来：

```bash
curl -s -X POST http://127.0.0.1:8788/admin/accounts \
  -H 'Authorization: Bearer <token>' -H 'Content-Type: application/json' \
  -d '{"uid":"demo-uid-0002","nickname":"二号账号","realm":"cn",
       "product":"workbuddy","accessToken":"…","refreshToken":"…",
       "expiresAt":4102444800,"source":"import"}'
```

```json
{"uid":"demo-uid-0002","ready":true,"state":"ready","enabled":true}
```

账号会写进 `accounts/<uid>.json`，**同时**进派发器读的那个池子，所以下一个请求
就能用它。导入之后两个**新对话**会开始在两账号之间交替（同一个对话优先回到上一
轮服务它的账号）：

```
POST /v1/chat/completions  Conversation-Id: conv-1
POST /v1/chat/completions  Conversation-Id: conv-2
```

普通 ASCII uid 的文件名沿用 `<uid>.json`；保留名（`auth`、`config`）、需要清洗的
uid 和过长的 uid 会改用确定性的 `acct-<hash>.json`，因此导入的账号不会覆盖口令
或配置文件，也不会与另一个账号撞名。

既没有 `uid`、访问令牌也读不出 uid 的凭证会被拒绝，不会被存成一个空账号。静态
`ck_` / `pt_` API Key 会被明确拒绝（`400`）：只支持设备码或导出的 OAuth 凭证。
加载时，字段类型写错的标量会尽量转换，而不是丢掉整份凭证；同一 uid 的重复文件按
mtime 保留较新的那份。

同一个 uid 重新导入或重新登录，会保留运维的 `enabled`、`tasksEnabled`、
`priority`、风控窗口、积分快照、福利时间戳和内部每日 `welfare` 进度，只替换凭证和
身份字段。要开关账号，
请用 `PATCH`。

## 读取和修改池子

```bash
curl -s -H 'Authorization: Bearer <token>' http://127.0.0.1:8788/admin/accounts
```

```json
{"data":[{"uid":"demo-uid-0001","nickname":"演示账号","realm":"cn",
          "product":"workbuddy","enabled":true,"tasksEnabled":true,
          "personalWelfare":true,"ready":true,"state":"ready",
          "expiresAt":4102444800,
          "welfare":{"day":"2026-12-17","done":["checkin"],
                     "attempts":{"travel":{"lastAt":1766000000,
                                           "failures":1,"nextAt":1766000600}}},
          "tasks":{"entries":[{"code":"first_buddy","title":"领取一只 Buddy",
                     "description":"新建 1 个任务并发起对话","reward":300,
                     "target":1,"progress":1,"status":"claimed",
                     "taskType":"single","disposition":"auto","jumpUrl":"",
                     "validStart":null,"validEnd":null,"locked":false,
                     "present":true,"firstSeenAt":1766000000,
                     "lastSeenAt":1766000900,"claimedAt":1766000100}],
                   "scan":{"lastAt":1766000000,"lastOk":true,
                           "nextAt":1766000900,"failures":0,"lastError":""}}},
         {"uid":"demo-uid-0002","nickname":"备用账号","realm":"cn",
          "product":"workbuddy","enabled":true,"tasksEnabled":true,
          "personalWelfare":true,
          "ready":false,"state":"login expired — sign in again with POST /admin/login",
          "expiresAt":4102444800,
          "welfare":{"day":"","done":[],"attempts":{}},
          "tasks":{"entries":[],"scan":{"lastAt":0,"lastOk":false,
                                         "nextAt":0,"failures":0,
                                         "lastError":""}}}]}
```

列表永远不带令牌：它必须能安全地进日志、进浏览器。`welfare` 是该账号持久化的
北京日福利进度的只读摘要（凭证文件里还存有内部块）：`day` 是所属日期，`done`
是五个每日例程里已完成的例程名，`attempts` 把每日例程映射到最近尝试、连续失败次数
和下次重试时刻。`personalWelfare` 表示账号是否有个人（非企业、非静态 Key）中国区
福利体系。`tasks` 是活动任务台账：`entries` 为任务记录，`scan` 为扫描状态；从未扫描
过的账号 `entries` 为空。从未运行过福利的账号给空形状。`state` 是账号自己对
"为什么不能服务"的解释——`ready`、`disabled`、`access token expired`、
`login expired — sign in again with POST /admin/login`、`cooling down for Ns`、
`restricted by upstream for Ns`，或者对静态 `ck_`/`pt_` Key 的明确拒绝。
`hasRefreshToken` 表示凭证能否自行续期；没有它的账号在访问令牌到期前还能用，之后
就需要重新登录，控制台会在展开详情里给出警告。

就地改一个，不用碰文件：

```bash
# 让它退出 API 派发
curl -s -X PATCH http://127.0.0.1:8788/admin/accounts/demo-uid-0002 \
  -H 'Authorization: Bearer <token>' -H 'Content-Type: application/json' \
  -d '{"enabled":false}'

# 或者让它退出福利周期
curl -s -X PATCH http://127.0.0.1:8788/admin/accounts/demo-uid-0002 \
  -H 'Authorization: Bearer <token>' -H 'Content-Type: application/json' \
  -d '{"tasksEnabled":false}'
```

被禁用的账号下一个请求就退出轮询；这次 PATCH 之后的新对话不会再以
`demo-uid-0002` 为候选：

```
POST /v1/chat/completions  Conversation-Id: conv-3
```

彻底退役一个：

```bash
curl -s -X DELETE -H 'Authorization: Bearer <token>' \
  http://127.0.0.1:8788/admin/accounts/demo-uid-0002      # 204，文件一并删除
```

## 修改面板设置

`GET /admin/settings` 读取面板拥有的三个偏好；`PATCH /admin/settings` 一次原子保存
其中任意子集：

```bash
curl -s -H 'Authorization: Bearer <token>' localhost:8788/admin/settings

curl -s -X PATCH -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' \
  -d '{"models":["hy3","glm-5*"],"poolMode":"manual","welfareEnabled":false}' \
  localhost:8788/admin/settings
```

```json
{"models":["hy3","glm-5*"],"poolMode":"manual","welfareEnabled":false}
```

- `models` 的条目规则和 `/admin/models-config` 相同（精确 id 或 `前缀*`，最多
  200 条）；空列表即全部显示。
- `poolMode` 为 `manual` 或 `auto`；切换它会清空对话绑定并重置轮询游标，和
  `PATCH /admin/pool` 完全一致。
- `welfareEnabled` 立即开关每日福利例程。

面板保存的值存在 `accounts/panel/settings.json`，同一个字段重启后会盖过
`WB_MODELS` / `WB_POOL_MODE` / `WB_WELFARE_ENABLED` 和 `config.json` 的种子。
专用的 `/admin/models-config` 和 `/admin/pool` 写的是同一份存储，仍保留用于目录
预览、池诊断、清亲和和风控波次解除。

## 刷新令牌

```bash
# 一个账号
curl -s -X POST -H 'Authorization: Bearer <token>' \
  http://127.0.0.1:8788/admin/accounts/demo-uid-0001/refresh

# 所有需要刷新的账号
curl -s -X POST -H 'Authorization: Bearer <token>' \
  http://127.0.0.1:8788/admin/accounts/refresh
```

```json
{"ok":true,"uid":"demo-uid-0001","expiresAt":4102444800,"ready":true}
```

上游每次成功都会轮换 refresh token（离线令牌从刷新时刻起再滑到 30 天，而访问令牌
有效 28 天），所以返回的一对会写回文件。刷新返回 `401` 时答案是 `"ok":false` 加
`"tokenExpired":true`，并把上游原因写进 `lastError`；账号会被标记为“登录过期”，
退出派发和福利，直到一次成功刷新、重新登录或导入替换凭证。

续期是主动的，不只等调用失败再补救。每分钟的后台循环会刷新所有进入到期前 24
小时余量的令牌，无论福利是否开启；刷新失败 15 分钟后重试。请求在选账号前也会先
续期已经过期、但仍有 refresh token 的令牌（每个账号最多每 5 分钟尝试一次）。上游
明确拒绝凭证本身时——刷新返回 JSON `401`、`401` 的 `WWW-Authenticate` 挑战写明
`invalid_token`，或没有 token 但错误码/消息指明认证失败的错误信封——账号会被标成
“登录过期”并把原因写进状态，随后退出派发和福利；没有该挑战的代理 HTML `401`、
忙碌/服务器类信封，以及既没有 token 也没有错误码的 `200` 应答都算临时失败，不会把
凭证判死。仍有 refresh token 的被拒凭证每 6 小时复核一次（启动后第一次立即到期），
所以过期的误判无需手动登录即可恢复；`POST /admin/accounts/refresh` 和控制台的
“刷新全部令牌”也会覆盖被拒凭证。到期时间未知的令牌按同样的 6 小时周期续期，
而不是等到 `401`。刷新成功后轮换出的凭证如果写盘失败会重试；持续写不进去时会记录
错误，并注明旧 refresh token 已经在上游被消费。

## 获取可用模型列表

```bash
curl -s -H 'Authorization: Bearer key-one' http://127.0.0.1:8788/v1/models
```

`/v1/models`（以及不带版本号的 `/models`）在没有账号能服务某个区域时也能应答，
但它更希望有：它会用一个可用凭证去问上游的 `/v3/config`，把答案整形成
`OpenAI` 的 model 条目，并缓存五分钟。

线上目录每个 agent 带一份模型列表，而且彼此不一致。网关优先取 `cli` agent 的
那份，没有就退到最宽的那份，因为这些才是客户端真能调的 id。每个模型的元数据之
后按 id 从答案里任何位置合并进来，`supportsReasoning`、`supportsImages` 和令牌
上限都来自这里：

```json
{
  "id": "mock-model-a",
  "object": "model",
  "created": 1794236820,
  "owned_by": "workbuddy",
  "name": "Mock A",
  "description": "The stub reasoning model",
  "capabilities": {"reasoning": true, "tool_calls": true, "vision": false},
  "supports_reasoning": true,
  "supports_tool_calls": true,
  "supports_vision": false,
  "input_modalities": ["text"],
  "reasoning_efforts": ["low", "high", "max"],
  "reasoning_default_effort": "high",
  "reasoning_can_disable": false,
  "context_length": 128000,
  "max_output_tokens": 8192
}
```

`input_modalities` 是 `["text"]` 或 `["text", "image"]`，由目录的
`supportsImages` 与 `disabledMultimodal` 推出。思考控制来自每个模型的
`reasoning` 对象：`reasoning_efforts` 列出可选档位（`supportedEfforts`），
`reasoning_default_effort` 是默认档，`reasoning_fixed_effort` 在没有可选列表时
给出固定单档（例如 `fast-model` 别名的 `medium`），`reasoning_can_disable` 只在
目录给出 `canDisableThinking` 时出现。目录三者都没有的模型按未知上报，而不是编造。

`/v1/models` 没有能力字段的标准，所以这些标志按常见客户端会读的各种写法都发了
一份（`capabilities`、`abilities`、`supports_*`、`input_modalities` 等）。

上游够不着的时候——冷启动没网，或者没有能服务该区域的账号——网关用一次真实抓取
留下的内置快照（25 个 id，2027-01-02 取的）应答，而不是回一个空列表，免得客户端
以为"这个实例没有模型"直接放弃。快照连倍率、token 上限和思考控制一起带，所以冷
启动也能给模型标价、描述，不只是点名；它就是目录当时在列的清单，不再发布的 id 已经
移除。实时抓取永远优先；快照是地板，不是天花板。

### 每个模型花多少

目录给每个模型发布一个积分倍率，形如 `x0.34 credits` 或 `x0.11` 这样的字符串。
它跟着每一条 `/v1/models` 条目一起发：

```bash
curl -s -H 'Authorization: Bearer key-one' http://127.0.0.1:8788/v1/models \
  | grep -A2 deepseek-v4.1-flash
```

```json
{"id":"deepseek-v4.1-flash","credits":"x0.11","creditMultiplier":0.11,"isFree":false}
```

三个键，而第三个要小心读：

- `credits` 是上游自己的字符串，原样。如果它写的是解析不出来的东西——一个短语
  而不是数字——你看到的就是那句话。
- `creditMultiplier` 是那个字符串转成的数字，里面没有数字时是 `null`。
- `isFree` 只在读到了数字时出现，而且只有明确的 `x0.00` 才为真。**目录什么都没
  说的模型，根本没有 `isFree` 这个键**：未知的倍率不是零倍率，把它报成免费会低
  估在它上面一个请求的花费。

这是目录的标价，不是实测。它说的是上游对每个模型收多少，不是某个请求实际花了多
少——那个数字在上游返回的用量行上，而网关不记这个账。

想看此刻的倍率，而不是五分钟缓存最后一次见到的样子：

```bash
curl -s -H 'Authorization: Bearer <token>' http://127.0.0.1:8788/admin/models
```

```json
{"realm":"cn","source":"remote","stale":false,
 "fetchedAt":1798859449000,"snapshotDate":"2027-01-02",
 "models":[{"id":"glm-5.3","name":"GLM-5.3","context_length":1000000,
            "max_output_tokens":64000,"vision":true,
            "supports_tool_calls":true,"supports_reasoning":true,
            "input_modalities":["text","image"],
            "reasoning_efforts":["low","high","max"],
            "reasoning_default_effort":"high",
            "reasoning_can_disable":false,
            "credits":"x0.69","creditMultiplier":0.69,
            "isFree":false}],
 "counts":{"models":25,"priced":25,"free":1}}
```

`source` 说明这些行从哪来——上游曾经答过就是 `remote`，本轮没有任何远程答案、由
冷启动快照顶上的是 `bundled`。`stale` 为 `true` 表示最近一次刷新失败：`source`
是 `remote` 时这些行是上次成功的实时目录，`fetchedAt` 是当时的抓取时间；由快照
应答时 `fetchedAt` 是快照的日期。`snapshotDate` 用纯日期写出快照是哪天取的，好让
面板说明这份兜底有多旧。快照带着那次实时抓取返回的倍率和 token 上限，所以冷启动
也能标价、不只点名；目录条目没有发布可读倍率的模型仍然报未知，绝不会报成免费。
`counts` 把三种情况汇总，面板不用遍历列表就能显示“25 个模型里 25 个有标价”。

倍率变化对 `/v1/models` 生效最多等五分钟；`/admin/models` 立即抓，而且因为目录是
共享的，它会把新鲜答案留在公共路由读的那份缓存里。

同一批条目还带有上游目录里的上下文/输出上限、输入类型、工具调用、推理标志（缺失
字段按项回退到内置快照），以及上面说明的思考控制。展示模型对话框会在第一行列出
输入类型与思考档位数/档位列表（含默认档和是否可关闭），第二行列上下文/输出上限与
工具、推理标志，并在顶部标明目录来源与抓取时间；快照应答会显示快照日期和警告，
不会把快照说成刚刚抓取；刷新失败会说明显示的是上次成功的目录。合并后的目录仍然
没有的字段会被省略，而不是猜测。

### 选择对外显示哪些模型

`/v1/models` 列的是目录里的全部。想只显示一部分——因为客户端的选择器里六个条目
比二十五个好用——就设一份列表：

```bash
curl -s -X POST -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' \
  -d '{"models":["glm-5.3","deepseek-v4.1-flash","minimax-m4"]}' \
  http://127.0.0.1:8788/admin/models-config
```

```json
{"models":["glm-5.3","deepseek-v4.1-flash","minimax-m4"],"advertising":"listed",
 "shown":3,"total":25}
```

条目是一个精确的模型 id，或者一个以 `*` 结尾的前缀，所以 `glm-5*` 覆盖整个家族，
不必逐个点名。`GET` 读回这份列表，`DELETE` 清空它、重新显示全部。这份列表会存
进面板设置文件，并盖过 `config.json`/`WB_MODELS`——后者只给新部署做种子；重启
后保留的是面板值。

两件事值得知道。一个什么都没匹配上的列表会显示**空**，所以打错字表现出来的是空的
选择器，而不是悄悄显示全部。而且这是一个*显示*过滤器：没被显示的模型仍然答得出
点名它的请求，所以把一个模型从选择器里藏掉，不会弄坏已经知道它 id 的客户端。

以前保存、但当前目录里已经不存在的条目属于已失效选择。它不可能把模型放进
`/v1/models`——过滤器只保留目录里的条目——对话框会把这些条目单独列在“已失效”区里，
每条带着原来的勾选框，而不是只给一个计数。取消勾选并保存才是移除它的方式，前提是
至少还有一个当前模型被选中；如果一个当前模型都没选，对话框会要求先做选择，而不
会悄悄清空列表（空列表等于“全部展示”，要展示全部请点“全部展示”）。抓取本身不会
自动删除已保存的选择。只有目录里实际存在的模型才计入“已选 N / M”。`前缀*` 规则
会展开显示，并在它匹配的模型全部保持勾选时继续作为规则保存；取消其中任何一个后
保存，剩下的模型按 id 写出。已经保存的指定列表即使碰巧勾选了全部当前模型，也会
继续按指定列表保存，不会悄悄变成“全部展示”，以后上游新增的模型不会被擅自对外
显示。

`GET /admin/config` 报告这个进程解析出来的、面向运维的设置，密钥只给个数不给值：

```json
{"version":"0.1.6","bind":"127.0.0.1:8788","accountsDir":"./accounts","accounts":1,
 "apiKeys":{"open":false,"static":1,"managed":0},"adminKeys":1,
 "corsOrigins":[],"maxConcurrentChat":8,"poolMode":"auto",
 "welfareEnabled":true}
```

内部节奏、上限和福利调度策略刻意不出现：它们不是旋钮，这个接口也不把它们包装成旋钮。

## 调用端点

| 路由 | 家族 |
|------|------|
| `GET /health` | 存活探针，不需要凭证 |
| `GET /v1/models` | `OpenAI` |
| `POST /v1/chat/completions` | `OpenAI` |
| `POST /v1/messages` | Anthropic Messages |
| `POST /v1/messages/count_tokens` | Anthropic Messages |
| `POST /v1/responses` | `OpenAI` Responses |
| `POST /v1/responses/compact` | `OpenAI` Responses（压缩） |

每条路由也挂了不带 `/v1` 的版本，所以客户端配哪个基址都能用。密钥可以放在
`Authorization: Bearer <key>`（`Bearer` 大小写不敏感，值外面的引号会去掉），也可
以放在 `x-api-key`、`api-key` 或 `x-auth-token`；每条 API 路由都接受这四种，所以
发 `x-api-key` 的 Anthropic SDK 和发 bearer 的 `OpenAI` 客户端一样能用。管理路由
只读 `Authorization`。

JSON 请求体最多 16 MiB（固定上限）。超了回 `413`，JSON 解析失败回 `400`，都按
路由族自己的 JSON 错误形状；鉴权先于请求体，所以没带凭证的调用方拿到的是 `401`。
同时在飞的对话数最多 `WB_MAX_CONCURRENT_CHAT`（默认 8），超了立刻回 `503`，不排
队。

非流式对话把上游的流折叠成一个对象：

```bash
curl -s http://127.0.0.1:8788/v1/chat/completions \
  -H 'Authorization: Bearer key-one' -H 'Content-Type: application/json' \
  -d '{"model":"mock-model-a","messages":[{"role":"user","content":"你好"}]}'
```

```json
{
  "id": "chatcmpl-…",
  "object": "chat.completion",
  "model": "mock-model-a",
  "choices": [{
    "index": 0,
    "message": {"role": "assistant", "content": "Hello from the mock",
                "reasoning_content": "先想一下……"},
    "finish_reason": "stop"
  }],
  "usage": {"prompt_tokens": 11, "completion_tokens": 4, "total_tokens": 15}
}
```

上游永远回 `stream=true`，所以两条客户端路径读的是同一种线上格式。
`stream: true` 每次回复发一个 `chatcmpl-wb-*` id——第一帧发出去时上游还来不及给
id——用量块则被提到最后一帧、且不带 `choices`，这正是
`stream_options.include_usage` 要的东西。非流式折叠在上游给了 id 时会保留它：

```
data: {"choices":[{"delta":{"role":"assistant"},…}]}
data: {"choices":[{"delta":{"reasoning_content":"先想一下……"},…}]}
data: {"choices":[{"delta":{"content":"Hello from the mock"},…}]}
data: {"choices":[{"delta":{},"finish_reason":"stop",…}]}
data: {"choices":[],"usage":{"prompt_tokens":11,"completion_tokens":4,"total_tokens":15}}
data: [DONE]
```

Messages 路由说 Anthropic 的话，包括 `thinking` 块和 `end_turn` 停止原因：

```bash
curl -s http://127.0.0.1:8788/v1/messages \
  -H 'Authorization: Bearer key-one' -H 'Content-Type: application/json' \
  -d '{"model":"mock-model-a","max_tokens":1024,"system":"You are terse.",
       "messages":[{"role":"user","content":"你好"}]}'
```

```json
{
  "id": "msg_chatcmpl-…",
  "type": "message",
  "role": "assistant",
  "content": [
    {"type": "thinking", "thinking": "先想一下……"},
    {"type": "text", "text": "Hello from the mock"}
  ],
  "stop_reason": "end_turn",
  "usage": {"input_tokens": 11, "output_tokens": 4,
            "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0}
}
```

它的流按 Claude 客户端的期望发 `message_start … message_stop`，每个块一组
`content_block_start` / `content_block_delta` / `content_block_stop`；
`count_tokens` 给的是估算而不是真分词器：`{"input_tokens":9}`。

### Responses API

`POST /v1/responses` 是翻译而非透传：上游只会 Chat Completions。请求里的
`input` 变成 messages，`instructions` 变成系统提示，`text.format` 变成
`response_format`，`reasoning.effort` 落到上游读的那个字段上：

```bash
curl -s http://127.0.0.1:8788/v1/responses \
  -H 'Authorization: Bearer key-one' -H 'Content-Type: application/json' \
  -d '{"model":"mock-model-a","instructions":"be terse",
       "input":[{"type":"message","role":"user","content":"你好"}]}'
```

```json
{
  "id": "resp_…",
  "object": "response",
  "status": "completed",
  "model": "mock-model-a",
  "output_text": "Hello from the mock",
  "output": [
    {"type": "reasoning", "status": "completed",
     "summary": [{"type": "summary_text", "text": "先想一下……"}]},
    {"type": "message", "role": "assistant", "status": "completed",
     "content": [{"type": "output_text", "text": "Hello from the mock"}]}
  ],
  "usage": {"input_tokens": 11, "output_tokens": 4, "total_tokens": 15,
            "output_tokens_details": {"reasoning_tokens": 0}}
}
```

流式按客户端拼装 item 需要的生命周期发——一个 reasoning item、一个 message
item、每个工具调用一个——每个都在第一个 delta 之前宣告、最后一个之后收尾，每帧
带单调递增的 `sequence_number`：

```
event: response.created            → response.in_progress
event: response.output_item.added  （reasoning，output_index 0）
event: response.reasoning_summary_part.added / …text.delta
event: response.output_item.added  （message，output_index 1）
event: response.content_part.added / response.output_text.delta
event: response.reasoning_summary_text.done / …part.done
event: response.output_item.done   （reasoning）
event: response.output_text.done / response.content_part.done
event: response.output_item.done   （message）
event: response.completed          （response.output 带上每一项）
```

`response.completed` 外壳里的 `output` 和非流式的完整列表一致，只读终止事件的
客户端不会拿到一个空 response。一个回合如果只产生了思考、没有正文也没有工具调
用，会以 `response.failed` 加 `empty_reasoning_only` 结束，让客户端重试；长度截
断仍然是 `incomplete` 加 `max_output_tokens`。

在它之上搭东西之前，有几件事值得知道：

- **网关不存任何响应状态。** 带 `previous_response_id` 的轮次会收到 `400` 并说
  明原因，而不是带着"上下文其实丢了"的结果照常回答——唯一例外是
  `/v1/responses/compact`，它要的是一份交接摘要而不是续写，所以没什么需要重放。
- **压缩回合回答一个压缩项。** `/v1/responses/compact`（或输入里带
  `compaction_trigger`）的 `output` 里只有一项 `{"type":"compaction"}`，它的
  `encrypted_content` 是网关自己的不透明 base64 摘要。把这一项放回 `input`，网
  关会把它当系统消息重放摘要。
- **namespace 工具会被拍平。** 客户端声明
  `{"type":"namespace","name":"db","tools":[…]}` 时，这些调用以 `db__query` 的
  名字发给上游，因为上游只认扁平函数；回程再改回 `query` 并带上
  `"namespace":"db"`，并且响应里回显的是客户端实际发的那份工具清单。重放时带
  `namespace` 的调用也会同样拍平。
- **自定义工具会先降级再还原。** `{"type":"custom"}` 工具向上游声明为只带一个字
  符串 `input` 的函数；命中它的调用回程变成 `custom_tool_call`，原始内容放在
  `input`。重放 `custom_tool_call` / `custom_tool_call_output` 也能接住。
  `agent_message` 和 compaction 项同样会重放，历史里的图片会保留。
- **思考历史回到它所属的助手回合。** `reasoning` 项挂到它解释的那个助手回合；
  落在助手回合后面的思考挂回前一个助手；中间隔着 user 或 tool 时不会串到下一个助
  手。消息项里内联的 `reasoning_content` 和 `tool_calls` 也会保留。

服务不了的请求，用它来自那条路由的语言回答，客户端自己的错误解析器因此照样工
作。没有可用账号时：

```json
{"error":{"code":null,
          "message":"no usable account: no usable cn account (3 of 3 loaded): demo-uid: disabled; …",
          "type":"server_error"}}
```

## 队列怎么选账号

派发先筛出已启用、当前能服务国内（不在风控窗口、不在冷却、令牌有效，且没有被
模型冷却或满配额窗口排除）的账号。一个账号最多同时挂两个请求
（`MAX_IN_FLIGHT_PER_ACCOUNT`）；所有可用账号都忙时，请求最多异步等 20 秒再失败，因为池子忙是瞬时状态，不是配置错误。

### 会话粘滞性与两种排序模式

对话的热账号优先。每个对话记住最近三个账号，绑定活两小时（最多 5,000 个对话）；
最近的账号只要可用且还有空闲名额就赢，**不看**它的优先级或积分到期。它不可用时
先试下一个记着的账号，然后才轮到冷选择。这就是上游提示缓存能在多轮之间保持热、
省下积分的原因。会话键是 `x-conversation-id` / `x-session-id` 头（以及
`conversation-id` / `session-id` 拼法）、`x-claude-code-session-id` /
`x-deepseek-harness-session-id`、负载或 `metadata` 里的 `conversation_id` /
`session_id`，或者 `prompt_cache_key`；都没有时，由第一条 system、第一条 user
和第一条 assistant 回复推导。首条回复到达时键会变化一次，之后整段对话保持稳定；
两个同开场白的会话也会在回复后分开，不再共用账号。失败的账号从绑定里降级，而不是
忘掉整段历史。

没有记得的账号能服务时，池子按下面两种模式之一处理新对话：

- **`auto`（默认）**先消耗快到期的积分。可用账号的档位顺序是：
  1. 有可花积分且知道到期时间的（按绝对 `expireTime` 最近在前）；
  2. 未知——没有快照，或旧式空快照——扫描器查到余额前先给机会；
  3. 可花但到期时间无法解析的长期积分；
  4. 已知为空的账号。
  `priority` 只在同一到期（或同一未知/长期）档内破平，到期和优先级都相同的账号
  轮询。只要还有非空候选，已知为空的账号就**不会**被用：有余额的账号只是忙时，
  请求会等名额（最多 20 秒），而不是把请求浪费在空账号上。
  所有候选都已知为空时，仍按正常顺序和粘滞性使用。
- **`manual`**用运维设置
  [`priority`](#读取和修改池子)：有闲位的最高优先级组先走，组内轮询，只有上面
  每组都到在飞上限时才落到下一组。`priority` 夹在 ±100，默认 0。

两种模式共用同一套可用性、在飞名额和粘滞规则。所以在手动模式下改优先级立刻影响
下一个**新**对话，而已有对话会继续留在热账号上，直到绑定过期或账号不可用。想让
所有对话立刻按新顺序走，就清空绑定。

自动模式读凭证上的积分快照。后台循环在 `auto` 模式下逐个检查已启用、不在风控中
的账号：快照缺失，或比固定 12 小时间隔更旧，就刷新；新鲜的快照不动。所以新加的
账号下一个 tick 就会被发现；失败后最多等 15 分钟再试。账号之间按固定的一秒上游
节奏岔开，并且和 `POST /admin/credits` 共用一把锁。上游回 `402` 时，失败账号停
60 秒、请求换到别的账号，并在后台刷新该账号的快照，所以自动排序很快会纠正过期
余额。判断到期时按包裹里存的截止时间对当前时钟重新计算，不会把快照之后已经到期的
积分继续当成可花。

模式和生效顺序不用猜：

```bash
curl -s -H 'Authorization: Bearer <token>' localhost:8788/admin/pool
```

```json
{"mode":"auto","modes":["manual","auto"],"sessionBindings":2,
 "restrictionHoldSecs":null,
 "accounts":[
   {"uid":"demo-uid-0001","priority":0,"fundingTier":"expiring","expiresAt":1797200000},
   {"uid":"demo-uid-0002","priority":50,"fundingTier":"unknown","expiresAt":null},
   {"uid":"demo-uid-0003","priority":0,"fundingTier":"permanent","expiresAt":null},
   {"uid":"demo-uid-0004","priority":100,"fundingTier":"empty","expiresAt":null}]}
```

`accounts` 列出当前可用账号按当前模式排出的顺序（已知为空的排在最后；只要有非空
候选，自动模式就会跳过它们）。切换模式（保存到面板状态并实时生效）或清空绑定：

```bash
curl -s -X PATCH -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' -d '{"mode":"manual"}' \
  localhost:8788/admin/pool

curl -s -X PATCH -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' -d '{"clearAffinity":true}' \
  localhost:8788/admin/pool

curl -s -X PATCH -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' -d '{"clearRestrictionHold":true}' \
  localhost:8788/admin/pool
```

切换模式会清空所有对话绑定（免得新策略被旧的热对话稀释）并重置轮询游标；应答会
报 `changed`、`affinityCleared`、`restrictionHoldCleared`，以及剩余的
`sessionBindings`/`restrictionHoldSecs`。`clearRestrictionHold` 是 30 分钟风控
暂停的运维逃生口；它不会清掉按账号落盘的 `restrictedUntil`。暂停生效期间，定时
福利循环和自动积分扫描也会跳过各自的 pass，手动福利返回 `429`，避免后台流量
继续触碰处于风控波次里的账号。控制台会轮询这个
路由，并在暂停生效时用警告条提供同样的解除操作。模式切换会存进面板
设置文件并跨重启保留；`WB_POOL_MODE`（`manual` 或 `auto`，默认 `auto`）和
`config.json` 的 `pool_mode` 只在面板保存值之前给部署做种子。

在控制面板里，优先级就是账号块顺序：抓住行左侧手柄拖动（或聚焦手柄后按 ↑/↓），
最上面的一行优先级最高。每次放下都会把整数优先级从最上方的 +100 到最下方的 −100
重新写成递减顺序（最多 201 个账号互不相同）；排序先乐观更新，写入失败时回滚。
自动化仍然可以通过 HTTP 设置单个账号的数值：

```bash
curl -s -X PATCH localhost:8788/admin/accounts/demo-uid-0001 \
  -H 'Authorization: Bearer <token>' -H 'Content-Type: application/json' \
  -d '{"priority":50}'
```

这个值落进凭证文件；手动模式下它决定新对话，自动模式下只在同一到期档内破平。

失败的请求会转向下一个账号，所以一个被限流的凭证不会拖垮整轮——最多试
`MAX_ATTEMPTS`（4）次。`401` 会先刷新一次令牌（按账号串行；如果别的请求已经刷过
就复用新令牌）、在同一账号上重试，然后才轮走。失败的账号会被停 60 秒，原因记在
文件上，`/admin/accounts` 随后显示的就是它。如果这次刷新证明凭证已死，该账号会
退出轮换；当没有其他账号能服务时，客户端得到带账号名的 `401`。主机没有网络通路
被算作这台机器的问题，不是账号的问题，所以什么都不停。

带上游风控码（`11140`）的 `403` 不一样：凭证被停两小时，这个请求**不**换号重试，
因为把同一个请求在池子里换个号再打，正是一次限制变成一片的方式。15 分钟内两个不
同账号被限制，派发会暂停 30 分钟；其它 `403` 作为请求错误原样返回，不停账号。
`400` / `404` / `405` / `413` / `415` / `422` 按调用方自己的错误处理，不算凭证失败。

`402` 是账号级的：该账号停 60 秒，请求换到下一个账号，并在后台刷新它的积分快照。
只有所有尝试都以 `402` 结束时，客户端才收到 `402`，OpenAI 类型/码是
`insufficient_quota`（Anthropic 类型 `rate_limit_error`）。

### 限流限的是模型，不是账号

`429` 是唯一**不**被记成账号失败的失败。上游拒的是某个账号上的某个模型，同一
个账号上的其他模型照样工作，所以把整个账号停掉会让一个健康的凭证为从未被限的
模型退出轮换——而且这还是在已经花掉一个请求去发现这个限流之后。

于是 `429` 记的是一个**模型冷却**：那个账号、那个模型，直到窗口结束。窗口取
上游自己的 `Retry-After`，没给就是 60 秒，并夹到六小时以内，免得一个写坏的头把
模型停上一整天。同一个账号同一个模型上成功一次会立刻解除它——那是上游
在说限流已经没了。

派发器在租用账号**之前**查这个登记表：

- 已经在为这个模型冷却的账号被跳过，而不是试一下——请求转给能服务它的账号，
  而不是先失败再轮换。
- 当这个区域的**每一个**账号都在为同一个模型冷却时，没有账号能服务它，答案直接
  就是一个带 `Retry-After` 的 `429`，一个上游调用都不花。发四个请求、每个都被
  拒，只是把本来免费就能告诉客户端的事推迟了而已。

```bash
curl -s -H 'Authorization: Bearer <token>' localhost:8788/admin/throttles
```

```json
{"data":[{"uid":"demo-uid-0001","model":"glm-5.3","expiresAt":1766000119,"secondsLeft":119}],"count":1}
```

路由读的是派发器正在使用的同一张表，所以它显示的就是派发在照做的窗口。同一批行
也会作为每个账号的 `modelCooldowns` 出现在 `GET /admin/accounts` 中，控制台把它
显示在账号旁，而不会把整份凭证标成不可用。上游声明已满的配额窗口会以
`modelQuotas` 跟着同一个账号返回，所以派发跳过该模型这件事也能看到。上报的重置时刻
缺失或已经过去的配额窗口会被丢弃，同一账号/模型的新报告也会替换掉陈旧的全满行；
控制台会实时倒计时剩余等待（重置时刻未知时明确写出，而不是显示一个假的钟点）。
因为上游后来改主意的头而挂上的窗口，可以不重启就解除：

```bash
curl -s -X DELETE -H 'Authorization: Bearer <token>' \
  localhost:8788/admin/throttles                        # {"lifted":2}
```

解除的代价是下一次每个模型各浪费一个请求，比重启便宜，远比一个模型被停几个小时
便宜。

冷却和配额窗口只活在进程里，刻意不落盘：重启可能对仍在冷却的模型多花一个请求，
比为每个窗口写文件便宜。长期存在的账号限制（`restrictedUntil`）是例外，它写在
凭证文件里。参考实现的配额窗口持久文件和主动窗口探测没有移植。

### 上游自己怎么说一个模型的配额

每个应答都带一个 `quota` 块，写明这个窗口的额度已经用掉多少、什么时候回来——
这是唯一一个零成本的限流信号，因为它搭在一次本来就要发生的响应上：

```bash
curl -s -H 'Authorization: Bearer <token>' localhost:8788/admin/quotas
```

```json
{"count":2,"full":0,"data":[
 {"uid":"demo-uid-0001","model":"glm-5.3","percent":0.0,
  "resetAt":1794312646,"resetIso":"2026-11-10 12:10:46","secondsLeft":17146,
  "full":false,"seenAt":1794295498}]}
```

每个模型有各自的窗口：相隔几分钟调用的两个模型，报回来的重置时刻差了几个小时。
派发器在租用账号之前读它，而上游已经声明**用满**的窗口，就按它确实是拒绝来处理
——窗口重置前不再试这个模型，客户端拿到一个带 `Retry-After` 的 `429`，里面写的
就是那个时刻。 只是*高*的窗口不触发任何动作：上游没说这个模型不可用，拒绝一个
它本来会服务的请求，就是这个网关在自己发明限流。

上游从没描述过窗口的模型，这里是缺席而不是零——未知的用量不是空用量。

## 读积分余额

```bash
curl -s -H 'Authorization: Bearer <token>' localhost:8788/admin/credits
```

```json
{
  "balance": 320.5,
  "unit": "credit",
  "accounts": 1,
  "accountsWithCreditData": 1,
  "updatedAt": 1794244477,
  "updatedIso": "2026-11-09 17:14:37",
  "data": [{
    "uid": "demo-uid-0001", "nickname": "演示账号", "realm": "cn",
    "remain": 320.5, "used": 879.5, "size": 1200.0,
    "isPaidUser": false, "enterprise": false, "packages": 2,
    "earliestExpiring": null
  }]
}
```

这条路由只读凭证上已有的快照，一个上游请求都不发：余额组件可能频繁轮询它，而每
次刷新都要在每个账号上花掉一次计费请求。从没抓过快照的账号保持"未知"——
`balance: null` 且 `accountsWithCreditData: 0`——而不是被报成余额为 0。

API 客户端可以用自己的密钥读同一份汇总，走 `/v1/balance-summary`：

```bash
curl -s -H 'Authorization: Bearer key-one' localhost:8788/v1/balance-summary
```

```json
{"balance":320.5,"unit":"credit","realm":"cn","accountsEnabled":1,
 "accountsWithCreditData":1,"updatedAt":1794244477}
```

只有汇总：拿着聊天密钥的调用方没理由知道是哪个账号服务了它，所以这条路由不带
按账号的行；它只统计 `enabled` 账号，退役账号的旧余额不会被算成可花的钱。刷新
方式一样，用 `POST /admin/credits`。

抓取或更新快照：

```bash
curl -s -X POST -H 'Authorization: Bearer <token>' localhost:8788/admin/credits
```

```json
{"busy": false, "refreshed": 1, "failed": 0, "balance": 320.5}
```

扫描按福利循环同样的间隔只走符合条件的账号；被跳过的账号不消耗间隔。已经有一次
在跑时回报 `busy: true` 并立刻
给出现有快照，而不是在它后面再排一次。refresh token 还在时，过期的 access token
也会被尝试刷新，所以一次计费 `401` 能把凭证救回来；一轮福利如果赚到了积分，会在
返回前刷新这个账号的快照，余额路由不会停在福利之前的旧数上。

`auto` 模式下，后台循环还会对已启用、快照缺失或超过 12 小时的账号逐个跑同一套
检查，失败会更快重试。它和手动刷新共用扫描锁，所以后台扫描进行中调用
`POST /admin/credits` 会带着当前快照回 `busy: true`。`manual` 模式不在后台扫描；
从 `manual` 切回 `auto` 后，下一个 tick 会恢复。

### 余额由什么组成，以及什么时候过期

```bash
curl -s -H 'Authorization: Bearer <token>' \
  'localhost:8788/admin/credits/demo-uid-0001'
```

```json
{
  "ok": true,
  "uid": "demo-uid-0001",
  "credits": {
    "remain": 320.5, "used": 879.5, "size": 1200.0,
    "usedPercent": 73.29, "remainPercent": 26.71,
    "isPaidUser": false, "enterprise": false,
    "earliestExpiring": null,
    "packages": [
      {"name": "免费包", "packageCode": "free-001", "remain": 320.5,
       "used": 679.5, "size": 1000.0, "unit": "credits",
       "grantReason": "官方活动发放", "state": "active",
       "daysLeft": null, "isExpired": false,
       "expireTime": "2034-11-30 00:00:00"},
      {"name": "体验包", "packageCode": "trial-001", "remain": 0.0,
       "used": 200.0, "size": 200.0, "unit": "credits",
       "state": "expired", "daysLeft": -8.7, "isExpired": true,
       "expireTime": "2026-11-01 00:00:00"}
    ],
    "updatedAt": 1794244477, "updatedIso": "2026-11-09 17:14:37"
  }
}
```

`state` 是 `active`（上游正从它扣减）、`available`（有余额但没在扣）、`used_up`
或 `expired` 之一。包的排列是按阅读顺序：在用的在前，然后按到期最近的，最后是已
经过期的。

给任何人看这份数据之前，有四件关于到期的事值得知道：

- **`expireTime` 是抵扣截止时间，不是计费周期的结束。** 上游两个都报，而免费包
  两者能差八年——周期结束只是计量重置的点。把周期结束当成过期，会让每个免费账号
  每到月底都被报成"即将到期"。
- **`daysLeft: null` 意味着"没有值得规划的到期日"**，要么上游没给期限，要么给了
  但超过 730 天。很远的期限仍然会把日期写在 `expireTime` 里。
- **企业账号没有个人资源包。** 它的额度来自企业用量端点，被合成成带
  `enterprise: true` 的一个包；对企业账号问个人端点会得到 `0/0`，读起来像"积分
  用完了"而不是"问错地方了"。
- **`daysLeft` 和 `isExpired` 是拉取时的标志。** 自动排序会从 `expireTime` 对当前
  时钟重新计算每个包的截止时间，所以快照之后跨过截止时间的积分不会被当成可花；
  被标为 `isExpired: true` 但截止时间解析不出来的包同样不可花，排序与
  `earliestExpiring` 因此保持一致。一个包列表抓取失败或被拒的快照会标成
  `partial`，不能覆盖完整快照；后台扫描负责让包列表本身保持最新。

明细路由上的 `?refresh=1` 会先抓一次，并与扫描共用锁；不带它时只读已存快照，
不向上游发任何请求。从未抓过快照的账号返回 `credits: null`、
`neverRefreshed: true` 和 `note`，而不是编造零；用 `?refresh=1` 或
`POST /admin/credits` 去抓。刷新失败时会保留上一份快照并说明——`ok: false` 加
原因和上一次的数字——而不是把可用的余额换成零。

## 跑一轮福利

后台循环跑在 `serve` 里面，每分钟醒一次，启动时还会先跑一次到期扫描。它使用固定的
**北京时间（UTC+8）**，不依赖宿主机或容器时区（没有 tzdata 的 scratch 镜像否则会
落成 UTC）。这里没有小时表，也没有调度设置项：调度器根据账号凭证文件里内部
`welfare` 块保存的进度，算出当前该跑什么。

每日调度的规则是：

- 允许尝试的时段是北京时间 00:05–23:30。00:05 的保护点避免和上游 00:00 重置抢跑；
  23:30 截止给下一次重置留出余量。
- 每日例程是签到、活跃上报、猫旅行、Buddy 盲盒和连登管家。成长任务不是每日例程：
  它们大多是一次性或限时活动，由独立扫描器在启动时以及允许时段内每 15 分钟检查
  一次（见下文）。
- 任务扫描器的状态和每账号台账放在一起，不写入每日 `done` 列表。扫描成功后下一次
  检查安排在 15 分钟后；失败后按 5 分钟、15 分钟、30 分钟、1 小时、之后每 2 小时
  退避；只剩夜间任务时仍按 15 分钟发现新活动，并在下一个 23:00 窗口（若更早）
  醒来执行夜间任务。下次检查时间会夹在允许时段内，例如 23:25 的扫描安排到次日
  00:05，而不是调度器不会执行的时间。五个每日例程都已经完成时扫描仍会跑，新的北京日
  也不会清空台账。
- 当北京日还没记录某个例程成功、且它的重试时间已过，这个例程就到期。启动时或任意
  一次 tick，晚起的进程都会立刻补做，而不是等下一个整点。
- 失败后按 5 分钟、15 分钟、30 分钟、1 小时、之后每 2 小时重试，直到截止时间。
  如果算出来的重试时间落在 00:05–23:30 之外，会挪到下一个开启点：一般情况是
  00:05；若重试会跨过 08:00 的夜间窗口关闭，则是当天 23:00。跨过 23:30 截止
  的重试等待次日 00:05 的保护点，因此持久化的重试时间总是调度器真能执行的时间。
  新的北京日会重置进度；错过的整天不会补跑，因为上游已经重置。
- 成功记录写在账号文件里，重启后继续生效。上游仍然是最终事实来源：例程会检查自己
  的状态或本身幂等，已经领取的奖励按成功处理，不会重复。
- 令牌续期与福利扫描解耦：每分钟循环会刷新进入到期前 24 小时余量的令牌，即使
  `WB_WELFARE_ENABLED=false` 也运行；失败后等 15 分钟重试，被拒凭证每 6 小时复核。
  这覆盖所有账号，包括任务开关关闭的账号。
- 账号之间错开两秒，调用之间保留固定的一秒反爬间隔。

唯一真实的上游时钟窗口是夜间专属成长任务 `black_cat`：只在 23:00–08:00（北京
时间）计数。成长例程白天照常处理普通任务；如果窗口关闭时只剩夜间任务，就报告为
`deferred`，扫描器仍每 15 分钟寻找新的白天活动，并在下一个 23:00 窗口尝试夜间任务
（23:00–23:30 是当天最后一次机会）。
如果成长任务有未领取或未完成的工作，就报告为 `failed` 并按正常退避重试。
deferred 不算失败。官方的
[WorkBuddy 夜猫子计划页面](https://cloud.tencent.com/act/pro/workbuddy) 把时段写成
23:00–次日 08:00、使用 GLM-5.2 新建对话；成长计划任务卡（`/profile/growth-center`）
写的是“夜间23点-次日8点，新建对话并成功使用「GLM-5.2」，每天1次，累计3天”。把
23:00–23:30 当作同一个北京日的最后一次机会，就是按这句“每天1次”的规则来的。

`WB_WELFARE_ENABLED=false` 或 `PATCH /admin/settings {"welfareEnabled":false}`
会立即暂停福利循环，不碰 API；面板保存这个选择。当天重新开启后会从已保存的进度
补做。自动模式的积分扫描仍跟随 `WB_POOL_MODE`。调度时间和重试常量是内部产品
行为，不是设置；需要窗口外跑就手动触发一轮。

`tasksEnabled` 决定哪些账号参与福利，`enabled` 只管 API 派发；所以被移出派发的
账号只要任务开关还开着，照样会跑每日福利。企业号和静态 API Key 没有个人福利体
系，会被跳过。后台循环和手动的 `POST /admin/welfare` 共用一把进程内运行锁；手动
跑也会在账号之间错开、在执行前刷新临近过期的令牌、跳过调度器同样会跳过的账号
（登录过期、受限、冷却中），而不是继续向它们发请求；显式 `uid` 指向非个人、关闭
了 `tasksEnabled` 或当前无法运行的账号时会回 `400`。只是过期但还有 refresh token
的账号仍会先续期。

实时 `GET /v2/activity/growth/tasks` 列表才是当前活动是否运行的权威；`welfare::tasks`
只保留已知 code 的事件构造与人工动作知识，目录里的名称和奖励只作为上游缺字段时的
回退。每条任务采用上游的标题、目标、奖励和进度，并执行活动有效期：`locked`、已过
`valid_end`、尚未到 `valid_start` 的任务会被跳过（锁定/过期按已完成跳过，未开始则
重试），日志写明原因。不认识的 code 会带标题记日志并跳过，不猜测。活动会上下线，
所以实时列表没返回的 code 永远不会运行；静态目录保留旧 code 是为了活动回归时仍能
构造事件。小程序专属任务集没有实现。

### 成长任务：自动与手动

成长例程会接取、点亮并领取实时列表里所有能用桌面端事件构造进度的任务（例如
`RichMeow_Chat`、`first_buddy`、`chat_5`、专家/团队/技能/画布/模板、资料库、主题、
自动化、灵感案例，以及 23:00–08:00 北京时间窗口内的夜间任务 `black_cat`）。
`claim: false` 只停在领取之前；已经 `claimed` 的任务不再动。

**不调用模型，也不写死付费模型。** 福利通过向成长上报端点发送桌面端形状的事件
完成任务，从不调用 chat/model 端点，所以完成任务不消耗积分。画布和专家上报带
`cost: 0`。通用对话、专家、自动化和桌面对话链事件使用每周期的实时目录中明确
免费的模型（回退到内置快照的免费模型），而不是 `deepseek-v4-flash` 或
`fast-model` 这类可能计费的固定 id。只有明确要求模型的 `Model_chat_GLM5.2` 与
夜间 `black_cat` 活动会在事件元数据里写出所需模型，仍然不会真的调用它。Buddy
盲盒消耗的是成长能量，不是积分。

**先读实时元数据，再用常量回退。** 任务标题、说明、目标、奖励、进度和有效期都来自
实时 API，并直接进入日志。专家 id 先读任务深链（包括嵌套的 `deeplink`）或说明，
再回退到固定表，所以活动换专家或新的 `expert_use_*` 任务不需要改目录就能运行。
资料库、灵感案例、技能、主题和模板的资源值同样优先读任务链接或说明里的查询参数，
然后才回退到 `welfare::events` 的常量。不认识的、不是专家的 code 会带标题记日志并
跳过，不猜测。

三类工作需要手动处理：

- **桌面端操作**：`Buddy_App`、`Buddy_App_QQ` 和 `Buddy_APP_Click`。网关可能已完成
  接取，但永不伪造进度；日志会写出桌面端操作和深链。请在 WorkBuddy 桌面端完成操作；
  上游随后报告完成时，下一次开启领取的成长任务运行可以代领，否则在 WorkBuddy 里
  手动领取。
- **站外真实操作**：`wb_wechat_oa_subscribe_task`、`wb_finder_follow` 和
  `Expert_Philanthropy` 需要通过微信或 WorkBuddy 小程序关注官方公众号/视频号满
  24 小时，或真实捐款。它们设置了
  `unforgeable_reason`，网关永不接取它们、也不伪造进度；请在 WorkBuddy/微信里完成
  操作，上游随后报告完成时，下一次开启领取的成长任务运行会自动代领。
- **未知或已下线的 code**：不认识的 code 在未完成时会记日志并跳过；实时列表没返回
  的 code 永远不会运行。上游报告某个未知 code 已完成时，后续开启领取的运行仍可
  领取其奖励。只有等活动回归并核对动作后再加自动化。

2026-12-17 的实时读取返回了四个桌面任务：`RichMeow_Chat`（“桌面端对话1次”，50 积分，
有效期到当天北京时间 23:59）、`first_buddy`（“领取一只 Buddy”，300）、
`Buddy_APP_Click`（“体验 WorkBuddy「发现应用」”，50，仅桌面端）和
`wb_finder_follow`（“关注「腾讯 WorkBuddy」公众号与视频号”，50，需手动微信操作）。
前两个和 `wb_finder_follow` 已经是 claimed；`Buddy_APP_Click` 已接取但仍需桌面端操作。
这次读取没有新的任务 code；实时列表里没有的旧目录行属于已结束活动，不会运行。

### 活动任务台账与扫描器

`GET /admin/accounts` 现在为每个账号返回顶层 `tasks` 块：`entries` 与 `scan`。
`entries` 是持久的账号级台账，记录 code、标题、说明、奖励、目标与进度、上游状态、
处理方式（`auto`、`desktop`、`manual`、`unknown`）、深链、有效期、锁定、最近一次
扫描是否仍出现、首次/最近出现时间与领取时间。已领取记录即使活动从实时列表消失也
保留为历史；一次性任务不会被领取第二次，删除本地状态也不能让上游重新发放。`scan`
记录上次检查、下次检查、失败次数和最近错误。已领取任务在台账和面板中都是终态：
滞后扫描仍报领取前状态时，不会把 claimed 状态或进度改回去。过期和缺席也会压过
“需手动/已锁定”的展示，退场任务不会留在活跃计数里。台账位于账号内部 `welfare`
块中，跨北京日保留；五个每日 `done`/`attempts` 字段不再写入成长任务。

扫描器在启动时以及北京时间 00:05–23:30 每 15 分钟运行一次，独立于五个每日例程。
`POST /admin/welfare` 带 `routine=growth`（账号任务区域的“检查任务”按钮）会立即触发
同一次扫描；不带 routine 的默认请求为了 API 兼容仍会跑六个例程，而面板的每日福利
对话框只发送五个每日例程。展开的账号详情显示该账号的待处理、需手动、已领取、
已过期和已下架任务，含奖励、截止时间与实时操作说明；已领取/已过期/已下架默认
折叠为历史；`GET /admin/accounts` 携带同样数据。
最新扫描没返回的任务会标成已下架，但仍保留为历史。任务列表解析要求成功信封和
`data.tasks` 数组：应用层错误或畸形应答会退避，而不是装成空列表；合法空列表则是
成功扫描并下架缺失活动。面板的“检查任务”按钮显示自己的进度指示，共享忙碌状态只
禁用按钮。

想手动跑一轮——在每日调度之外，或者看看某个账号会拿到什么：

```bash
# 所有开了任务且有个人福利的国内账号，领取
curl -s -X POST -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' -d '{}' \
  http://127.0.0.1:8788/admin/welfare

# 只跑这一个
curl -s -X POST -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' -d '{"uid":"demo-uid-0001"}' \
  http://127.0.0.1:8788/admin/welfare

# 只汇报进度，不领奖
curl -s -X POST -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' -d '{"claim":false}' \
  http://127.0.0.1:8788/admin/welfare

# 只跑这一轮里的一个例行，不是六个一起
curl -s -X POST -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' -d '{"routine":"checkin"}' \
  http://127.0.0.1:8788/admin/welfare

# 账号任务区域的立即成长任务扫描
curl -s -X POST -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' -d '{"routine":"growth"}' \
  http://127.0.0.1:8788/admin/welfare
```

```json
{"data":[{"uid":"demo-uid-0001","ok":true,
          "completed":["checkin"],"deferred":[],"failed":[],
          "earnedCredit":400,
          "logs":["开始为账号 演示账号 运行福利自动化...","签到成功，连签 5 天","…"]}],
 "routines":["checkin"]}
```

带领取的手动运行会写同一份进度，所以当天晚些时候调度器不会再重复跑。
`claim: false` 会跳过领奖动作：不发送签到、跳过旅行领取、盲盒开启和礼包/档位/
抽奖，成长任务也在领取前停下。进度报告（活跃事件、旅行出发、补签卡使用等）仍会
执行，但不会写入例程的 `done`/`attempts` 进度。手动运行仍然遵守 `black_cat` 的
夜间窗口。

手动 API 仍接受六个例程的固定顺序——签到、活跃上报、成长任务、猫旅行、buddy
盲盒、连登管家——而 `routine` 点名要跑哪几段，写成逗号分隔的列表（`box,butler`）。
它是为"某一段失败了、其余已经跑过"准备的：这时候重跑整轮，会把每一段之间的间隔都
为已经做完的工作再付一遍。名字是 `checkin`、`activity`、`growth`、`travel`、`box`
和 `butler`；不认识的名字会被拒并附上这份列表，而不是退回整轮——打了 `chekin` 的
调用方要的是签到，悄悄把六个都跑一遍会让它把福利花错地方。面板的每日福利对话框
只发送五个每日例程；账号任务区域发送 `routine=growth`，而每日调度器用台账的扫描
计划处理成长任务，不再依赖每日 `done` 列表。

一轮领取会汇报连签天数、点亮并领取成长任务、跑猫旅行、开 buddy box、问连签管家，
然后把 `lastCheckin`、`lastActivityReport` 和内部 `welfare` 进度写回凭证文件，
好让下一轮分得清"已经做过"和"还没做"。只有开了 `tasksEnabled` 的国内个人账号会被
碰，而且每个例行自己吞自己的错：一个任务失败不会中断这一轮的其余部分。
`/admin/welfare` 应答里的 `completed`、`deferred`、`failed` 分别列出完成、等待夜间
窗口和需要重试的例程；只有出现失败时 `ok` 才为 false。

每日签到只存在于国内区域，而且它跑在计费主机上而不是对话主机上。
`WB_CN_BILLING_UPSTREAM` 可以固定这个主机，所以这个例行也能对着本地桩上游跑。
发 `daily-checkin` 之前它会先问 `checkin-activity-status`：只有 `code` 为 0、
`data.active` 为 true、`data.today_checked_in` 严格为 false 时才发签到请求。
字段缺失、活动未开放或今天已经签过都会跳过 POST，避免重复动作。

## 读日志

网关记下的每一件事——一次被受理的对话（模型、账号前缀、是否流式、到受理花了多
久）、运维动作、一轮福利、一次失败的刷新、一个够不着的目录上游——都留在一个有界
环里，并且能通过 HTTP 读，于是面板可以显示你不在的时候发生了什么，不需要宿主机
的 shell。

```bash
# 你还没看过的行，旧的在前
curl -s -H 'Authorization: Bearer <token>' \
  'http://127.0.0.1:8788/admin/logs?since=14&limit=20'
```

```json
{"seq":18,"lines":[{"seq":15,"at":1794276925006,"iso":"10:15:25.006",
                    "level":"INFO","target":"wb2api::api::admin",
                    "message":"an operator imported the account demo-uid-0001"}]}
```

`seq` 就是续读位置：把见过的最后一个作为 `since` 传进去，拿到的就只有新的。环里
只留最近 500 行，所以离开一小时的读者会看到最近 500 行、漏掉中间那段——每隔几秒
轮询的面板永远察觉不到。

内置控制面板从控制台加载起轮询 `GET /admin/logs?since=seq`（诊断抽屉打开时更
频繁），把日志尾连同级别/文本过滤和暂停/继续一起展示。实时尾行给 shell 用，或者
给一个不想轮询的活动流用：

```bash
curl -N -H 'Authorization: Bearer <token>' \
  http://127.0.0.1:8788/admin/logs/stream
```

```
event: log
data: 10:15:44.102 INFO wb2api::welfare: [demo-uid-0001] 签到成功，连签 5 天
```

两个路由都要管理凭证。`RUST_LOG` 决定什么进环，和决定什么打到终端完全一样：默认
只留 `info` 及以上，调到 `debug` 才会多出那些上游失败——正是它们解释了模型列表
为什么是空的、积分扫描为什么一个都没刷新到。网关从不记录凭证——没有任何一条日志
会写出访问令牌或刷新令牌——所以只要调用方已认证，这条尾行可以交给浏览器。

## 看计数器

面板的第一个问题是"它还正常工作吗？"，答案是一组自启动以来的计数器：

```bash
curl -s -H 'Authorization: Bearer <token>' http://127.0.0.1:8788/admin/stats
```

```json
{"uptimeSecs":17,"requests":5,"failures":0,"inFlight":1,
 "routes":{"chat":{"requests":2,"failures":0,"avgMs":21},
           "admin":{"requests":2,"failures":0,"avgMs":1228}},
 "models":{"deepseek-v4-flash":{"requests":2,"promptTokens":18,"completionTokens":6,"creditsUsed":0.84}},
 "accounts":{"demo-uid-0001":{"requests":2,"failures":0,"promptTokens":18,"completionTokens":6,"creditsUsed":0.84}}}
```

`inFlight` 是此刻正在发生的事，其余只增不减。`routes` 按族分（`chat`、
`messages`、`responses`、`models`、`admin`、`health`、`other`），`models` 按客户端
点名的模型分，`accounts` 按服务过请求的账号分——这是该和池子容量对照的数字，因为
一个账号同时最多服务两个请求。`avgMs` 是整数毫秒。`creditsUsed` 是上游在用量块
里返回的 `credit` 按模型或账号累计，没有报告过时为 `null`。面板的运行概览会把
按报告积分排名靠前的账号读成“按账号”列表。

这组数字有四条刻意的性质：

- **它们是自启动以来的，而且只在内存里。** 重启即归零，也不写盘，所以面板问不出
  "昨天发生了什么"。更长的记忆在 `/admin/logs`。
- **模型行只在上游报了用量时才存在。** 什么都没产出的那一轮报的是 `0/0`，而一行
  零读起来像失败，不像一个空回答。账号行则数每一个到达账号的请求，有没有用量都算。
- **`5xx` 是失败，`4xx` 不是。** 被拒的请求是客户端错误，网关答得没错；
  `failures` 数的是网关自己坏掉的时候。
- **积分消耗由上游报告，不靠估算。** 没有 `credit` 字段时保持 `null`，不会变成
  0；上游报告了 0 则是真实的免费请求。网关不会拿 token 乘模型倍率去填补缺值。
  流式消费从原始上游块读取，因为 Messages 和 Responses 的客户端转换不会把每个
  上游用量字段都传出去。

两张表都限制在 256 个键。模型 id 是客户端自己填的，所以一个不设上限的按模型映射
就是一个名字好听的内存泄漏；到上限后新的键不再收入，而请求仍然计入总数。

## 把客户端接上来

OpenAI 形状的客户端：

```bash
export OPENAI_BASE_URL=http://127.0.0.1:8788/v1
export OPENAI_API_KEY=key-one
```

Claude 形状的客户端：

```bash
export ANTHROPIC_BASE_URL=http://127.0.0.1:8788
export ANTHROPIC_AUTH_TOKEN=key-one     # 或者 ANTHROPIC_API_KEY
```

模型 id 是上游自己的，所以从 `/v1/models` 读，别照着某家的命名猜。Anthropic
SDK 把密钥放在 `x-api-key` 里发送，网关和 bearer 一样接受。

## 部署网关

支持三种生产部署方式：Podman Quadlet、Compose，以及发布二进制配合 systemd 用户
单元。`deploy/` 下的两个容器定义都直接从 GHCR 拉取已发布镜像：
`ghcr.io/niyueee/wb2api:latest`（生产请固定 `vX.Y.Z` tag）。镜像里只有静态二进制
和内嵌面板，运行时不需要 Bun、Node 或静态目录。

完整命令、accounts 持久目录权限（容器 UID 1000）、镜像仓库登录和包可见性、健康
检查以及升级/备份说明见[部署](deploy.zh.md)。默认端口是 `8788`，控制面板挂在
`/`。

## 用真实账号验证

使用自己的账号，不要用主账号。

1. 启动服务并打开管理员会话，或者设置 `WB_ADMIN_KEYS` 后启动。
2. 调用 `POST /admin/login`，在浏览器打开返回的 `authUrl` 并确认，然后轮询
   `GET /admin/login/{state}`，直到 `status` 为 `completed`。
3. 读 `/v1/models`，选择 `isFree: true` 的模型。真实账号验证只使用免费模型，
   不用付费模型做测试。
4. 只验证 API 时，启动前设置 `WB_WELFARE_ENABLED=false`；除非就是想验证自动模式
   的后台计费扫描，否则同时设 `WB_POOL_MODE=manual`。手动调用
   `POST /admin/welfare` 是单独的决定：签到、旅行和领奖都会改变账号状态。
5. 凭证、token 和管理会话密钥不要放入仓库、文档或聊天。临时密钥只放在环境变量
   里；验证结束后停止服务并清理。

## 排查

| 现象 | 原因 | 处理 |
|------|------|------|
| `no accounts configured — sign in with POST /admin/login first` | 池子是空的 | `POST /admin/login`，或者导入一个凭证 |
| `no usable cn account (2 of 2 loaded): …: access token expired` | 访问令牌过期了 | `POST /admin/accounts/{uid}/refresh`；返回 `401` 就只能重新登录 |
| `…: login expired — sign in again with POST /admin/login` | 上游在刷新时拒绝了凭证（`lastError` 里有上游自己的原因，例如 `code 12153`、`invalid_grant`） | 服务每 6 小时会复核被拒凭证；也可以 `POST /admin/accounts/{uid}/refresh` 强制复核，或带该账号的 `uid` 重新 `POST /admin/login` / 点控制台的“重新登录” |
| `…: cooling down for 40s` | 这个账号上一次请求失败了 | 等；原因写在文件上 |
| `every cn account is busy (2 in flight)` | 并发超过账号数 × 2 且持续超过固定的 20 秒等位 | 加账号或降低并发 |
| `too many concurrent chat requests (limit N)` | 全局对话名额都被在飞回复占着 | 重试，或者调大 `WB_MAX_CONCURRENT_CHAT` |
| `413` 带 `request body exceeds the N byte limit` | JSON 请求体超过固定的 16 MiB 上限 | 少带点上下文，或改用压缩/流式流程 |
| `static API keys (ck_/pt_) are not supported` | 导入或刷新用了静态平台 Key | 走设备码流程登录，并使用那份凭证 |
| 账号上出现 `restricted by upstream for Ns` | 上游对这个凭证回了 `403 / 11140` | 等窗口过去；不要把同一个请求换号重试 |
| `upstream account restriction in effect; dispatch is paused for Ns` | 15 分钟内两个账号被限制，池子主动暂停 | 等暂停结束；重启只清掉内存里的暂停，不会清账号级限制 |
| `empty upstream stream` 或 `empty_reasoning_only` | 上游没给出可用的输出 | 重试这一轮；如果总是把预算花在思考上，检查模型的思考档位 |
| `401` 带 `missing or invalid API key` | 客户端密钥既不是静态 Key 也不是面板托管的 Key | 用 `/admin/api-keys` 里的 Key（或 `WB_API_KEYS`）；面板一旦接管 Key 管理，API 就保持关闭 |
| `401` 带 `missing or invalid admin credential` | 没有会话，且密钥不在 `WB_ADMIN_KEYS` 里 | 用 `POST /admin/session` 登录，或者发管理密钥 |
| `429` 带 `too many login attempts` | 一分钟内错了五次 | 等 `Retry-After` 那么久再试 |
| `402` 带 `insufficient_quota` | 尝试过的账号都报积分不足 | 看 `/admin/credits` 并刷新快照；加有余额的账号，或者接受空账号被使用才切 `manual` |
| 自动模式没有优先选最近到期的账号 | 快照缺失/过期、池子处于 `manual`，或所有候选都同级/为空 | 跑 `POST /admin/credits`，看 `/admin/pool` 的 `mode` 和 `fundingTier`；切回 `auto` 会恢复扫描 |
| 空账号明明闲着仍回 `503` 忙 | 自动模式在有非空候选时不会溢出到已知空账号 | 等有余额账号空位、加容量，或者改用 `manual` |
| 重启后 `PATCH /admin/pool` 的切换没了 | 面板状态文件写不进去，或那次 PATCH 没成功 | 看日志；`PATCH /admin/pool` 会保存到 `accounts/panel/settings.json` |
| 改了 `WB_MODELS`/`WB_POOL_MODE`/`WB_WELFARE_ENABLED` 没生效 | 面板保存过的值盖过环境变量/配置种子 | 在面板里改，或者删除 `accounts/panel/settings.json` 里对应的块 |
| 撤销最后一个托管 Key 后 API 仍然拒绝 | 按设计，撤销所有托管 Key 会让 API 保持关闭 | 创建新 Key，或加一个静态 `WB_API_KEYS` Key |
| `/admin/welfare` 返回 `"deferred":["growth"]` | 只剩夜间任务，而北京时间 23:00–08:00 窗口已关闭 | 发现扫描仍每 15 分钟运行，夜间任务在下一个 23:00 窗口执行；这不是失败 |
| 某个福利例程到当天结束仍未成功 | 重试到了内部 23:30（北京时间）截止点 | 下一个北京日会重置进度；手动运行仍可立即尝试 |
| 改密码时 `401` 带 `the current password is wrong` | 当前密码字段不对 | 发当前真正能登录的那个密码 |
| `400` 带 `invalid JSON body` | 请求体不是合法 JSON | 检查请求体；错误里写了解析失败的位置 |
| 启动时说生成了密码但你没看到 | 一次性打印滚过去了 | 删掉 `accounts/auth.json` 再重启，会生成新的 |
| `/v1/models` 列出了没想到的 id | 答话的是内置快照 | 上游抓取失败了；检查网络，并确认有账号是 `ready` |
| 导入后 `/admin/accounts` 是空的 | 导入被拒绝了 | 答案里写了原因；没有 uid 的凭证会被拒 |
| `503` 里带 `check this machine's network` | 到上游主机没有路由 | 修网络；账号不会被停 |
| 容器里 `500 io error: Permission denied` | 挂载的 accounts 目录不可写 | `--userns=keep-id`，或者把目录拷进去 |
| 浏览器页面拿不到回答，控制台点名 `CORS` | 页面的来源不在 `WB_CORS_ORIGINS` 里 | 加上 `scheme://host[:port]` 再重启；没列进来的来源一个策略头都没有 |
| 面板跑一会儿后每个 `/admin/*` 都 `401` | 固定的 12 小时会话过期了 | 重新登录；需要长期跑的自动化用管理密钥 |
| `/admin/logs` 停在一行更旧的地方 | 环里只留了最近 500 行 | 带 `since=` 轮询，或者改看 `/admin/logs/stream` |
