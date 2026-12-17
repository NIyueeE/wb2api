# Lint 策略

> [English](lint-policy.md) | 简体中文

在 `Cargo.toml` 的 `[lints]` 表中声明:

| Lint | 级别 |
|------|------|
| `unsafe_code` | forbid |
| `missing_docs` | warn |
| clippy `all` | deny |
| clippy `pedantic` | deny |
| clippy `unwrap_used` / `expect_used` / `dbg_macro` | deny |
| clippy `todo` | warn |

pre-commit hook 还会传入 `-D warnings`,因此上面每一条警告,包括
`missing_docs` 和 `todo`,在提交时都会变成硬错误。

## 前端 lint

`web/` 下的控制台由 `tsc --noEmit` 做类型检查,由 Biome 2.6 做 lint 和格式化,
配置在 `web/biome.json`(通过 `bun install` 安装的开发依赖)。`just web-check`
——以及经由 `just verify` 的 pre-commit 和 CI——运行
`biome ci --error-on-warnings .`;任何 Biome 警告都是硬失败,对应后端的
`-D warnings`。

配置从 Biome 的 `recommended` 预设起步,把 React 与类型感知 domain 设为 `all`,
把整个无障碍(a11y)规则组提升为 error(test 保持 `recommended`),并打开对应后端
严格策略的规则:未使用的声明、导入和参数;未声明的变量;禁止 `any`;禁止非空断言;
禁止 `var`;禁止遮蔽;禁止 `console`、`debugger` 和 `alert`;严格相等;穷尽 hook
依赖和顶层 hook;唯一元素 ID;泄漏渲染;未指定比较函数的数组排序;`useAwait` 以及
其他选定的 correctness、suspicious、style、complexity 规则。类型感知的 nursery
规则 `noFloatingPromises` 和 `noMisusedPromises` 被显式启用。完整规则表见
`web/biome.json`。

有三个规则是刻意关闭的:

- `performance/noJsxPropsBind`:这里的内联 JSX 处理函数是惯用写法,也没有启用
  React Compiler。
- `style/useComponentExportOnlyModules`:这是开发期刷新偏好,不是正确性问题;
  组件模块也导出辅助函数和类型。
- `security/noSecrets`:仓库的密钥扫描才是权威来源,这条规则会在测试数据上
  误报。

TypeScript 7 以原生二进制发布编译器,不再提供 `typescript-eslint` 依赖的
JavaScript 编译器 API,所以前端改用 Biome 自带的 TypeScript 解析器。格式同样
强制执行:两空格缩进、100 列、双引号、分号、尾随逗号;`just fmt` 同时运行
`cargo fmt` 和 Biome 的 `check --write` 修复。

## 放行

先修代码。放行是最后手段,而且只作用于代码。

- 不要通过修改 `[lints]`、`web/biome.json`、hook 或 CI 来"让错误消失"。
- 放行范围限于单条语句或单个函数,并且必须写一行原因注释。优先使用
  `#[expect(clippy::lint_name)]`:lint 不再触发时它会开始警告,可以避免过期
  的放行。也可以退回 `#[allow(clippy::lint_name)]`。
- 不要使用模块级 `#![allow(...)]` 或 crate 级放松。前端同样先修代码;确实无法
  避免时,在违规行使用范围极窄的
  `// biome-ignore lint/<group>/<rule>: <reason>` 注释。不要为了让错误消失而
  降低 `--error-on-warnings` 或全局关闭规则。
- 只有两种情况可以放行:确实无法避免的用法,或上游误报,例如宏、生成代码
  或依赖审计噪音。`src/styles.css` 里的 reduced-motion `!important` 声明就是
  这类范围极窄、带原因的注释豁免,因为它们必须压过组件动画。

同一套规则适用于其他所有检查门(machete、audit、deny、docs-sync 以及以后
新增的检查)。完整规则见 [AGENTS.md](../AGENTS.md)。
