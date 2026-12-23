//! The package label (projects spec D16, R-PRJ-15): in a monorepo, the
//! workspace member a session's directory is in — a pnpm, npm/yarn (and so
//! turbo), nx, Cargo or `go.work` member — named by its directory. Shown on
//! status lines and lists, never stored as identity: a monorepo is one
//! project whatever its members. Read from files only, walking up from the
//! directory to its repository's top.

use std::path::{Path, PathBuf};

/// The longest label, in bytes.
pub const MAX_LABEL: usize = 64;

/// The label of the workspace member `dir` is in: the member directory's
/// name (`packages/web` → `web`). None outside any workspace, at a
/// workspace's own root, or outside a repository.
pub fn label(dir: &Path) -> Option<String> {
    let mut at = Some(dir);
    while let Some(root) = at {
        if let Ok(rel) = dir.strip_prefix(root) {
            let rel: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            if let Some(found) = member(root, &rel) {
                return Some(found).filter(|l| {
                    !l.is_empty() && l.len() <= MAX_LABEL && !l.chars().any(char::is_control)
                });
            }
        }
        // A repository's top is as far as a workspace root can be.
        if root.join(".git").exists() {
            return None;
        }
        at = root.parent();
    }
    None
}

/// When `root` is a workspace root: the name of the member `rel` (the path
/// under it, as segments) is in. None when it isn't a root, or `rel` is in
/// no member of it.
fn member(root: &Path, rel: &[String]) -> Option<String> {
    let globs = globs(root);
    if globs.is_empty() {
        // nx alone: the nearest directory under the root with a project.
        if root.join("nx.json").is_file() {
            let rel = &rel[..rel
                .iter()
                .position(|s| s == "node_modules")
                .unwrap_or(rel.len())];
            return (1..=rel.len())
                .rev()
                .map(|n| &rel[..n])
                .find(|m| has_project(&root.join(m.iter().collect::<PathBuf>())))
                .and_then(|m| m.last().cloned());
        }
        return None;
    }
    // Never a dependency's directory.
    let rel = &rel[..rel
        .iter()
        .position(|s| s == "node_modules")
        .unwrap_or(rel.len())];
    let (out, keep): (Vec<&String>, Vec<&String>) = globs
        .iter()
        .take(MOST_GLOBS)
        .partition(|g| g.starts_with('!'));
    let n = keep.iter().filter_map(|g| depth(root, g, rel)).max()?;
    if out
        .iter()
        .any(|g| depth(root, &g[1..], rel).is_some_and(|m| m >= n))
    {
        return None;
    }
    rel[..n].last().cloned()
}

/// How deep the member the glob `g` names is that `rel` is in: the whole
/// glob matching its first segments. A `**` glob matches at any depth, so
/// its member is the deepest of those holding a package's manifest, else
/// the shallowest. None for a glob past the bounds.
fn depth(root: &Path, g: &str, rel: &[String]) -> Option<usize> {
    let mut g = segments(g);
    g.dedup_by(|a, b| a == "**" && b == "**");
    if g.len() > MOST_SEGMENTS || g.iter().filter(|s| *s == "**").count() > MOST_ANY {
        return None;
    }
    if !g.iter().any(|s| s == "**") {
        return matches(&g, rel);
    }
    let whole: Vec<usize> = (1..=rel.len())
        .filter(|n| matches(&g, &rel[..*n]) == Some(*n))
        .collect();
    let manifest = |n: &usize| {
        ["package.json", "Cargo.toml", "go.mod", "project.json"]
            .iter()
            .any(|m| {
                root.join(rel[..*n].iter().collect::<PathBuf>())
                    .join(m)
                    .is_file()
            })
    };
    whole
        .iter()
        .rev()
        .find(|n| manifest(n))
        .or(whole.first())
        .copied()
}

fn has_project(dir: &Path) -> bool {
    dir.join("project.json").is_file() || dir.join("package.json").is_file()
}

/// The member globs a workspace root at `root` names, in every format it
/// has: `pnpm-workspace.yaml`, `package.json`'s `workspaces`, a Cargo
/// `[workspace]`'s `members` and `exclude` (as `!`), `go.work`'s `use`.
fn globs(root: &Path) -> Vec<String> {
    let read = |name: &str| bounded(&root.join(name));
    let mut v = Vec::new();
    if let Some(y) = read("pnpm-workspace.yaml") {
        v.extend(pnpm(&y));
    }
    if let Some(j) =
        read("package.json").and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok())
    {
        let w = j.get("workspaces");
        let list = w
            .and_then(|w| w.as_array())
            .or_else(|| w.and_then(|w| w.get("packages")).and_then(|p| p.as_array()));
        v.extend(
            list.into_iter()
                .flatten()
                .filter_map(|g| g.as_str())
                .map(str::to_string),
        );
    }
    if let Some(t) = read("Cargo.toml") {
        v.extend(cargo(&t));
    }
    if let Some(g) = read("go.work") {
        v.extend(go_work(&g));
    }
    v
}

