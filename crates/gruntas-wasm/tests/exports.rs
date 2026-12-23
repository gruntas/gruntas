//! The module exports exactly the operations BRD-2 lists, and a test fails
//! when another appears. Read from the source, so it runs with every
//! `cargo test`; the generated declarations and the WebAssembly's own
//! export table are held to the same list by `scripts/check_wasm.mjs` (`make
//! wasm-check`).

#![cfg(not(target_arch = "wasm32"))]

/// BRD-2's operations, as methods of the one exported class.
const OPERATIONS: [&str; 42] = [
    "new",         // a device signing for a fixed registry origin
    "load_slot",   // adopt keys through a provided storage…
    "take_writes", // …and keep them
    "state",
    "pair_start", // pair as device B
    "pair_receive_spake",
    "pair_receive_reply",
    "pair_acknowledge",
    "pair_cancel",
    "sign_restore_blob", // the restore blob a pairing sealed, published (onboarding-link D11)…
    "sign_restore_reseal", // …sealed again at an add…
    "restore_open",      // …and a fresh browser restored from it
    "restore_finish",
    "adopt_device_list",
    "adopt_key_generation",
    "open_presence",
    "open_board",
    "open_answer",        // a command's reply…
    "open_answer_record", // …or its answer record
    "sign_request",
    "seal_host_command",
    "approve",               // a step-up act, with the approval key (Telegram D10)…
    "approve_add_machine",   // the AddMachine act (onboarding-link D7)…
    "seal_add_machine",      // …sealed to a machine as the addMachine command
    "publish_approval_key",  // …and that key, signed by this device
    "approval_key_put",      // …or put into the person's approvalKeys record (the desktop's, TG10)
    "record_write",          // the assistant record, attributed (Telegram D14)
    "open_assistant",        // the record and the notebook, for the Gruntas tab (Telegram D9)
    "sign_preferences",      // the ring preferences (Telegram D8)
    "sign_telegram_binding", // this Telegram account bound to the person (Telegram D15)
    "permission_input_hash", // what a permission prompt's Allow approves (Telegram D12)
    "store_open",            // the central store from the browser's cache (central state D20)…
    "store_keys",            // …its id key and the approval keys it takes…
    "store_feed",            // …caught up from the feed…
    "store_view",            // …drawn as it is now…
    "store_cache",           // …and kept
    "store_answer",          // a person's answer as a signed intent (central state D12, D15)
    "store_unsent",          // …not shown Sent when the registry did not take it
    "names_open",            // the machine names record, held to its pin (machine names R-NAME-1)…
    "names_write",           // …a change to it, sealed and signed (R-NAME-10)…
    "names_retry",           // …and made again once on a conflict (R-NAME-3)
    "lock",
];

