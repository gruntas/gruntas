// The module's WebAssembly bytes, which build.mjs carries in the script that
// imports them (src/worker/module.ts).
declare module "gruntas-wasm-bytes" {
  const bytes: Uint8Array<ArrayBuffer>;
  export default bytes;
}
