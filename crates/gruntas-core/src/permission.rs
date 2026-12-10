//! A Claude Code permission prompt held for the phone (Telegram spec, D12,
//! R-TG-11): the decision of kind `permission` it travels as, and the hash
//! an Allow's approval signs.
//!
//! The prompt is the tool's name and its whole input (`Prompt`), kept in a
//! field of the decision beside the lists' text caps, up to `MAX_INPUT`
//! bytes of canonical JSON. Its two options are `ALLOW` ("Allow once") and
//! `DENY` ("Deny"); `ExitPlanMode`, `AskUserQuestion` and an input over
//! `MAX_INPUT` are deny-only (`Prompt::deny_only`).
//!
//! **The input hash** (`input_hash`), which an Allow's approval signs as
//! `approval::Act::Permission`: SHA-256 over the session id, the tool name,
//! each length-prefixed (4 bytes, big-endian), and the input's RFC 8785
//! canonical form (`canonical`). This core computes it on the machine and,
//! compiled to WebAssembly, in the Mini App, so both hash the same bytes.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// A permission decision's `kind`: gruntas's own, which no agent may ask.
pub const KIND: &str = "permission";
/// The most bytes of canonical input a prompt carries; a larger one is
/// carried without it and can only be denied.
pub const MAX_INPUT: usize = 16 * 1024;
/// The longest tool name a prompt is held for.
pub const MAX_TOOL: usize = 128;
/// The tools whose prompt is never allowed from a phone: what they ask is
/// the session's own dialog with the person.
pub const DENY_ONLY_TOOLS: [&str; 2] = ["ExitPlanMode", "AskUserQuestion"];
/// The options, in order: their ids are `ALLOW` and `DENY`.
pub const OPTIONS: [&str; 2] = ["Allow once", "Deny"];
pub const ALLOW: &str = "a";
pub const DENY: &str = "b";
/// The plugin's timeout for the `PermissionRequest` hook (hooks.json):
/// past it a held prompt's hook is gone, so its decision is withdrawn.
pub const HOOK_TIMEOUT_SECONDS: i64 = 600;
/// The key prefix of the daemon's per-session permissions lists, which the
/// unfinished lists' cap doesn't count: `permissions/<session>`.
pub const LIST_PREFIX: &str = "permissions/";

/// What a permission decision carries beside its question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Prompt {
    /// The tool, as Claude Code names it (`Bash`, `mcp__github__merge`).
    pub tool: String,
    /// Its whole input; none when over `MAX_INPUT`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<Value>,
    /// Only Deny is taken: an excluded tool, or an input left out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deny_only: bool,
    /// A person is at the session's terminal, whose own dialog races the
    /// phone: it rings only once the prompt is 2 minutes open.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub attended: bool,
    /// Its call's `call_key`, which the call's end names: the session's
    /// own dialog answered it.
    #[serde(default)]
    pub call: String,
}

impl Prompt {
    /// The prompt for `tool` with `input`, or none for a tool name it is
    /// never held for (empty, too long, or with a control character).
    pub fn new(session: &str, tool: &str, input: &Value, attended: bool) -> Option<Prompt> {
        if tool.is_empty() || tool.chars().count() > MAX_TOOL || tool.chars().any(char::is_control)
        {
            return None;
        }
        let fits = canonical_within(input, MAX_INPUT).is_ok();
        Some(Prompt {
            tool: tool.into(),
            input: fits.then(|| input.clone()),
            deny_only: !fits || DENY_ONLY_TOOLS.contains(&tool),
            attended,
            call: call_key(session, tool, input),
        })
    }

    /// The question a person reads above the options.
    pub fn question(&self) -> String {
        format!("Allow {} to run?", self.tool)
    }
}

/// `value` in its RFC 8785 (JCS) canonical form: objects' members sorted
/// by their names' UTF-16 code units, no whitespace, strings escaped only
/// where JSON must be, numbers as ECMAScript prints them.
pub fn canonical(value: &Value) -> Result<String, String> {
    canonical_within(value, usize::MAX)
}

/// `canonical`, given up on as soon as it runs past `most` bytes, so an
/// input far over `MAX_INPUT` costs no more than one at it.
pub fn canonical_within(value: &Value, most: usize) -> Result<String, String> {
    let mut out = String::new();
    write(&mut out, value, most)?;
    Ok(out)
}

fn write(out: &mut String, v: &Value, most: usize) -> Result<(), String> {
    if out.len() > most {
        return Err(format!("over {most} bytes"));
    }
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&number(
            n.as_f64().ok_or("a number with no IEEE 754 double")?,
        )?),
        Value::String(s) => string(out, s),
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write(out, x, most)?;
            }
            out.push(']');
        }
        Value::Object(o) => {
            let mut members: Vec<(&String, &Value)> = o.iter().collect();
            members.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
            out.push('{');
            for (i, (k, x)) in members.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                string(out, k);
                out.push(':');
                write(out, x, most)?;
            }
            out.push('}');
        }
    }
    if out.len() > most {
        return Err(format!("over {most} bytes"));
    }
    Ok(())
}

