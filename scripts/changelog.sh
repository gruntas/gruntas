#!/usr/bin/env bash
# Changelog fragments (DC06). Each PR adds changelog.d/<slug>.<type>.md rather
# than editing CHANGELOG.md, whose top every merge used to touch.
#
#   scripts/changelog.sh check                 every fragment is named <slug>.<type>.md, type known
#   scripts/changelog.sh release-check         check, and no fragment left (release.yml's check job)
#   scripts/changelog.sh assemble VERSION [DATE]
#                                              the fragments become CHANGELOG.md's `## [VERSION] - DATE`
#                                              section, in Keep a Changelog's order, and are deleted
#
# `### Security` is what scripts/dist.sh reads as "a security release", so the
# `security` type is the only way to produce that heading: check refuses an
# entry with a heading line of its own.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
dir=${CHANGELOG_FRAGMENTS:-changelog.d}
log=${CHANGELOG_FILE:-CHANGELOG.md}

# type:heading; the order is the order a section lists them in.
types=("added:Added" "changed:Changed" "deprecated:Deprecated" "removed:Removed" "fixed:Fixed" "security:Security" "breaking-change:Breaking change")

fragments() {
  # Everything but the README, so a dotfile, a symlink or a directory is
  # listed too and check refuses it rather than leaving it unseen.
  find "$dir" -mindepth 1 -maxdepth 1 ! -name README.md | LC_ALL=C sort
}

# Names go through %q, so a newline or "::" in one cannot forge a workflow command.
check() {
  local bad=0 f n q t e known
  while IFS= read -r f; do
    [ -n "$f" ] || continue
    n=${f##*/}
    printf -v q '%q' "$n"
    if [ ! -f "$f" ] || [ -L "$f" ]; then
      echo "::error::$q is not a regular file" >&2
      bad=1
    elif [[ ! "$n" =~ ^[a-z0-9][a-z0-9-]*\.([a-z-]+)\.md$ ]]; then
      echo "::error::$q is not <slug>.<type>.md (slug: lowercase letters, digits, dashes)" >&2
      bad=1
    else
      t=${BASH_REMATCH[1]}
      known=0
      for e in "${types[@]}"; do [ "${e%%:*}" = "$t" ] && known=1; done
      if [ $known = 0 ]; then
        echo "::error::unknown changelog type '$t' in $q; want one of: $(printf '%s ' "${types[@]%%:*}")" >&2
        bad=1
      elif ! grep -q '[^[:space:]]' "$f"; then
        echo "::error::$q is empty" >&2
        bad=1
      elif grep -q '^[[:space:]]*#' "$f"; then
        # A heading here could forge `### Security`, which dist.sh signs as the
        # security marker, or open a fake version section.
        echo "::error::$q has a line starting with #; headings come from the type, not the entry" >&2
        bad=1
      fi
    fi
  done < <(fragments)
  return $bad
}

release_check() {
  check
  if [ -n "$(fragments)" ]; then
    echo "::error::changelog fragments left after assembly; run scripts/changelog.sh assemble: $(fragments | tr '\n' ' ' | sed 's/::/: :/g')" >&2
    return 1
  fi
}

assemble() {
  local version=${1:?usage: changelog.sh assemble VERSION [DATE]} date=${2:-$(date -u +%F)}
  [[ "$version" =~ ^[0-9]{4}\.([1-9]|1[0-2])\.(0|[1-9][0-9]*)$ ]] || { echo "not a release version: $version" >&2; exit 1; }
  check
  [ -n "$(fragments)" ] || { echo "no changelog fragments to assemble" >&2; exit 1; }
  if grep -q "^## \[$version\]" "$log"; then echo "$log already has a section for $version" >&2; exit 1; fi
  # A hand-written Unreleased body would be duplicated or lost; entries are fragments now.
  if awk '/^## \[Unreleased\]/{u=1;next} u&&/^## \[/{exit} u&&/[^[:space:]]/{f=1} END{exit !f}' "$log"; then
    echo "$log's Unreleased section has entries; move them to fragments in $dir first" >&2
    exit 1
  fi

  local sect tmp e t h f files
  sect=$(mktemp) tmp=$(mktemp)
  printf '## [%s] - %s\n' "$version" "$date" > "$sect"
  for e in "${types[@]}"; do
    t=${e%%:*} h=${e#*:}
    files=()
    while IFS= read -r f; do [ -n "$f" ] && files+=("$f"); done < <(fragments | grep -E "\\.$t\\.md\$" || true)
    [ ${#files[@]} -gt 0 ] || continue
    printf '\n### %s\n' "$h" >> "$sect"
    for f in "${files[@]}"; do
      printf '\n' >> "$sect"
      # the entry as written, without trailing blank lines
      awk '{ l[NR] = $0 } END { n = NR; while (n > 0 && l[n] !~ /[^[:space:]]/) n--; for (i = 1; i <= n; i++) print l[i] }' "$f" >> "$sect"
    done
  done
  # Under [Unreleased], above the previous release.
  awk -v sect="$sect" '
    /^## \[Unreleased\]/ { print; u = 1; next }
    u && /^## \[/ { while ((getline l < sect) > 0) print l; print ""; u = 0 }
    { print }
    END { if (u) { while ((getline l < sect) > 0) print l } }
  ' "$log" > "$tmp"
  grep -q "^## \\[$version\\]" "$tmp" || { echo "no [Unreleased] section in $log" >&2; rm -f "$sect" "$tmp"; exit 1; }
  cat "$tmp" > "$log"
  rm -f "$sect" "$tmp"
  while IFS= read -r f; do rm -f "$f"; done < <(fragments)
}

case "${1:-}" in
  check) check ;;
  release-check) release_check ;;
  assemble) shift; assemble "$@" ;;
  *) sed -n '2,12p' "$0" >&2; exit 2 ;;
esac
