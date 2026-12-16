#!/usr/bin/env bash
# DC06: scripts/changelog.sh against a scratch changelog and fragment
# directory. Each case names what it proves.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
sh=$PWD/scripts/changelog.sh
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }

fresh() { # a scratch repo layout: CHANGELOG.md with an empty Unreleased, an empty changelog.d
  rm -rf "$work/t"; mkdir -p "$work/t/changelog.d"
  printf '# Changelog\n\n## [Unreleased]\n\n## [2026.12.1] - 2026-12-01\n\n### Security\n\n- an older release'"'"'s\n' > "$work/t/CHANGELOG.md"
  export CHANGELOG_FRAGMENTS=$work/t/changelog.d CHANGELOG_FILE=$work/t/CHANGELOG.md
}
frag() { printf '%s\n' "$2" > "$CHANGELOG_FRAGMENTS/$1"; }

# assembly writes today's format, in Keep a Changelog's order, and deletes the fragments
fresh
frag b-fix.fixed.md '- **Fixed b.** Detail.'
frag a-new.added.md '- **Added a.** Detail
  over two lines.'
"$sh" assemble 2026.12.2 2026-12-02
want=$'## [Unreleased]\n\n## [2026.12.2] - 2026-12-02\n\n### Added\n\n- **Added a.** Detail\n  over two lines.\n\n### Fixed\n\n- **Fixed b.** Detail.\n\n## [2026.12.1] - 2026-12-01'
[ "$(sed -n '3,16p' "$CHANGELOG_FILE")" = "$want" ] || { cat "$CHANGELOG_FILE"; fail "section format"; }
[ -z "$(ls "$CHANGELOG_FRAGMENTS")" ] || fail "fragments not deleted"
"$sh" release-check || fail "release-check after assembly"

# the release notes step reads the assembled section unchanged, and no security marker without one
notes=$(awk -v v=2026.12.2 '$0 ~ "^## \\[" v "\\]" {f=1;next} f&&/^## \[/{exit} f{print}' "$CHANGELOG_FILE")
grep -q '^### Added' <<<"$notes" || fail "notes missing section"
grep -q '^### Security' <<<"$notes" && fail "unexpected security heading"

# a security fragment makes the ### Security heading dist.sh keys on
fresh
frag hole.security.md '- **Closed a hole.** Detail.'
"$sh" assemble 2026.12.2 2026-12-02
sed -n '/^## \[2026.12.2\]/,/^## \[2026.12.1\]/p' "$CHANGELOG_FILE" | grep -qx '### Security' || fail "no Security heading"
grep -qx '### Breaking change' "$CHANGELOG_FILE" && fail "stray breaking heading"
fresh; frag x.breaking-change.md '- **Gone.** Detail.'
"$sh" assemble 2026.12.2 2026-12-02
grep -qx '### Breaking change' "$CHANGELOG_FILE" || fail "no Breaking change heading"

# an unknown type, a bad name or an empty fragment fails check
fresh; frag x.bogus.md '- **x.**'
if "$sh" check 2>/dev/null; then fail "unknown type passed"; fi
fresh; frag Bad_Name.fixed.md '- **x.**'
if "$sh" check 2>/dev/null; then fail "bad slug passed"; fi
fresh; frag x.md '- **x.**'
if "$sh" check 2>/dev/null; then fail "missing type passed"; fi

# a heading inside an entry cannot forge the security marker or a version section
fresh; frag x.fixed.md $'- **x.**\n\n### Security\n\n- smuggled'
if "$sh" check 2>/dev/null; then fail "heading in an entry passed"; fi
fresh; frag x.fixed.md $'- **x.**\n## [9.9.9] - fake'
if "$sh" check 2>/dev/null; then fail "version heading in an entry passed"; fi

# a hidden fragment or a symlink is seen by release-check, not skipped
fresh; frag .x.fixed.md '- **x.**'
if "$sh" release-check 2>/dev/null; then fail "dotfile fragment passed"; fi
fresh; ln -s /etc/hostname "$CHANGELOG_FRAGMENTS/x.fixed.md"
if "$sh" release-check 2>/dev/null; then fail "symlink fragment passed"; fi

# Unreleased as the only section still gets the release, and nothing is lost
fresh; printf '# Changelog\n\n## [Unreleased]\n' > "$CHANGELOG_FILE"; frag x.fixed.md '- **x.**'
"$sh" assemble 2026.12.2 2026-12-02
grep -q '^## \[2026.12.2\]' "$CHANGELOG_FILE" || fail "section lost when Unreleased is last"

# a fragment left over fails the release check, and a valid one passes check
fresh; frag x.fixed.md '- **x.**'
"$sh" check || fail "valid fragment failed check"
if "$sh" release-check 2>/dev/null; then fail "leftover fragment passed release-check"; fi

# an Unreleased section with hand-written entries is refused, not mangled
fresh; frag x.fixed.md '- **x.**'
# awk, not sed -i: BSD sed (macOS, where `make signoff` usually runs) reads -i's next word as a backup suffix.
awk '{ print } /^## \[Unreleased\]$/ { print "\n### Fixed\n\n- by hand" }' "$CHANGELOG_FILE" > "$CHANGELOG_FILE.tmp" && mv "$CHANGELOG_FILE.tmp" "$CHANGELOG_FILE"
if "$sh" assemble 2026.12.2 2026-12-02 2>/dev/null; then fail "hand-written Unreleased accepted"; fi
echo "changelog_test: ok"
