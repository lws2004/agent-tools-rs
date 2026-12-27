# 架构决策索引

- [0001 统一 Rust 工作区承载跨 agent shim 与 hook](0001-unified-rust-workspace.md)

- [0002: 发布配置与零 unsafe 边界](0002-release-and-safety.md)
- [0003: 剩余入口的迁移边界与收益评估](0003-remaining-migration-scope.md)
- [0004: post_turn 上下文治理纯 Rust 化](0004-ctx-govern-rust.md)
- [0005: hook lang 从语言两层注入改为思考漂移兜底](0005-hook-lang-drift-guard.md)

- [0007: runtime-choice hook 纯 Rust 化与成本纠偏](0007-hook-runtime-choice-rust.md)
- [0006: fhctx 前端纯 Rust 化](0006-fhctx-rust.md)
- [0008: 迁移收尾——删除原版实现，对拍转为行为回归](0008-migration-closeout.md)
- [0009: 活跃链收缩——合并 hook 进程与去除薄包装](0009-active-chain-slimming.md)
- [0010: find-delete-run 并入 find-to-bfs](0010-merge-find-delete-run.md)
- [0011: 去掉 find-delete-run 独立入口，-delete 归一化并入 find-to-bfs --exec](0011-remove-find-delete-run-entry.md)
- [0012: 入口命令规整——顶层只留分组，合并重复子命令名](0012-entry-consolidation.md)
- [0013: 去掉 egrep / fgrep 入口](0013-drop-egrep-fgrep-entries.md)
- [0014: ovm 热脚本收敛进 atools](0014-ovm-rust.md)
- [0015: ovm 性能收敛](0015-ovm-perf.md)
- [0016: 移除顺手内联 Python 改道与 ctx-route 有界管道误伤](0016-drop-runtime-choice.md)
- [0017: lang-eval 不引入通用语言识别库](0017-lang-eval-no-generic-lang-detect.md)
- [0018: 工程基线与依赖治理门禁](0018-engineering-baseline.md)
- [0019: 代码规模与复杂度门禁](0019-code-size-debt.md)
- [0020: 恢复 egrep / fgrep shim 入口](0020-restore-egrep-fgrep-entries.md)
