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
  "constructor", "loadSlot", "takeWrites", "state", "pairStart", "pairReceiveSpake", "pairReceiveReply", "pairAcknowledge", "pairCancel",
  "signRestoreBlob", "signRestoreReseal", "restoreOpen", "restoreFinish",
  "adoptDeviceList", "adoptKeyGeneration", "openPresence", "openBoard", "openAnswer", "openAnswerRecord", "signRequest",
  "sealHostCommand", "approve", "approveAddMachine", "sealAddMachine", "publishApprovalKey", "approvalKeyPut", "recordWrite", "openAssistant", "signPreferences", "signTelegramBinding", "permissionInputHash",
  "storeOpen", "storeKeys", "storeFeed", "storeView", "storeCache", "storeAnswer", "storeUnsent", "namesOpen", "namesWrite", "namesRetry", "lock",
];
// What wasm-bindgen adds to every class, and to every module.
const GENERATED = ["free", "[Symbol.dispose]"];
const FREE = "__wbg_browserdevice_free";
const INTERNAL = /^(memory|__wbindgen_\w+|__abort_handler|__instance_terminated|__externref_\w+)$/;
// What the module may import from JavaScript, by name with wasm-bindgen's hash
// taken off: the language's own built-ins it reads and writes values with, an
// error to throw, and the browser's random numbers. A new one is a new
// capability, and fails here until it is read and added. `copy_to_typed_array`
// writes a `&mut [u8]` back into the caller's array: how `approve`, `approveAddMachine`, `restoreOpen`,
// `recordWrite` and `publishApprovalKey` wipe the approval seed there too.
const IMPORT_STEMS = new Set([
  "__wbindgen_object_drop_ref", "__wbindgen_object_clone_ref", "__wbindgen_generic",
  "__wbg_getRandomValues", "__wbg_Error", "__wbg_Number", "__wbg_String", "__wbg_done", "__wbg_value", "__wbg_length", "__wbg_set", "__wbg_get",
  "__wbg_get_unchecked", "__wbg_get_with_ref_key", "__wbg_next", "__wbg_new", "__wbg_iterator", "__wbg_isArray", "__wbg_from", "__wbg_call",
  "__wbg_isSafeInteger", "__wbg_entries", "__wbg_prototypesetcall", "__wbg_instanceof_Map", "__wbg_instanceof_ArrayBuffer", "__wbg_instanceof_Uint8Array",
  "__wbg___wbindgen_number_get", "__wbg___wbindgen_in", "__wbg___wbindgen_throw", "__wbg___wbindgen_jsval_eq", "__wbg___wbindgen_is_bigint",
  "__wbg___wbindgen_is_object", "__wbg___wbindgen_is_string", "__wbg___wbindgen_string_get", "__wbg___wbindgen_boolean_get", "__wbg___wbindgen_is_function",
  "__wbg___wbindgen_is_undefined", "__wbg___wbindgen_jsval_loose_eq", "__wbg___wbindgen_bigint_get_as_i64", "__wbg___wbindgen_debug_string",
  "__wbg___wbindgen_copy_to_typed_array",
]);
const stem = (name) => (/^__wbindgen_generic_\d{16}$/.test(name) ? "__wbindgen_generic" : name.replace(/_[0-9a-f]{16}$/, ""));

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
// The store's cache: sealed records, pins and the sealed id key, nothing that opens without the user keys (central state D20).
const expectedBytes = ["pairAcknowledge", "pairReceiveSpake", "pairStart", "storeCache"];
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
  else if (!IMPORT_STEMS.has(stem(i.name))) fail(`the module imports ${i.name}, which is not on the list of what it may`);
}
const real = WebAssembly.Module.exports(wasm).map((e) => e.name).filter((e) => !INTERNAL.test(e) && e !== FREE && !e.startsWith(prefix));
if (real.length) fail(`the WebAssembly exports ${real}`);

const glue = fs.readFileSync(path.join(pkg, "gruntas_wasm.js"), "utf8");
for (const banned of ["fetch(", "XMLHttpRequest", "WebSocket", "EventSource", "sendBeacon", "localStorage", "indexedDB", "postMessage", "import(", "eval(", "new Function", "new Worker", "new Request", "importScripts", "new Image"]) {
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