/// The most bytes of a workspace file read, the most globs taken from a
/// root, and the most segments and `**` one glob has: a repository's files
/// are anyone's, so reading them is bounded.
const MOST_BYTES: u64 = 1 << 20;
const MOST_GLOBS: usize = 256;
const MOST_SEGMENTS: usize = 16;
const MOST_ANY: usize = 2;

/// The file at `path` as text: a regular file (never a link to a device or
/// a pipe), at most `MOST_BYTES`.
fn bounded(path: &Path) -> Option<String> {
    use std::io::Read as _;
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MOST_BYTES {
        return None;
    }
    let mut s = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(MOST_BYTES)
        .read_to_string(&mut s)
        .ok()?;
    Some(s)
}

/// `packages:`' items in a `pnpm-workspace.yaml`.
fn pnpm(yaml: &str) -> Vec<String> {
    let mut v = Vec::new();
    let mut inside = false;
    for line in yaml.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if !line.starts_with([' ', '\t', '-']) {
            inside = t.starts_with("packages:");
            continue;
        }
        if inside && let Some(item) = t.strip_prefix('-') {
            v.push(unquote(item.split(" #").next().unwrap_or(item)));
        }
    }
    v
}

/// A Cargo `[workspace]`'s `members`, and its `exclude` as `!` globs.
fn cargo(toml: &str) -> Vec<String> {
    let mut v = Vec::new();
    let mut section = String::new();
    let mut key: Option<&str> = None;
    for line in toml.lines() {
        let t = line.split('#').next().unwrap_or("").trim();
        if key.is_none() && t.starts_with('[') {
            section = t.to_string();
            continue;
        }
        if section != "[workspace]" {
            continue;
        }
        let rest = match key {
            Some(_) => t,
            None => match t.split_once('=') {
                Some((k, r)) if matches!(k.trim(), "members" | "exclude") => {
                    key = Some(if k.trim() == "members" { "" } else { "!" });
                    r.trim().trim_start_matches('[')
                }
                _ => continue,
            },
        };
        let (items, end) = match rest.split_once(']') {
            Some((items, _)) => (items, true),
            None => (rest, false),
        };
        let bang = key.unwrap_or("");
        v.extend(
            items
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| format!("{bang}{}", unquote(s))),
        );
        if end {
            key = None;
        }
    }
    v
}

/// `go.work`'s `use` directories, one directive or a block.
fn go_work(text: &str) -> Vec<String> {
    let mut v = Vec::new();
    let mut block = false;
    for line in text.lines() {
        let t = line.split("//").next().unwrap_or("").trim();
        if block {
            if t == ")" {
                block = false;
            } else if !t.is_empty() {
                v.push(unquote(t));
            }
        } else if let Some(rest) = t.strip_prefix("use") {
            let rest = rest.trim();
            if rest == "(" {
                block = true;
            } else if !rest.is_empty() {
                v.push(unquote(rest));
            }
        }
    }
    v
}

fn unquote(s: &str) -> String {
    s.trim().trim_matches(['"', '\'']).trim().to_string()
}

/// A glob's segments, `./` and trailing slashes gone.
fn segments(glob: &str) -> Vec<String> {
    glob.trim()
        .trim_start_matches("./")
        .trim_end_matches('/')
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .map(str::to_string)
        .collect()
}

/// How many of `rel`'s first segments the glob `g` matches whole (its
/// member's depth), if it does: `*` within a segment, `**` across any.
fn matches(g: &[String], rel: &[String]) -> Option<usize> {
    match g.split_first() {
        None => Some(0),
        Some((first, rest)) if first == "**" => (0..=rel.len())
            .rev()
            .find_map(|skip| matches(rest, &rel[skip..]).map(|n| n + skip))
            .filter(|n| *n > 0),
        Some((first, rest)) => {
            let (head, tail) = rel.split_first()?;
            if !segment(first, head) {
                return None;
            }
            matches(rest, tail).map(|n| n + 1)
        }
    }
}

