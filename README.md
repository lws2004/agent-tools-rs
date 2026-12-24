# agent-tools-rs

跨 agent 共享的 Rust shim 与 hook 统一工作区，单一二进制入口 `atools`。

## 用法

```
atools shim find-to-bfs|grep-to-ugrep|find-delete-run|find|grep|egrep|fgrep [args...]
atools link-agent-skills [args...]
atools hook lang|skill-autolink|output-ledger|ctx-route|parallel-patch [args...]
atools -h | --version
```

以 `find` / `grep` / `egrep` / `fgrep` / `find-delete-run` 命名调用（argv0）等价于对应 shim 子命令。

## 开发

```
./scripts/check.sh        # fmt / clippy / test / release build / 差分对拍
python3 scripts/diff-*.py # 与 Python 原版逐条对拍
```

## 架构决策

见 [docs/adr](docs/adr/README.md)。
