//! The module exports exactly the operations BRD-2 lists, and a test fails
//! when another appears. Read from the source, so it runs with every
//! `cargo test`; the generated declarations and the WebAssembly's own
//! export table are held to the same list by `scripts/check_wasm.ts` (`make
//! wasm-check`).

#![cfg(not(target_arch = "wasm32"))]

/// BRD-2's operations, as methods of the one exported class.
const OPERATIONS: [&str; 17] = [
    "new",             // a device signing for a fixed registry origin
    "load_slot",       // adopt keys through a provided storage…
    "take_writes",     // …and keep them
    "state",
    "pair_start",      // pair as device B
    "pair_receive_spake",
    "pair_receive_reply",
    "pair_cancel",
    "adopt_device_list",
    "adopt_key_generation",
    "open_presence",
    "open_board",
    "open_answer",     // a command's reply…
    "open_answer_record", // …or its answer record
    "sign_request",
    "seal_host_command",
    "lock",
];

#[test]
fn brd_2_the_module_exports_exactly_the_listed_operations() {
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/lib.rs")).unwrap();
    let code: Vec<&str> = src.lines().filter(|l| !l.trim_start().starts_with("//")).collect();
    // The attributes: the declarations' custom section, the class and its
    // impl, and per method only a name, a parameter's name or its type.
    let attrs: Vec<&str> = code.iter().map(|l| l.trim()).filter(|l| l.starts_with("#[wasm_bindgen")).filter(|l| !l.starts_with("#[wasm_bindgen(js_name") && !l.starts_with("#[wasm_bindgen(constructor)") && !l.starts_with("#[wasm_bindgen(unchecked_return_type")).collect();
    assert_eq!(attrs, ["#[wasm_bindgen(typescript_custom_section)]", "#[wasm_bindgen]", "#[wasm_bindgen]"], "one class, its impl, and the types");
    assert!(!code.iter().any(|l| l.contains("extern \"C\"") || l.contains("wasm_bindgen(start") || l.contains("#[no_mangle]") || l.contains("pub static") || l.contains("pub const")), "nothing else is exported");
    let public: Vec<&str> = code.iter().filter_map(|l| l.trim().strip_prefix("pub fn ")).filter_map(|l| l.split('(').next()).collect();
    assert_eq!(public, OPERATIONS, "the exported methods, in order");
    // The one exported type is the class.
    let structs: Vec<&str> = code.iter().filter_map(|l| l.trim().strip_prefix("pub struct ")).collect();
    assert_eq!(structs, ["BrowserDevice(Browser);"]);
}

/// No export returns a key: the values the module writes are public ones.
/// Every type in `ts/types.d.ts` is named, and none is a key.
#[test]
fn brd_2_no_declared_value_is_a_key() {
    let ts = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/ts/types.d.ts")).unwrap();
    let lower = ts.to_lowercase();
    for banned in ["secret", "private", "userkey", "accountkey", "seed"] {
        assert!(!lower.contains(banned), "{banned} appears in the declared values");
    }
    // The one place key bytes can leave is a slot write, and its type says so.
    assert!(ts.contains("export interface SlotWrite"));
}
