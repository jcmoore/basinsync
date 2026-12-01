#!/usr/bin/env bash
# Archive finished clean rooms as branches of a separate repository: each
# branch is the rebuild's own history plus one commit adding cleanroom-run/
# (run record, agent output, oracle results, full transcript). Credentials and
# account files under agent/ are never copied. Before pushing, the run record
# and every commit of the rebuild's history are searched for tokens, account
# fields, and your git email addresses; any hit stops that run and those after
# it. Review a new kind of run yourself too: a pattern scan only finds patterns.
#
#   scripts/cleanroom/archive.sh REMOTE NAME...
#   e.g. scripts/cleanroom/archive.sh git@github.com:memoremix-ing/basinsync-cleanrooms.git 261124-claude-r6
set -euo pipefail
[ $# -ge 2 ] || { echo "usage: $0 REMOTE NAME..." >&2; exit 2; }
remote="$1"; shift
root="${CLEANROOM_ROOT:-$HOME/cleanroom}"
stage="$root/.archive"
[ -d "$stage/.git" ] || git init -q -b main "$stage"
git -C "$stage" remote set-url origin "$remote" 2>/dev/null || git -C "$stage" remote add origin "$remote"
export GIT_AUTHOR_NAME="basinsync clean room" GIT_AUTHOR_EMAIL="cleanroom@localhost"
export GIT_COMMITTER_NAME="$GIT_AUTHOR_NAME" GIT_COMMITTER_EMAIL="$GIT_AUTHOR_EMAIL"
patterns="$(mktemp)"; trap 'rm -f "$patterns"' EXIT
printf '%s\n' 'sk-ant-[A-Za-z0-9_-]{10}' 'gh[pousr]_[A-Za-z0-9]{20}' 'github_pat_[A-Za-z0-9_]{20}' \
  'AKIA[A-Z0-9]{16}' '-----BEGIN [A-Z ]*PRIVATE KEY' '"oauthAccount"' '"emailAddress"' > "$patterns"
# Literal values go through a file too, so they never appear in argv.
{ git config --get-all user.email || true; git -C "$(dirname "$0")" log -200 --format='%ae%n%ce' 2>/dev/null || true
  printf '%s\n' "${CLEANROOM_PRIVATE:-}" "${CLAUDE_CODE_OAUTH_TOKEN:-}"; } |
  sort -u | grep -v -e '^$' -e 'noreply@' -e '@localhost$' -e 'users.noreply.github.com' |
  sed 's/[][\\.*^$+?(){}|]/\\&/g' >> "$patterns" || true
for run in "$@"; do
  r="$root/$run"
  wt="$stage.wt-$run"
  rm -rf "$wt"
  git -C "$stage" branch -D "$run" >/dev/null 2>&1 || true
  if [ -d "$r/workspace/.git" ] && git -C "$r/workspace" rev-parse -q --verify cleanroom/rebuild >/dev/null; then
    git -C "$stage" fetch -q --no-tags "$r/workspace" "+cleanroom/rebuild:$run"
    git -C "$stage" worktree add -q "$wt" "$run"
  else
    git -C "$stage" worktree add -q --orphan -b "$run" "$wt"
  fi
  dest="$wt/cleanroom-run"
  mkdir -p "$dest"
  for f in run.json outcome.txt status.json; do [ -f "$r/$f" ] && cp "$r/$f" "$dest/"; done
  for d in logs eval; do [ -d "$r/$d" ] && cp -r "$r/$d" "$dest/"; done
  if [ -d "$r/agent/claude/projects" ]; then
    mkdir -p "$dest/transcript"
    cp -r "$r/agent/claude/projects/." "$dest/transcript/"
  fi
  # AWS's documented example key is not a secret; -a searches binary data too.
  files="$(find "$dest" -type f -print0 | while IFS= read -r -d '' f; do
    sed 's/AKIA[A-Z0-9]*EXAMPLE//g' "$f" | grep -qaE -f "$patterns" && printf '%s\n' "${f#"$wt/"}"; done || true)"
  commits=0
  if git -C "$stage" rev-parse -q --verify "$run^{commit}" >/dev/null; then
    commits="$(git -C "$stage" log "$run" --text -p --format='%an %ae%n%B' | sed 's/AKIA[A-Z0-9]*EXAMPLE//g' | grep -acE -f "$patterns" || true)"
  fi
  if [ -n "$files" ] || [ "${commits:-0}" != 0 ]; then
    echo "$run: possible secret or private address; not archived" >&2
    [ -z "$files" ] || printf '  %s\n' $files >&2
    [ "${commits:-0}" = 0 ] || echo "  $commits matching lines in the rebuild history" >&2
    git -C "$stage" worktree remove --force "$wt"; git -C "$stage" branch -D "$run" >/dev/null 2>&1 || true
    exit 1
  fi
  git -C "$wt" add -f cleanroom-run
  git -C "$wt" commit -q -m "Archive the $run run record, logs, oracle results and transcript"
  git -C "$stage" worktree remove --force "$wt"
  git -C "$stage" push -q --force origin "$run"
  echo "$run: archived to $remote"
done