/// Whether `name` matches the segment pattern `p`, `*` any run of
/// characters.
fn segment(p: &str, name: &str) -> bool {
    let parts: Vec<&str> = p.split('*').collect();
    if parts.len() == 1 {
        return p == name;
    }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !name.starts_with(first)
        || !name[first.len()..].ends_with(last)
        || name.len() < first.len() + last.len()
    {
        return false;
    }
    let mut rest = &name[first.len()..name.len() - last.len()];
    for mid in &parts[1..parts.len() - 1] {
        match rest.find(mid) {
            Some(i) => rest = &rest[i + mid.len()..],
            None => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory of its own under the temp dir, removed when dropped.
    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Temp {
            static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let p = std::env::temp_dir().join(format!(
                "gruntas-package-{}-{}",
                std::process::id(),
                N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Temp(p)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn tree(files: &[(&str, &str)]) -> Temp {
        let t = Temp::new();
        std::fs::create_dir_all(t.path().join(".git")).unwrap();
        for (path, body) in files {
            let p = t.path().join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        t
    }

    #[test]
    fn each_workspace_kind_names_its_member() {
        let t = tree(&[
            (
                "pnpm-workspace.yaml",
                "packages:\n  - 'packages/*'\n  - \"apps/**\"\n  - '!packages/skip'\nonlyBuiltDependencies:\n  - esbuild\n",
            ),
            ("packages/web/src/x.ts", ""),
            ("packages/skip/a", ""),
            ("apps/admin/site/a", ""),
            ("apps/admin/package.json", "{}"),
            ("apps/tools/cli/src/a", ""),
        ]);
        assert_eq!(
            label(&t.path().join("packages/web/src")).as_deref(),
            Some("web")
        );
        assert_eq!(
            label(&t.path().join("packages/web")).as_deref(),
            Some("web")
        );
        assert_eq!(
            label(&t.path().join("apps/admin/site")).as_deref(),
            Some("admin"),
            "under **, the member is the one with a manifest"
        );
        assert_eq!(
            label(&t.path().join("apps/tools/cli/src")).as_deref(),
            Some("tools"),
            "else the shallowest"
        );
        assert_eq!(
            label(&t.path().join("packages/web/node_modules/dep")).as_deref(),
            Some("web"),
            "a dependency's directory is its dependent's"
        );
        assert_eq!(label(&t.path().join("packages/skip")), None, "excluded");
        assert_eq!(label(t.path()), None, "the root is no member");
        assert_eq!(label(&t.path().join("packages")), None);

        let t = tree(&[
            (
                "package.json",
                r#"{"workspaces": {"packages": ["services/*"]}}"#,
            ),
            ("turbo.json", "{}"),
            ("services/api/src/a", ""),
        ]);
        assert_eq!(
            label(&t.path().join("services/api/src")).as_deref(),
            Some("api")
        );

        let t = tree(&[
            (
                "Cargo.toml",
                "[package]\nname = \"x\"\n\n[workspace]\nmembers = [\n  \"crates/*\", # all\n  \"tools/gen\",\n]\nexclude = [\"crates/old\"]\n",
            ),
            ("crates/core/src/a.rs", ""),
            ("crates/old/a", ""),
            ("tools/gen/a", ""),
        ]);
        assert_eq!(
            label(&t.path().join("crates/core/src")).as_deref(),
            Some("core")
        );
        assert_eq!(label(&t.path().join("tools/gen")).as_deref(), Some("gen"));
        assert_eq!(label(&t.path().join("crates/old")), None);

        let t = tree(&[
            (
                "go.work",
                "go 1.22\n\nuse (\n\t./cmd/server // the API\n\t./lib\n)\nuse ./extra\n",
            ),
            ("cmd/server/a.go", ""),
            ("lib/x/a.go", ""),
            ("extra/a", ""),
        ]);
        assert_eq!(
            label(&t.path().join("cmd/server")).as_deref(),
            Some("server")
        );
        assert_eq!(label(&t.path().join("lib/x")).as_deref(), Some("lib"));
        assert_eq!(label(&t.path().join("extra")).as_deref(), Some("extra"));

        let t = tree(&[
            ("nx.json", "{}"),
            ("libs/ui/project.json", "{}"),
            ("libs/ui/src/a", ""),
        ]);
        assert_eq!(label(&t.path().join("libs/ui/src")).as_deref(), Some("ui"));
    }

    #[test]
    fn no_workspace_no_label_and_the_walk_stops_at_the_repo() {
        let outer = Temp::new();
        std::fs::write(
            outer.path().join("pnpm-workspace.yaml"),
            "packages:\n  - '*'\n",
        )
        .unwrap();
        let repo = outer.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("src")).unwrap();
        assert_eq!(
            label(&repo.join("src")),
            None,
            "a workspace above the repository is not its"
        );
    }
}
