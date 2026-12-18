// Builds the key origin's site into dist/: every page's script and the
// SharedWorker (`/worker.js`, an ES module carrying the WebAssembly module
// it runs, src/worker/module.ts), with the pages' HTML and CSS beside them:
// /frame (the key frame), /confirm (the confirmation popup), /unlock, /pair (the pairing page),
// /inbox (the desktop inbox), /add (adding a machine by link), /restore (a
// browser restored from the person's passkey) and /tg/ (the Telegram Mini App, with its dedicated worker `/tg-worker.js`
// and its fonts under /fonts/). The
// module and its glue come from `make wasm-pkg` (target/wasm-pkg, or
// GRUNTAS_WASM_PKG). `--test` also builds the browser tests' harness into
// dist-test/, which never ships.
//
// No minifying and no source maps: the release hashes these files, and a
// reader can check them against this repository.

import * as esbuild from "esbuild";
import { cpSync, existsSync, mkdirSync, readdirSync, rmSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pkg = resolve(here, process.env.GRUNTAS_WASM_PKG ?? "../../target/wasm-pkg");
for (const f of ["gruntas_wasm.js", "gruntas_wasm_bg.wasm"]) {
  if (!existsSync(join(pkg, f))) {
    console.error(`${join(pkg, f)} is missing: run \`make wasm-pkg\` at the repository's root first`);
    process.exit(1);
  }
}

/** The site's scripts: one entry each, served at the site's root by name. */
const entries = { worker: "src/worker/worker.ts", frame: "src/frame/main.ts", confirm: "src/popup/main.ts", unlock: "src/unlock/main.ts", pair: "src/pair/main.ts", inbox: "src/inbox/main.ts", add: "src/add/main.ts", restore: "src/restore/main.ts", tg: "src/tg/main.ts", "tg-worker": "src/tg/worker.ts" };

const common = {
  bundle: true,
  format: "esm",
  target: "es2022",
  platform: "browser",
  charset: "utf8",
  legalComments: "none",
  logLevel: "warning",
  alias: { "gruntas-wasm": join(pkg, "gruntas_wasm.js"), "gruntas-wasm-bytes": join(pkg, "gruntas_wasm_bg.wasm") },
  loader: { ".wasm": "binary" },
  tsconfig: join(here, "tsconfig.json"),
};

function pages(from, to) {
  for (const dir of readdirSync(from, { recursive: true, withFileTypes: true })) {
    if (!dir.isFile() || !/\.(html|css|woff2)$/.test(dir.name)) continue;
    // The Mini App is a directory's page, /tg/, which Pages serves from tg/index.html.
    // Its fonts (Inter, Paper Mono, the chat-first spec's design) are served from /fonts/.
    const out = dir.name === "tg.html" ? join(to, "tg", "index.html") : dir.name.endsWith(".woff2") ? join(to, "fonts", dir.name) : join(to, basename(dir.name));
    mkdirSync(dirname(out), { recursive: true });
    cpSync(join(dir.parentPath, dir.name), out);
  }
}

const dist = join(here, "dist");
rmSync(dist, { recursive: true, force: true });
mkdirSync(dist);
await esbuild.build({ ...common, entryPoints: entries, outdir: dist });
pages(join(here, "src"), dist);

if (process.argv.includes("--test")) {
  const out = join(here, "dist-test");
  rmSync(out, { recursive: true, force: true });
  mkdirSync(out);
  await esbuild.build({ ...common, entryPoints: { harness: "test/harness.ts" }, outdir: out });
  pages(join(here, "test"), out);
}