#[test]
fn brd_2_the_module_exports_exactly_the_listed_operations() {
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/lib.rs")).unwrap();
    let code: Vec<&str> = src
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect();
    // The attributes: the declarations' custom section, the class and its
    // impl, and per method only a name, a parameter's name or its type.
    let attrs: Vec<&str> = code
        .iter()
        .map(|l| l.trim())
        .filter(|l| l.starts_with("#[wasm_bindgen"))
        .filter(|l| {
            !l.starts_with("#[wasm_bindgen(js_name")
                && !l.starts_with("#[wasm_bindgen(constructor)")
                && !l.starts_with("#[wasm_bindgen(unchecked_return_type")
        })
        .collect();
    assert_eq!(
        attrs,
        [
            "#[wasm_bindgen(typescript_custom_section)]",
            "#[wasm_bindgen]",
            "#[wasm_bindgen]"
        ],
        "one class, its impl, and the types"
    );
    assert!(
        !code.iter().any(|l| l.contains("extern \"C\"")
            || l.contains("wasm_bindgen(start")
            || l.contains("#[no_mangle]")
            || l.contains("pub static")
            || l.contains("pub const")),
        "nothing else is exported"
    );
    // Every way of spelling a public function, in this file; and no other
    // source file of the crate says `wasm_bindgen` at all.
    let public: Vec<&str> = code
        .iter()
        .filter_map(|l| {
            let l = l.trim().strip_prefix("pub ")?;
            let l = ["const ", "async ", "unsafe ", "extern \"C\" "]
                .iter()
                .fold(l, |l, q| l.strip_prefix(q).unwrap_or(l));
            l.strip_prefix("fn ")?.split(['(', '<']).next()
        })
        .collect();
    let device =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/device.rs")).unwrap();
    assert!(
        !device.contains("wasm_bindgen"),
        "src/device.rs exports nothing: only lib.rs says wasm_bindgen"
    );
    let store =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/store.rs")).unwrap();
    assert!(
        !store.contains("wasm_bindgen"),
        "src/store.rs exports nothing: only lib.rs says wasm_bindgen"
    );
    let names =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/names.rs")).unwrap();
    assert!(
        !names.contains("wasm_bindgen"),
        "src/names.rs exports nothing: only lib.rs says wasm_bindgen"
    );
    let sources: Vec<String> = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(
        {
            let mut s = sources.clone();
            s.sort();
            s
        },
        ["device.rs", "lib.rs", "names.rs", "store.rs"],
        "a new source file is read by this test first: {sources:?}"
    );
    assert_eq!(public, OPERATIONS, "the exported methods, in order");
    // The one exported type is the class.
    let structs: Vec<&str> = code
        .iter()
        .filter_map(|l| l.trim().strip_prefix("pub struct "))
        .collect();
    assert_eq!(structs, ["BrowserDevice(Browser);"]);
}

/// No export returns a key: the values the module writes are public ones.
/// Every type in `ts/types.d.ts` is named, and none is a key.
#[test]
fn brd_2_no_declared_value_is_a_key() {
    let ts =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/ts/types.d.ts")).unwrap();
    let lower = ts.to_lowercase();
    for banned in ["secret", "private", "userkey", "accountkey", "seed"] {
        assert!(
            !lower.contains(banned),
            "{banned} appears in the declared values"
        );
    }
    // The one place key bytes can leave is a slot write, and its type says so.
    assert!(ts.contains("export interface SlotWrite"));
}

/// The module links the core and no other crate of this workspace — none of
/// the networking, home-directory or harness code — on any target: what it
/// reaches of the workspace is `gruntas-core` alone. (`gruntas-core`'s own
/// test holds its graph free of the network and libc on the browser's
/// target.) Dev-dependencies are not linked into the module and are left out.
#[test]
fn brd_2_the_module_reaches_no_workspace_crate_but_the_core() {
    use serde_json::Value;
    use std::collections::{HashMap, HashSet};
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.toml");
    let out = std::process::Command::new(cargo)
        .args([
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--manifest-path",
            root,
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let m: Value = serde_json::from_slice(&out.stdout).unwrap();
    let names: HashMap<&str, &str> = m["packages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["id"].as_str().unwrap(), p["name"].as_str().unwrap()))
        .collect();
    let members: HashSet<&str> = m["workspace_members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| names[id.as_str().unwrap()])
        .collect();
    let nodes: HashMap<&str, &Value> = m["resolve"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| (n["id"].as_str().unwrap(), n))
        .collect();
    let start = names
        .iter()
        .find(|(_, n)| **n == "gruntas-wasm")
        .map(|(id, _)| *id)
        .expect("gruntas-wasm is in the workspace");
    let mut seen = HashSet::from([start]);
    let mut stack = vec![start];
    while let Some(id) = stack.pop() {
        for dep in nodes[id]["deps"].as_array().into_iter().flatten() {
            let dep_id = dep["pkg"].as_str().unwrap();
            let linked = dep["dep_kinds"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|k| k["kind"].as_str() != Some("dev"));
            if linked && seen.insert(dep_id) {
                stack.push(dep_id);
            }
        }
    }
    let mut reached: Vec<&str> = seen
        .iter()
        .map(|id| names[id])
        .filter(|n| members.contains(n))
        .collect();
    reached.sort();
    assert_eq!(
        reached,
        ["gruntas-core", "gruntas-wasm"],
        "the module links the core and nothing else of the workspace"
    );
}
