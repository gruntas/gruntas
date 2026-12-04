// Builds the ring relay into dist/: worker.js (src/relay.ts with its types
// erased by node itself, every other character where it was, so a reader can
// lay it over the source) and the wrangler.toml it deploys with. No
// dependencies and no bundler: the relay is one module and imports nothing.

import { stripTypeScriptTypes } from "node:module";
import { copyFileSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const dist = join(here, "dist");
rmSync(dist, { recursive: true, force: true });
mkdirSync(dist);
writeFileSync(join(dist, "worker.js"), stripTypeScriptTypes(readFileSync(join(here, "src/relay.ts"), "utf8"), { mode: "strip" }));
copyFileSync(join(here, "wrangler.toml"), join(dist, "wrangler.toml"));
