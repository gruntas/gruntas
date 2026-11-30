#!/usr/bin/env node
// BRD-2: the browser device's module exports exactly the listed operations,
// and a check fails when another appears. Held against what was built
// (target/wasm-pkg, from scripts/wasm_pkg.sh), not the source: the class's
// declared methods, the WebAssembly's own export table, and what the module
// imports from JavaScript, which is the browser's random numbers and the
// language's own built-ins, never the network or a file. Also holds the
// checked-in declarations (crates/gruntas-wasm/ts/gruntas_wasm.d.ts), which
// the key origin's worker and frame are written against, to the generated
// ones: UPDATE=1 rewrites them.
//
//   node scripts/check_wasm.mjs

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const pkg = path.join(repo, "target/wasm-pkg");
const checkedIn = path.join(repo, "crates/gruntas-wasm/ts/gruntas_wasm.d.ts");

// BRD-2, as methods of the one exported class (and the constructor).
const OPERATIONS = [
  "constructor", "loadSlot", "takeWrites", "state", "pairStart", "pairReceiveSpake", "pairReceiveReply", "pairCancel",
  "adoptDeviceList", "adoptKeyGeneration", "openPresence", "openBoard", "openAnswer", "openAnswerRecord", "signRequest",
  "sealHostCommand", "lock",
];
// What wasm-bindgen adds to every class, and to every module.
const GENERATED = ["free", "[Symbol.dispose]"];
const FREE = "__wbg_browserdevice_free";
const INTERNAL = /^(memory|__wbindgen_\w+|__abort_handler|__instance_terminated|__externref_\w+)$/;
// Nothing the module imports may reach out of the page.
const IMPORT_BANNED = /fetch|XMLHttp|WebSocket|EventSource|sendBeacon|require|process|navigator|location|document|window|localStorage|indexedDB|crypto_subtle|subtle/i;

const failures = [];
const fail = (m) => failures.push(m);

const dts = fs.readFileSync(path.join(pkg, "gruntas_wasm.d.ts"), "utf8");
const classes = [...dts.matchAll(/^export class (\w+)/gm)].map((m) => m[1]);
if (classes.join() !== "BrowserDevice") fail(`the exported classes are ${classes}, not BrowserDevice alone`);
const exported = [...dts.matchAll(/^export (?:declare )?(function|const|let|var|class|enum|namespace) (\w+)/gm)].map((m) => `${m[1]} ${m[2]}`);
const allowedExports = ["class BrowserDevice", "function initSync", "function __wbg_init"];
for (const e of exported) if (!allowedExports.includes(e)) fail(`an unexpected export: ${e}`);

const body = dts.slice(dts.indexOf("export class BrowserDevice"), dts.indexOf("export type InitInput"));
const members = [...body.matchAll(/^    (constructor|\[Symbol\.dispose\]|\w+)\(/gm)].map((m) => m[1]).filter((m) => !GENERATED.includes(m));
const extra = members.filter((m) => !OPERATIONS.includes(m));
const missing = OPERATIONS.filter((m) => !members.includes(m));
if (extra.length) fail(`the class declares methods BRD-2 does not list: ${extra}`);
if (missing.length) fail(`the class lacks listed operations: ${missing}`);
if (/^    (get|set|readonly|static) /m.test(body) || /^    \w+:/m.test(body)) fail("the class declares a property or accessor");

// What no operation may hand back: a key. The only bytes out are a slot's, a
// pairing message, an ack and ciphertext-derived plaintext.
const bytesOut = [...body.matchAll(/^    (\w+)\([^)]*\): (?:Uint8Array|[^;]*Key[^;]*)/gm)].map((m) => m[1]).sort();
const expectedBytes = ["pairReceiveSpake", "pairStart"];
if (bytesOut.join() !== expectedBytes.sort().join()) fail(`operations returning bytes: ${bytesOut} — expected ${expectedBytes}`);

const wasmDts = fs.readFileSync(path.join(pkg, "gruntas_wasm_bg.wasm.d.ts"), "utf8");
const wasmExports = [...wasmDts.matchAll(/^export const (\w+)/gm)].map((m) => m[1]);
const prefix = "browserdevice_";
const methods = wasmExports.filter((e) => e.startsWith(prefix)).map((e) => e.slice(prefix.length));
const wanted = OPERATIONS.map((o) => (o === "constructor" ? "new" : o.toLowerCase()));
if (methods.map((m) => m.toLowerCase()).sort().join() !== wanted.sort().join()) fail(`the WebAssembly exports ${methods}, and BRD-2 lists ${OPERATIONS}`);
for (const e of wasmExports) if (!e.startsWith(prefix) && e !== FREE && !INTERNAL.test(e)) fail(`the WebAssembly exports ${e}`);

const wasm = new WebAssembly.Module(fs.readFileSync(path.join(pkg, "gruntas_wasm_bg.wasm")));
for (const i of WebAssembly.Module.imports(wasm)) {
  if (i.module !== "./gruntas_wasm_bg.js" || i.kind !== "function") fail(`the module imports ${i.module} ${i.name} (${i.kind})`);
  else if (IMPORT_BANNED.test(i.name)) fail(`the module imports ${i.name}`);
}
const real = WebAssembly.Module.exports(wasm).map((e) => e.name).filter((e) => !INTERNAL.test(e) && e !== FREE && !e.startsWith(prefix));
if (real.length) fail(`the WebAssembly exports ${real}`);

const glue = fs.readFileSync(path.join(pkg, "gruntas_wasm.js"), "utf8");
for (const banned of ["fetch(", "XMLHttpRequest", "WebSocket", "sendBeacon", "localStorage", "indexedDB", "postMessage"]) {
  // The default `init` loads the .wasm file with fetch; the key origin passes the bytes (`initSync`) under its CSP.
  if (glue.includes(banned) && banned !== "fetch(") fail(`the glue uses ${banned}`);
}

const generated = dts;
if (process.env.UPDATE) {
  fs.writeFileSync(checkedIn, generated);
  console.log(`wrote ${path.relative(repo, checkedIn)}`);
} else if (fs.readFileSync(checkedIn, "utf8") !== generated) {
  fail("crates/gruntas-wasm/ts/gruntas_wasm.d.ts is not the generated declarations — run `UPDATE=1 node scripts/check_wasm.mjs` (make wasm-typings) and commit it");
}

if (failures.length) {
  console.error(failures.map((f) => `wasm-check: ${f}`).join("\n"));
  process.exit(1);
}
console.log(`wasm-check: ${members.length} operations, ${methods.length} WebAssembly exports, ${WebAssembly.Module.imports(wasm).length} imports — as BRD-2 lists`);