fn string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// `f` as ECMAScript's Number.prototype.toString prints it (ECMA-262,
/// 7.1.12.1), from its shortest round-trip digits.
fn number(f: f64) -> Result<String, String> {
    if !f.is_finite() {
        return Err("a number that is not finite".into());
    }
    if f == 0.0 {
        return Ok("0".into());
    }
    let sci = format!("{:e}", f.abs());
    let (mantissa, exp) = sci
        .split_once('e')
        .ok_or("a number Rust did not print in exponent form")?;
    let exp: i32 = exp.parse().map_err(|_| "a number's exponent")?;
    let digits = closest(mantissa.replace('.', ""), exp, f.abs());
    let (k, n) = (digits.len() as i32, exp + 1);
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let e = n - 1;
        let m = if k == 1 {
            digits.clone()
        } else {
            format!("{}.{}", &digits[..1], &digits[1..])
        };
        format!("{m}e{}{}", if e < 0 { '-' } else { '+' }, e.abs())
    };
    Ok(if f < 0.0 { format!("-{body}") } else { body })
}

/// Of the `digits`' length at `exp`, the digits nearest `v` that read
/// back as `v`, the even ones of two equally near (ECMA-262's choice):
/// Rust's shortest digits are shortest, but not always the nearest.
fn closest(digits: String, exp: i32, v: f64) -> String {
    let k = digits.len();
    // A double's exact expansion: at most 767 significant digits.
    let exact = format!("{v:.800e}");
    let Some((m, e)) = exact.split_once('e') else {
        return digits;
    };
    let exact_digits = m.replace('.', "");
    if e.parse::<i32>() != Ok(exp) || k > 18 || exact_digits.len() < k {
        return digits;
    }
    let Ok(below) = exact_digits[..k].parse::<u64>() else {
        return digits;
    };
    let rest = exact_digits[k..].trim_end_matches('0');
    let reads = |n: u64| -> Option<String> {
        let d = n.to_string();
        let spelled = if d.len() == 1 {
            format!("{d}e{exp}")
        } else {
            format!("{}.{}e{exp}", &d[..1], &d[1..])
        };
        (d.len() == k && spelled.parse::<f64>() == Ok(v)).then_some(d)
    };
    let half = rest.cmp("5");
    let up = match half {
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Equal => below % 2 == 1,
    };
    let (first, second) = if up {
        (below + 1, below)
    } else {
        (below, below + 1)
    };
    reads(first).or_else(|| reads(second)).unwrap_or(digits)
}

/// What names one tool call, at its prompt and at its end, whatever the
/// input's size: SHA-256 of `session`, `tool` and the input with its
/// objects' members sorted, numbers as serde_json writes them (cheap at
/// any size, unlike `canonical`'s). Without the input for the deny-only
/// tools, whose own dialog writes the answer into it.
pub fn call_key(session: &str, tool: &str, input: &Value) -> String {
    let mut h = Sha256::new();
    for f in [session, tool] {
        h.update((f.len() as u32).to_be_bytes());
        h.update(f.as_bytes());
    }
    if !DENY_ONLY_TOOLS.contains(&tool) {
        h.update(sorted(input).to_string().as_bytes());
    }
    crate::e2e::hex(&h.finalize())
}

/// `v` with every object's members in order of their names, whatever
/// order serde_json keeps them in.
fn sorted(v: &Value) -> Value {
    match v {
        Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
        Value::Object(o) => {
            let mut members: Vec<(&String, &Value)> = o.iter().collect();
            members.sort_by(|a, b| a.0.cmp(b.0));
            Value::Object(
                members
                    .into_iter()
                    .map(|(k, x)| (k.clone(), sorted(x)))
                    .collect(),
            )
        }
        other => other.clone(),
    }
}

