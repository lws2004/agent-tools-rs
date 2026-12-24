# 贡献约定

提交前运行 `./scripts/check.sh`，须全绿（fmt / clippy -D warnings / test / release build / 差分对拍）。

新增或修改 shim / hook 时，保持与 Python 原版的行为等价：在 `scripts/diff-*.py` 中补对拍用例。
分层契约与重构边界见 [docs/adr](docs/adr/README.md)。
