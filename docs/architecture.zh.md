# 架构

> [English](architecture.md) | 简体中文

本页说明 `wb2api` 是怎么拼起来的：每个模块负责什么、一次请求怎么流过它们、
以及新行为从哪里接进去。

## 请求的形状

```
client ──HTTP──▶ api::router ──▶ upstream::ChatChannel ──▶ workbuddy.cn
                  │                     │
                  │                     └─ pool（账号选择）
                  │                     └─ identity（出站头族）
                  │                     └─ sse（帧解析）
                  │
                  └─ api::translate（Anthropic ⇄ Chat Completions）
                  └─ api::stream（面向客户端的 SSE 帧）

运维者 ──HTTP──▶ api::admin ──▶ 同一个 pool（登录、账号、刷新、福利）
```

两半共用同一个 [`pool`]。这正是管理半边"热"的原因：通过路由加进来、禁用或删掉
的凭证，就是派发器和调度器下一秒读的那个凭证——因为只有一个池子，它跟着进程活
着。

请求永远到不了某个具体上游：[`api`](../src/api/mod.rs) 只持有
`Arc<dyn ChatChannel>` 并调用 [`upstream::ChatChannel::chat`]。`WorkBuddy`
实现从池里租一个账号、组出站头、发送请求体，然后交回一串 SSE 行。API 层再把
这个流折叠成一个 JSON 对象，或者逐帧转换成客户端要的形状。

## 模块职责

| 模块 | 负责 |
|------|------|
| `config` | 设置：环境变量优先，可选 `config.json` |
| `error` | 错误类型及其 OpenAI / Anthropic 错误体映射 |
| `realm` | 两个区域及其端点，含可固定的国内版 base |
| `identity` | 桌面端 / VSCode / CLI 三套出站头族 |
| `account` | 凭证模型、JWT 声明读取、出站头集 |
| `store` | `accounts/` 下每个账号一个 JSON 文件 |
| `pool` | 按优先级分组选择、冷却与在飞名额 |
| `http` | 共享 `reqwest` 客户端与 JSON 辅助函数 |
| `auth` | 设备流登录与令牌轮换 |
| `credits` | 积分余额、资源包及其到期 |
| `password` | 运维口令：摘要、校验、修改 |
| `session` | 口令登录签发的会话，以及登录预算 |
| `catalog` | `GET /v1/models` 背后的模型目录，按区域缓存 |
| `upstream` | 对话通道：请求体构造、故障转移、SSE 折叠 |
| `api` | 路由、共享状态、面向客户端的错误映射 |
| `api::admin` | 运维路由：登录、账号、刷新、福利 |
| `api::responses` | `OpenAI` Responses 路由及其翻译 |
| `api::credits` | 积分路由：池余额与单个账号的资源包 |
| `api::logs` | 日志路由：一段有界尾行，以及它的实时流 |
| `api::stats` | 计数器中间件与统计路由 |
| `api::models` | 运维视角的目录：来源与倍率 |
| `api::cors` | 浏览器来源策略，套在每条路由上 |
| `observe` | 装日志的环，由一个 `tracing` layer 喂 |
| `stats` | 自启动以来的请求、令牌与账号计数器 |
| `welfare` | 每日福利周期及其各例行 |
| `scheduler` | 驱动 `welfare` 的后台循环 |

## 日志作为一种资源

网关同时把日志写进终端和一个有界环，用的是同一个 [`tracing`] subscriber：
[`observe::RingLayer`] 把每一个通过 `RUST_LOG` 过滤的事件拷进环里，
[`api::logs`] 再把它发出去。不存在第二条"顺便也记一下"的代码路径，所以运维通过
HTTP 读到的就是进程打印出来的那些——不多也不少。

对外有两种形状，因为面板和 shell 要的东西不一样。`GET /admin/logs?since=N` 答出
读者还没看过的行，带编号，下一次调用接着来；
`GET /admin/logs/stream` 把连接按住，每写一行就推一行。环里留 500 行，实时通道留
16 个读者，两者都有界，慢客户端撑不涨进程：跟不上进度的尾行会漏掉错过的那几行，
而不是拖慢请求路径。

网关从不记录凭证。没有任何一条日志会写出访问令牌或刷新令牌，这正是这条尾行只要
调用方已认证就能交给浏览器的原因。

