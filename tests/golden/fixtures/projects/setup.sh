# The projects views' fixture (PJ04): work/ is a repository with no remote
# (a local project, its id fixed), and this machine's daemon keeps lists for
# it and for two projects with origins. Needs XDG_RUNTIME_DIR set first: the
# daemon's directory is under it, named by the gruntas home's hash.
sum() { if command -v sha256sum >/dev/null; then sha256sum; else shasum -a 256; fi; }
d="$XDG_RUNTIME_DIR/gruntas/$(printf %s "$HOME/.gruntas" | sum | cut -c1-12)"
mkdir -p "$d"
cp "$FIXTURE/lists.json" "$d/lists.json"
