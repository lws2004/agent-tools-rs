#!/usr/bin/env bash
# 按 conventional commits 计算工作区下一版本（release-plz update），供单独版本提交使用。
set -euo pipefail
cd "$(dirname "$0")/.."

workspace_version() {
  awk '
    /^\[workspace\.package\]/ { in_ws = 1; next }
    in_ws && /^\[/ { exit }
    in_ws && /^version = "/ { gsub(/^version = "|"$/, ""); print; exit }
  ' "$1"
}

base_ver="$(workspace_version Cargo.toml)"
if [ -z "$(git tag -l 'atools-v*')" ]; then
  base_commit="$(git --no-pager log --format=%H --grep="^chore(release): $base_ver$" -1)"
  if [ -z "$base_commit" ]; then
    echo "release: 找不到版本基线提交 chore(release): $base_ver，中止" >&2
    exit 1
  fi
  echo "release: 未发现 atools-v* 基线 tag，在 $base_commit 创建 atools-v$base_ver 后由 release-plz 计算下一版本" >&2
  git tag "atools-v$base_ver" "$base_commit"
fi
tag_commit="$(git rev-list -n 1 "atools-v$base_ver")"

# release-plz 的 git_only 模式到基线 tag 的 worktree 里读包元数据；基线之后新增的
# workspace 成员在该提交里不存在，update 会直接报找不到包。这种场景按 release-plz.toml
# 的同一提交规则（release_commits、feat 升 minor、0.x 破坏性升 minor）自算下一版本。
new_members=0
for dir in $(awk '
  /^members = \[/ { in_m = 1 }
  in_m && /\]/ { in_m = 0 }
  in_m { gsub(/[",\[\]]/, " "); for (i = 1; i <= NF; i++) print $i }
' Cargo.toml); do
  git cat-file -e "$tag_commit:$dir/Cargo.toml" 2>/dev/null || new_members=1
done

if [ "$new_members" -eq 1 ]; then
  level="$(git --no-pager log --format=%s "$tag_commit..HEAD" \
    | grep -E '^(feat|fix|perf|refactor|build)(\(.+\))?(!)?: ' \
    | awk '
        /^[a-z]+(\([^)]*\))?!:/ { print "major"; next }
        /^feat(\([^)]*\))?:/ { print "minor"; next }
        { print "patch" }
      ' \
    | awk '
        /^major$/ { lvl = "major" }
        /^minor$/ && lvl != "major" { lvl = "minor" }
        /^patch$/ && lvl == "" { lvl = "patch" }
        END { print lvl }
      ')"
  if [ -z "$level" ] || git diff --quiet "$tag_commit" -- crates ':!*.md' ':!*/doc.rs'; then
    echo "release: 无触发升版的 crates 改动，工作区版本保持 $base_ver" >&2
    exit 0
  fi
  IFS=. read -r major minor patch <<<"$base_ver"
  if [ "$major" -eq 0 ] && [ "$level" = "major" ]; then
    level="minor"
  fi
  case "$level" in
    major) major=$((major + 1)); minor=0; patch=0 ;;
    minor) minor=$((minor + 1)); patch=0 ;;
    patch) patch=$((patch + 1)) ;;
  esac
  new_ver="$major.$minor.$patch"
  awk -v v="$new_ver" '
    /^\[workspace\.package\]/ { in_ws = 1; print; next }
    in_ws && /^\[/ { in_ws = 0 }
    in_ws && /^version = "/ { print "version = \"" v "\""; next }
    { print }
  ' Cargo.toml > Cargo.toml.release-tmp
  mv Cargo.toml.release-tmp Cargo.toml
  cargo update --workspace --offline >/dev/null
  echo "release: 基线之后新增 workspace 成员，release-plz 无法比较；按提交自算工作区版本为 $new_ver（请检查 Cargo.toml / Cargo.lock 后单独提交 chore(release): $new_ver 与 tag atools-v$new_ver）"
  exit 0
fi

release-plz update --allow-dirty
new_ver="$(workspace_version Cargo.toml)"
echo "release: 工作区版本现为 $new_ver（请检查 Cargo.toml / Cargo.lock 后单独提交 chore(release): $new_ver 与 tag atools-v$new_ver）"