浏览器策略是另一件事，也是另一个模块。[`api::cors`] 用配置好的来源列表套住每条
路由，自己答预检（路由本身没有 `OPTIONS` 处理器，预检要是走到它们那儿就是一个
`405`，浏览器从此不会再发真正的请求），并在它放行的应答上盖上
`Access-Control-Allow-Origin` 和 `Vary: Origin`。没有配置任何来源时这一层只转发，
这就是同源部署的行为和这个策略出现之前完全一样的原因。

## 计数器

[`api::stats`] 是一个中间件，而不是每个处理器里的一行 `record`：处理器只知道
自己的活，不知道整个界面的形状，而一个要靠新增调用才能知道新路由的面板，是一个
会过时的面板。中间件给路径分类、给处理器计时、给状态码计数，于是现存每一条路由
和今后新增的每一条路由都自动覆盖。

令牌是例外，原因值得一说：上游把它们报在尾帧上，所以只有读流的那一个 pump 见得
到。[`api::stats::note_frame`] 是三个 pump 各自调用的同一行，它找的是一个 usage
对象，而不是知道每一族把它放在哪儿——`OpenAI` 族是
`prompt_tokens` / `completion_tokens`，Anthropic 族是 `input_tokens` /
`output_tokens`，Responses 族则嵌在 `response` 底下。让每个 pump 认自己那套拼法，
就是给三次搞错的机会。

每张表都限制在 256 个键。模型 id 是客户端自己填的，所以一个不设上限的按模型映射
就是一个名字好听的内存泄漏；到上限后新的键不再收入，而请求仍然计入总数。

## 目录是共享的，缓存因此才真的存在

[`catalog::ModelCatalog`] 住在 [`api::AppState`] 里，而不是每次请求现建一个。为
每次应答现建的目录带着一个空缓存开始，于是它的 TTL 只可能在一次请求的生命周期里
生效，而每一次 `/v1/models` 都要花掉一次上游调用——这既是浪费，也是指纹：一个轮询
模型列表的客户端看起来会像个扫描器。共享的实例才是 `WB_MODELS_CACHE_TTL_SECS`
真正管着的东西。

上面有两个读法。[`api::openai::models`] 取缓存里的答案，这对启动时问一次的客户端
是对的取舍。[`api::models`] 忽略年龄，因为盯着倍率那一列的运维问的是"刚刚变了吗"，
而五分钟前的数字是这个问题的错误答案。两者走同一个实例，所以强制刷新会把新鲜答案
留在公共路由能找到的地方。

倍率本身只是上游自己的数字，没有别的。目录什么都没说的模型报的是未标价，永远不是
免费：未知的倍率不是零倍率，把它叫免费会低估在它上面一个请求的花费。内置快照完全
不带倍率，所以由它应答的网关上每个模型都是未标价——这是诚实的答案，而不是一张编出
来的表。

## 扩展点

四个接缝承担了大部分后续工作：

1. **新的上游出口。** 实现 [`upstream::ChatChannel`] 并交给
   [`api::AppState::new`]。路由一行都不用改——API 层从不指名具体通道。同一模块
   里的 `FailingChannel` 就是最小实现的可参照例子。

2. **新区域或新身份。** [`realm::Realm`] 与 [`identity::Product`] 是封闭枚举，
   背后是数据表（`_ENDPOINTS`、UA 与版本常量）。新区域就是表里加一行，再在每个
   行为不同的方法里加一个 match 分支。

3. **新成长任务。** 在 [`welfare::tasks::TASK_SPECS`] 里加一行；如果需要新的
   事件形状，就在 [`welfare::events::build_events`] 里加一个分支。其余由 runner
   下一轮自动接上。

4. **新的运维动作。** [`api::admin`] 就是一个普通的路由模块：加一条路由、校验
   管理密钥、改池子。没有需要同步的命令层，因为这个服务本来就该一直开着，它提供
   的每个动作都是一个请求。

## 配置

每个设置都有 `WB_` 前缀的环境变量和默认值，所以裸跑 `wb2api serve` 不需要任何
配置文件。

