#!/usr/bin/env node
// Lay out the release's plugin bundles (auto-upgrade's R-AUP-16, D11): the
// Claude Code plugin, the Codex plugin and the pi package, each at the
// release's version, in one directory per harness. scripts/dist.sh archives
// the directory as gruntas-plugins_<version>.tar.gz, which checksums.txt
// covers, so a release build takes its plugins from its own signed release
// and never from the GitHub marketplace's main or npm.
//
//   node scripts/plugin_bundle.mjs VERSION OUT
//
// OUT/claude-code and OUT/codex are marketplace roots, as the repository is
// for the GitHub marketplace: marketplace `gruntas`, offering plugin
// `gruntas` from `./`. Claude Code reads .claude-plugin/, Codex reads
// .codex-plugin/, and both read the same hooks/ and skills/. OUT/pi is the
// pi package as npm/build.mjs stages @gruntas/pi. The names are the ones
// `PluginBundles::named` gives (crates/gruntas-api/src/autoupgrade/release.rs).
//
// Node's standard library only, as npm/build.mjs.

import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

function die(message) {
  process.stderr.write("plugin_bundle.mjs: " + message + "\n");
  process.exit(1);
}

const [version, out] = process.argv.slice(2);
if (!version || !out) die("usage: node scripts/plugin_bundle.mjs VERSION OUT");

// What the GitHub marketplace served of the repository, less what only its
// tests need. The licences go in every bundle, as the licences of gruntas
// and of the code it carries ask of a copy.
const PLUGIN = [
  ".claude-plugin/marketplace.json",
  ".claude-plugin/plugin.json",
  ".codex-plugin/plugin.json",
  "hooks/hooks.json",
  "hooks/codex.json",
  "hooks/usage.ts",
  "commands",
  "skills",
];
const LICENCES = ["LICENSE-MIT", "LICENSE-APACHE", "THIRD-PARTY-NOTICES"];
// The manifests that carry a version: Codex caches a plugin by it, and
// Claude Code offers no update until it moves.
const VERSIONED = [".claude-plugin/plugin.json", ".codex-plugin/plugin.json"];

function copy(from, to) {
  if (!fs.existsSync(from)) die(path.relative(repo, from) + " is not there");
  fs.mkdirSync(path.dirname(to), { recursive: true });
  fs.cpSync(from, to, { recursive: true });
}

function stamp(file, edit) {
  const manifest = JSON.parse(fs.readFileSync(file, "utf8"));
  edit(manifest);
  fs.writeFileSync(file, JSON.stringify(manifest, null, 2) + "\n");
}

fs.rmSync(out, { recursive: true, force: true });

for (const harness of ["claude-code", "codex"]) {
  const dir = path.join(out, harness);
  for (const file of [...PLUGIN, ...LICENCES]) copy(path.join(repo, file), path.join(dir, file));
  for (const file of VERSIONED) stamp(path.join(dir, file), (m) => (m.version = version));
}

// @gruntas/pi, as npm/build.mjs stages it: what its manifest ships, at the
// release's version, without the devDependencies the extension is built
// with.
{
  const from = path.join(repo, "npm/pi");
  const dir = path.join(out, "pi");
  const manifest = JSON.parse(fs.readFileSync(path.join(from, "package.json"), "utf8"));
  for (const file of ["package.json", "README.md", ...manifest.files]) copy(path.join(from, file), path.join(dir, file));
  for (const file of LICENCES) copy(path.join(repo, file), path.join(dir, file));
  stamp(path.join(dir, "package.json"), (m) => {
    m.version = version;
    delete m.devDependencies;
    m.files = [...m.files, ...LICENCES.filter((f) => !m.files.includes(f))];
  });
}

process.stdout.write("plugin_bundle.mjs: " + out + " (claude-code, codex, pi at " + version + ")\n");
