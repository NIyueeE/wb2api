# 使用

> [English](usage.md) | 简体中文

本页是运维者的操作路径：把凭证放进去、启动网关、问它能服务什么、然后调用它。
页面上每条命令都在本项目验证期间真实跑通过——登录、目录和 API 调用是对着本地
桩上游跑的——配置参考见[架构](architecture.zh.md)。

## 构建

```bash
cargo build --release      # 或者：just build-release
./target/release/wb2api --help
```

不需要配置文件：每个设置都有 `WB_` 前缀的环境变量和默认值，所以裸跑 `serve`
就能用。不带子命令运行二进制，会打印它最终解析出来的配置，这是看一次部署到底
会怎么做的最快方式：

```
$ wb2api --accounts-dir ./accounts
wb2api 0.1.0 — resolved configuration
  bind            127.0.0.1:8788
  accounts dir    ./accounts
  config file     ./accounts/config.json
  api keys        0
  max concurrent  8
  welfare         on
  welfare gap     1.00s
  checkin hours   [0, 8]
  accounts        2
```

## 把账号加进轮询队列

三条入口，最后都落到账号目录下一个 `<uid>.json` 文件：

**1. 走设备流登录**（常规方式）：

```bash
wb2api login --realm cn
```

命令先向上游要一个 `state`，打印授权链接，然后每两秒轮询一次，直到浏览器里
确认。窗口是十分钟；超时没确认就得重新开始。成功后它会读昵称、写
`<uid>.json`，然后退出：

```
Open this URL to authorise: https://copilot.tencent.com/authorize?state=st-…
wb2api: signed in as 演示账号 (demo-uid-0001) in the cn region
```

`--platform` 是上游记录的字符串；存下来的身份永远是桌面端（
`"product": "workbuddy"`）。决定出站身份的是凭证自己的 `product` 字段，所以把
文件改成 `cli` 或 `vscode`，就会按那个客户端派发——请求头、对话主机和请求体压
缩都跟着变。

**2. 直接丢一个凭证文件进去。** 磁盘形状是 camelCase，和官方桌面端写出来的一
样，所以从任何一边导出的凭证都能直接拷进来：

```json
{
  "uid": "demo-uid-0002",
  "nickname": "二号账号",
  "realm": "cn",
  "product": "workbuddy",
  "domain": "copilot.tencent.com",
  "accessToken": "…",
  "refreshToken": "…",
  "expiresAt": 4102444800,
  "enabled": true,
  "tasksEnabled": true,
  "source": "import"
}
```

`realm` 是 `cn` 或 `intl`；`product` 是 `workbuddy`、`vscode` 或 `cli`。解析不
了的文件只会带着一条警告被跳过，不会让网关起不来，所以一个坏凭证拖不垮整个池
子。

**3. 从另一台机器拷目录**——都是普通 JSON，而且 `accounts/` 按设计就是
git-ignore 的。

看看池子里现在有什么，以及每个账号是否真的能服务：

```bash
wb2api accounts
```

```
演示账号                         cn     workbuddy  ready
二号账号                         cn     workbuddy  disabled
```

最后一列是账号自己的解释：`ready`、`disabled`、`access token expired`、
`login expired — run wb2api login again`，或者 `cooling down for Ns`。文件上有
两个开关可以在不删除任何东西的前提下控制它：`enabled` 让账号退出 API 派发，
`tasksEnabled` 让账号退出福利周期。要彻底退役一个账号，删掉它的文件。

**池子在启动时加载一次。** `serve` 已经在跑的时候写进去的凭证，要到下次启动才
会被认——轮询继续用它启动时那一套。所以要么先加账号再启动，要么加完重启。这是
刻意的：重启是池子能给目录拍一张一致快照的唯一时刻。

某个账号快到过期时，手动轮换令牌：

```bash
wb2api refresh demo-uid-0001     # 指定 uid，一个账号
wb2api refresh                   # 所有需要刷新的账号
```

上游每次成功都会轮换 refresh token，所以返回的一对会写回文件。刷新返回 `401`
意味着凭证已经死了，只有重新 `login` 能救回来。

## 启动网关

```bash
wb2api serve                       # 127.0.0.1:8788
wb2api serve --host 0.0.0.0 --port 9000
```

```
wb2api: serving 2 account(s) from ./accounts on 127.0.0.1:8788
wb2api: no API key configured — the gateway is open; set WB_API_KEYS to close it
```

不设 `WB_API_KEYS` 时网关来者不拒，第一次跑正需要这样，而对外暴露的端口绝不
应该这样。暴露端口之前先设上：

```bash
WB_API_KEYS=key-one,key-two wb2api serve
```

`Ctrl-C` 会干净地关停：HTTP 服务排空，福利循环取消，进程打印
`wb2api: stopped`。

## 获取可用模型列表

```bash
curl -s -H 'Authorization: Bearer key-one' http://127.0.0.1:8788/v1/models
```