| 变量 | 默认值 | 含义 |
|------|--------|------|
| `WB_HOST` | `127.0.0.1` | 服务绑定的网卡 |
| `WB_PORT` | `8788` | 服务绑定的端口 |
| `WB_ACCOUNTS_DIR` | `accounts` | 凭证文件所在目录 |
| `WB_API_KEYS` | *(空)* | LLM 路由的逗号分隔 bearer 令牌；为空表示不鉴权 |
| `WB_ADMIN_KEYS` | *(空)* | `/admin/*` 的逗号分隔 bearer 令牌；独立的一套，不回退 |
| `WB_CORS_ORIGINS` | *(空)* | 允许浏览器页面调用的逗号分隔来源；空即只许同源 |
| `WB_CN_CHAT_UPSTREAM` | `https://copilot.tencent.com` | 国内版对话主机 |
| `WB_MAX_CONCURRENT_CHAT` | `8` | 同时在飞的对话数 |
| `WB_ACCOUNT_SLOT_WAIT_SECS` | `20` | 请求等待空闲账号名额的时长 |
| `WB_WELFARE_ENABLED` | `true` | 后台循环是否运行 |
| `WB_WELFARE_GAP_SECS` | `1.0` | 两次福利调用之间的间隔 |
| `WB_MODELS_CACHE_TTL_SECS` | `300` | 拉到的目录缓存多久 |
| `WB_ADMIN_SESSION_TTL_SECS` | `43200` | 口令会话活多久 |
| `WB_CN_BILLING_UPSTREAM` | `https://www.codebuddy.cn` | 国内计费主机 |
| `WB_CHECKIN_HOURS` | `0,8` | 允许签到的本地小时 |
| `WB_TRAVEL_HOURS` | `1,9` | 允许旅行例行的本地小时 |
| `WB_KEEPALIVE_HOURS` | `2` | 允许刷新令牌的本地小时 |
| `WB_CAT_HOURS` | `1` | 允许夜猫子任务的本地小时 |

`RUST_LOG` 控制 tracing 过滤器，默认 `wb2api=info,warn`。

账号目录下可选的 `config.json` 先读，环境变量覆盖在它上面——密钥留在环境里，
偏好留在文件里。未知键会被忽略，所以旧文件对新二进制照样可用。

## 凭证文件

每个账号一个 JSON 文件，名为 `<uid>.json`，用官方桌面客户端写出的 camelCase
形状：

```json
{
  "uid": "1234567890",
  "nickname": "example",
  "realm": "cn",
  "product": "workbuddy",
  "domain": "copilot.tencent.com",
  "accessToken": "…",
  "refreshToken": "…",
  "expiresAt": 1794320274,
  "source": "oauth",
  "enabled": true
}
```

`realm` 取 `cn` 或 `intl`；`product` 取 `workbuddy`、`vscode` 或 `cli`。解析不了
的文件只会带着警告被跳过，不会让网关起不来；目录本身已被 git 忽略。

## 失败策略

| 情况 | 报成 |
|------|------|
| 没有账号能服务该区域 | `503` / Anthropic `overloaded_error`，并逐账号说明原因 |
| 上游返回非成功 | 原样透传上游状态码，响应体截到 600 字符 |
| `401` | 先刷新一次令牌并用同一账号重试，之后才换号 |
| 本机没有网络通路 | `503` 并提示检查本机网络，且**不**停放账号 |
| 所有账号都忙 | 等 `WB_ACCOUNT_SLOT_WAIT_SECS` 后报 `503` |
| 流在body中间断掉 | 客户端收到终止错误帧；一个字都没吐过的流会在同一账号上重试一次 |

失败账号会被停放 60 秒并记下原因，下一个请求因此跳过它，账号列表里也能看到
为什么。

## 刻意没做的部分

参考实现里的看板、多 Key 权限分发、媒体生成、CodeArts 出口、用量流水与更新
检查都没有实现。[`upstream::ChatChannel`] 接缝与声明式任务目录的存在，正是为了
让这些后续能加进来，而不用重构现在已经有的东西。

参考实现的*运维*界面则被刻意改成了另一种形状。它给的是一次性命令（`login`、
`accounts`、`refresh`、`welfare`），得对着一个已经在内存里握着账号的进程敲。
本网关让服务一直开着，把同样的动作暴露成 [`api::admin`] 路由：通过
`POST /admin/accounts` 加进来的账号，下一个请求就在轮询里了——不需要重启，也不
会出现第二个需要自己维护一份池子视图的进程。
