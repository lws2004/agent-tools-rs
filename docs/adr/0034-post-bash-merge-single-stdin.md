# 0034: post-bash 合并入口共用一次 stdin 读取

状态: Accepted
日期: 2026-12-28

## 背景

`atools hook post-bash` 合并入口先把 stdin 读入并调 `fh_hook_lang::handle_event`，随后调用
`fh_hook_ctx_route::observe::run`；后者再次 `read_to_string(stdin)` 已到 EOF，事件解析失败直接返回 0，
导致 post_bash 观测台账在配置入口下从未写入。回归只覆盖单入口 `atools hook output-ledger`，未覆盖合并入口。

## 决策

- `observe` 拆出 `handle_event(&Value)` 与 `run_event(args, &Value)`：单入口 `run` 读 stdin 后调 `handle_event`，
  合并入口读一次 stdin 后把同一事件传给 lang 与 `observe::run_event`。
- `scripts/diff-hooks.py` 增加合并入口 `hook post-bash` 用例：断言台账文件写入 `exact:` 条目。

## 后果

- post_bash 观测台账在配置入口（合并入口）下生效，pre_bash 放宽判定的数据来源恢复；单入口行为不变。
- 合并入口的多个处理段必须共享一次事件解析，不得各自读 stdin。