`/v1/models`（以及不带版本号的 `/models`）在没有账号能服务某个区域时也能应答，
但它更希望有：它会用一个可用凭证去问上游的 `/v3/config`，把答案整形成
`OpenAI` 的 model 条目，并按 `WB_MODELS_CACHE_TTL_SECS`（默认 300）缓存。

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
  "context_length": 128000,
  "max_output_tokens": 8192
}
```

`/v1/models` 没有能力字段的标准，所以这些标志按常见客户端会读的各种写法都发了
一份（`capabilities`、`abilities`、`supports_*`、`input_modalities` 等）。

上游够不着的时候——冷启动没网，或者没有能服务该区域的账号——网关用国内桌面端目
录的内置快照（27 个 id）应答，而不是回一个空列表，免得客户端以为"这个实例没有
模型"直接放弃。实时抓取永远优先；快照是地板，不是天花板。

## 调用端点

| 路由 | 家族 |
|------|------|
| `GET /health` | 存活探针，不需要凭证 |
| `GET /v1/models` | `OpenAI` |
| `POST /v1/chat/completions` | `OpenAI` |
| `POST /v1/messages` | Anthropic Messages |
| `POST /v1/messages/count_tokens` | Anthropic Messages |

每条路由也挂了不带 `/v1` 的版本，所以客户端配哪个基址都能用。密钥放在
`Authorization: Bearer <key>`；Anthropic 路由也收 `x-api-key` 加
`anthropic-version` 头。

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

服务不了的请求，用它来自那条路由的语言回答，客户端自己的错误解析器因此照样工
作。没有可用账号时：

```json
{"error":{"code":null,
          "message":"no usable account: no usable cn account (3 of 3 loaded): demo-uid: disabled; …",
          "type":"server_error"}}
```

## 队列怎么选账号

派发是逐请求的，而且刻意简单：先筛出能服务这个区域的账号，然后按轮询顺序取下一
个，跳过正在冷却或已在飞的。一个账号最多同时挂两个请求
（`MAX_IN_FLIGHT_PER_ACCOUNT`）；所有候选都忙时，请求最多等
`WB_ACCOUNT_SLOT_WAIT_SECS` 再失败，因为池子忙是瞬时状态，不是配置错误。

失败的请求会转向下一个账号，所以一个被限流的凭证不会拖垮整轮——最多试
`MAX_ATTEMPTS`（4）次。`401` 会先刷新一次令牌、在同一账号上重试，然后才轮走。
失败的账号会被停 60 秒，原因记在文件上，`wb2api accounts` 随后显示的就是它。
主机没有网络通路被算作这台机器的问题，不是账号的问题，所以什么都不停。

请求带一个会话键：`x-session-id` / `x-conversation-id` 头、负载里的
`session_id` / `conversation_id`，或者——客户端什么都没给时——从对话开头的消息
推导一个。这个键变成上游的 conversation id，所以多轮对话只要留在同一个账号上，
提示缓存就一直是热的。账号本身仍然是逐请求轮询选的。

## 跑一轮福利

后台循环跑在 `serve` 里面，按小时窗口工作，所以裸跑 `serve` 就会自己把当天的奖
励领了：签到和活跃上报在 `WB_CHECKIN_HOURS`（0 和 8），旅行和 buddy box 在
`WB_TRAVEL_HOURS`（1 和 9），令牌续期在 `WB_KEEPALIVE_HOURS`（2），夜猫子任务在
`WB_CAT_HOURS`（1）。账号之间错开两秒，调用之间隔 `WB_WELFARE_GAP_SECS`，这是
上游的反爬底线。`WB_WELFARE_ENABLED=false` 只关循环，不碰 API。

想手动跑一轮——在窗口打开之前，或者看看某个账号会拿到什么：

```bash
wb2api welfare                          # 所有开了任务的国内账号
wb2api welfare --uid demo-uid-0001      # 只跑这一个
wb2api welfare --no-claim               # 只汇报进度，不领奖
```

一轮会汇报连签天数、点亮并领取成长任务、跑猫旅行、开 buddy box、问连签管家，然
后把 `lastCheckin` 和 `lastActivityReport` 写回凭证文件，好让下一轮分得清"已经做
过"和"还没做"。只有开了 `tasksEnabled` 的国内账号会被碰，而且每个例行自己吞自
己的错：一个任务失败不会中断这一轮的其余部分。

每日签到只存在于国内区域，而且它跑在计费主机上而不是对话主机上，这就是唯一没办
法指向桩上游的例行。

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

模型 id 是上游自己的，所以从 `/v1/models` 读，别照着某家的命名猜。

## 排查

| 现象 | 原因 | 处理 |
|------|------|------|
| `no accounts configured — run wb2api login --realm cn first` | 目录是空的 | 登录，或者丢一个凭证文件进去 |
| `no usable cn account (2 of 2 loaded): …: access token expired` | 访问令牌过期了 | `wb2api refresh`；返回 `401` 就只能重新登录 |
| `…: login expired — run wb2api login again` | 上游把凭证作废了 | `wb2api login --realm cn` |
| `…: cooling down for 40s` | 这个账号上一次请求失败了 | 等；原因写在文件上 |
| `every cn account is busy (2 in flight)` | 并发超过了账号数 × 2 | 加账号，或者调大 `WB_ACCOUNT_SLOT_WAIT_SECS` |
| `401 token expired: missing or invalid API key` | 客户端密钥不在 `WB_API_KEYS` 里 | 检查密钥，或者不设 `WB_API_KEYS` 换一个开放网关 |
| `/v1/models` 列出了没想到的 id | 答话的是内置快照 | 上游抓取失败了；检查网络，并确认有账号是 `ready` |
| 新加的凭证没被用上 | 池子在它存在之前就加载完了 | 重启 `serve` |
| `503` 里带 `check this machine's network` | 到上游主机没有路由 | 修网络；账号不会被停 |