/// SHA-256 of `session`, `tool` (each length-prefixed, 4 bytes big-endian)
/// and `input`'s canonical form, lowercase hex: what an Allow's approval
/// signs (`approval::Act::Permission`).
pub fn input_hash(session: &str, tool: &str, input: &Value) -> Result<String, String> {
    let mut h = Sha256::new();
    for f in [session, tool] {
        h.update((f.len() as u32).to_be_bytes());
        h.update(f.as_bytes());
    }
    h.update(canonical(input)?.as_bytes());
    Ok(crate::e2e::hex(&h.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 8785's number examples (Appendix B), and its sorting example.
    #[test]
    fn tg05_numbers_and_order_are_rfc_8785s() {
        for (bits, want) in [
            (0x0000000000000000u64, "0"),
            (0x8000000000000000, "0"),
            (0x0000000000000001, "5e-324"),
            (0x8000000000000001, "-5e-324"),
            (0x7fefffffffffffff, "1.7976931348623157e+308"),
            (0xffefffffffffffff, "-1.7976931348623157e+308"),
            (0x4340000000000000, "9007199254740992"),
            (0xc340000000000000, "-9007199254740992"),
            (0x4430000000000000, "295147905179352830000"),
            (0x44b52d02c7e14af5, "9.999999999999997e+22"),
            (0x44b52d02c7e14af6, "1e+23"),
            (0x44b52d02c7e14af7, "1.0000000000000001e+23"),
            (0x444b1ae4d6e2ef4e, "999999999999999700000"),
            (0x444b1ae4d6e2ef4f, "999999999999999900000"),
            (0x444b1ae4d6e2ef50, "1e+21"),
            (0x3eb0c6f7a0b5ed8c, "9.999999999999997e-7"),
            (0x3eb0c6f7a0b5ed8d, "0.000001"),
            (0x41b3de4355555553, "333333333.3333332"),
            (0x41b3de4355555554, "333333333.33333325"),
            (0x41b3de4355555555, "333333333.3333333"),
            (0x41b3de4355555556, "333333333.3333334"),
            (0x41b3de4355555557, "333333333.33333343"),
            (0xbecbf647612f3696, "-0.0000033333333333333333"),
            (0x43143ff3c1cb0959, "1424953923781206.2"),
        ] {
            assert_eq!(number(f64::from_bits(bits)).unwrap(), want, "{bits:#x}");
        }
        let sorted = canonical(&serde_json::json!({"\u{20ac}": "Euro Sign", "\r": "Carriage Return", "\u{fb33}": "Hebrew Letter Dalet With Dagesh", "1": "One", "\u{1f600}": "Emoji: Grinning Face", "\u{80}": "Control", "\u{f6}": "Latin Small Letter O With Diaeresis"})).unwrap();
        assert_eq!(
            sorted,
            "{\"\\r\":\"Carriage Return\",\"1\":\"One\",\"\u{80}\":\"Control\",\"\u{f6}\":\"Latin Small Letter O With Diaeresis\",\"\u{20ac}\":\"Euro Sign\",\"\u{1f600}\":\"Emoji: Grinning Face\",\"\u{fb33}\":\"Hebrew Letter Dalet With Dagesh\"}"
        );
        assert_eq!(
            canonical(&serde_json::json!({"b": [1.0, false, null, "\u{1}\u{7f}/"], "a": {}}))
                .unwrap(),
            "{\"a\":{},\"b\":[1,false,null,\"\\u0001\u{7f}/\"]}"
        );
    }

    /// TG05 (D12): the excluded tools and an input over 16 KB are
    /// deny-only, the large one carried without its input.
    #[test]
    fn tg05_excluded_tools_and_large_inputs_are_deny_only() {
        let small = serde_json::json!({"command": "ls"});
        assert!(!Prompt::new("s", "Bash", &small, false).unwrap().deny_only);
        for tool in DENY_ONLY_TOOLS {
            let p = Prompt::new("s", tool, &small, false).unwrap();
            assert!(p.deny_only && p.input.is_some(), "{tool}");
        }
        let big = serde_json::json!({"content": "x".repeat(MAX_INPUT)});
        let p = Prompt::new("s", "Write", &big, true).unwrap();
        assert!(p.deny_only && p.input.is_none() && p.attended);
        assert_eq!(Prompt::new("s", "", &small, false), None);
        // At 16 KB of canonical input it is carried; a byte over, not.
        let at = |n: usize| serde_json::json!({ "c": "x".repeat(n - "{\"c\":\"\"}".len()) });
        assert_eq!(canonical(&at(MAX_INPUT)).unwrap().len(), MAX_INPUT);
        assert!(
            !Prompt::new("s", "Write", &at(MAX_INPUT), false)
                .unwrap()
                .deny_only
        );
        assert!(
            Prompt::new("s", "Write", &at(MAX_INPUT + 1), false)
                .unwrap()
                .deny_only
        );
        // A call is named at any size; an excluded tool's by its tool alone.
        assert_ne!(
            call_key("s", "Write", &at(MAX_INPUT + 1)),
            call_key("s", "Write", &at(MAX_INPUT + 2))
        );
        assert_eq!(
            call_key("s", "AskUserQuestion", &small),
            call_key(
                "s",
                "AskUserQuestion",
                &serde_json::json!({ "answers": {} })
            )
        );
        assert_eq!(Prompt::new("s", "Bash\n", &small, false), None);
    }
}
