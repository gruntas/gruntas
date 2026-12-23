//! `gruntas telegram` (the Telegram spec, D6, R-TG-4): `gruntas devices
//! add` for a phone's Telegram, with a QR.
//!
//! The QR is `https://t.me/gruntas_bot?startapp=<session>`: the pairing
//! session's id, 128 random bits, which opens the Gruntas Mini App and routes
//! its pairing messages to the registry under that id (no session cookie
//! exists inside Telegram). It routes; it is not the secret. Telegram and
//! the bot's server see it, so the 8-character code is only ever shown here
//! and typed on the phone, never put in a link.
//!
//! Around `devices add`'s steps:
//!
//! - First, consent to going through Telegram: rings and the chat are
//!   delivered by Telegram Messenger Inc., outside the EEA, with no adequacy
//!   decision for where it is, so the transfer rests on the person's
//!   explicit consent (GDPR Article 49(1)(a); gruntas.com/privacy-policy,
//!   sections 3.5 and 8). A no pairs nothing. A yes is recorded by the
//!   registry (`CONSENT_VERSION`, when, this machine) before the QR, and
//!   the registry binds no Telegram account and delivers nothing through
//!   Telegram without it; a yes it couldn't record pairs nothing either.
//!   Unpairing the phone withdraws it.
//! - Before the code, a Telegram device already on the list is named, with
//!   when it was paired: a page that asks to pair again without the person
//!   doing anything may be fake. Its name goes into the pairing, for the
//!   Mini App to take another ("Telegram on iPhone 2"): two devices on a
//!   list never read alike.
//! - The browser is added after D6's `[Y/n]`; then "Let this phone do
//!   everything on this machine, approvals included? [y/N]" — a yes sets
//!   `remote` full and pins the approval key the phone published into the
//!   pairing, checked against the phone's new signing key (TG03).
//! - Then each older Telegram device is offered for removal, which rotates
//!   the user key away from it.

use super::Ctx;
use super::chain::{self, Me, entry_time};
use super::pairing::{self, Added, Telegram};
use super::sync::{keyed_client, printable};
use gruntas_api::{Error, fail};
use gruntas_client::approval::{ApprovalKeys, Pin, PublishedKey};
use gruntas_client::device_chain::{Chain, Device, Kind};
use gruntas_client::e2e;
use serde_json::json;
use std::time::{Duration, Instant};

/// The shared bot's Mini App link (D2, D3): the release's, never the registry's.
pub const BOT_LINK: &str = "https://t.me/gruntas_bot?startapp=";

/// What going through Telegram means, said before the person agrees to it
/// (GDPR Article 49(1)(a): explicit consent, informed of the transfer's
/// risks), word for word as `CONSENT_VERSION` names it. Telegram receives
/// what the bot sends; Gruntas never gives it more.
pub const CONSENT: &str = "Gruntas in Telegram goes through Telegram. Telegram Messenger Inc. (its group is in the British Virgin Islands and the United Arab Emirates, outside the EEA) receives what the bot sends you: your rings, and what your machines say in the chat, which can include what your agents wrote and other people's data in it. It keeps that as its own, under its own privacy policy. No EU adequacy decision covers it, and Gruntas has no safeguards such as Standard Contractual Clauses with it, so EU data-protection law may not protect that data there: authorities there may reach it, and you may not be able to enforce your rights as you could in the EU. You decide what your machines send there. What Gruntas keeps: https://gruntas.com/privacy-policy (3.5, 8). To withdraw, unpair the phone by running gruntas machines remove <its name>. What Telegram already holds stays until you delete it in Telegram.";

/// The consent question: a no pairs nothing.
pub const CONSENT_QUESTION: &str = "Send rings and the chat through Telegram on that basis? [y/N]";

/// The version of `CONSENT`'s wording the registry records a yes to: a
/// change to the wording is a new version, which the registry must know.
pub const CONSENT_VERSION: &str = "telegram-transfer/2026-12-20";

/// How long the phone has, after its acknowledgement, to put its approval
/// key into the pairing: it does so at once.
const APPROVAL_KEY_WAIT: Duration = Duration::from_secs(30);

/// A Telegram device: a browser the Mini App named (D2).
pub(super) fn is_telegram(d: &Device) -> bool {
    d.kind == Kind::Browser && d.name.starts_with("Telegram on ")
}

/// A day as the person reads it: `12 Nov 2026`.
fn day(t: Option<u64>) -> String {
    t.and_then(|t| jiff::Timestamp::from_second(t as i64).ok())
        .map(|t| t.strftime("%-d %b %Y").to_string())
        .unwrap_or_else(|| "an unknown day".into())
}

pub(super) fn telegram(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    if !args.is_empty() {
        return Err(fail(
            "bad_argument",
            "gruntas telegram takes no arguments. It shows a QR and a code for your phone",
        ));
    }
    // Refused off a terminal before anything is read or opened.
    pairing::terminal(
        ctx,
        "gruntas telegram hands your key to a client once a person has said yes to it, so it needs a person at a terminal. Run it in one",
    )?;
    let me = Me::load(ctx)?;
    let before = chain::verified(ctx, &keyed_client(ctx, "gruntas telegram")?, &me)?;
    let old: Vec<(String, String)> = before
        .chain
        .devices()
        .iter()
        .filter(|d| is_telegram(d))
        .map(|d| {
            (
                d.id().to_string(),
                day(entry_time(&before.entries, d.added)),
            )
        })
        .collect();
    for d in before.chain.devices().iter().filter(|d| is_telegram(d)) {
        let _ = writeln!(
            ctx.io.stderr,
            "'{}' has been paired since {}. A page that asks you to pair again without your doing anything may be fake.",
            printable(&d.name),
            day(entry_time(&before.entries, d.added))
        );
    }

    // Consent to the transfer, before anything reaches Telegram.
    let _ = writeln!(ctx.io.stderr, "{CONSENT}");
    if !super::input::person_yes(ctx, "consent", CONSENT_QUESTION)? {
        let _ = writeln!(ctx.io.stderr, "Nothing was paired.");
        // A no is the phone offer declined (the Direction spec, D17). No
        // daemon offers it where there is no unix socket.
        #[cfg(unix)]
        if let Ok(dir) = gruntas_harness::daemon::dir(ctx.io.env) {
            let _ = gruntas_harness::sync::questions::decline_offer(&dir);
        }
        return Ok(());
    }
    // The yes, recorded by the registry before the QR: without it the
    // registry binds no Telegram account and delivers nothing to one.
    record_consent(
        &me.sign(&keyed_client(ctx, "gruntas telegram")?),
        me.device.id(),
    )?;

    let session = e2e::hex(&e2e::random::<16>());
    let link = format!("{BOT_LINK}{session}");
    let taken = before
        .chain
        .devices()
        .iter()
        .filter(|d| is_telegram(d))
        .map(|d| d.name.clone())
        .collect();
    let tg = Telegram {
        qr: qr(&link),
        link,
        session,
        taken,
    };
    let added = pairing::add_with(ctx, Some(&tg))?;
    let _ = writeln!(
        ctx.io.stderr,
        "Added. '{}' ({}) is one of your devices.",
        printable(&added.name),
        printable(&added.os)
    );

    // The last yes: everything on this machine, approvals included.
    // The phone is on the list from here: Esc is a no, and the rest goes
    // on; Ctrl-C stops, saying so.
    let full = after_pairing(
        super::input::person_yes(
            ctx,
            "full",
            "Let this phone do everything on this machine, approvals included?",
        ),
        &added.name,
        false,
        0,
    )?;
    let mut pinned = None;
    if full {
        let pin = approval_pin(&added);
        let pins: Vec<Pin> = pin.iter().cloned().collect();
        super::workspace::set_remote(gruntas_client::remote::Remote::Full, &pins)?;
        match &pin {
            Some(p) => {
                let _ = writeln!(
                    ctx.io.stderr,
                    "remote is full here, and this phone's approval key {} is pinned.",
                    gruntas_client::approval::grouped(&p.fingerprint)
                );
            }
            None => {
                let _ = writeln!(
                    ctx.io.stderr,
                    "remote is full here, but your phone sent no approval key that checks, so none is pinned: step-up acts stay refused until gruntas remote full pins it."
                );
            }
        }
        pinned = pin;
    }

    // Then the older Telegram devices, each offered for removal.
    let mut removed = Vec::new();
    for (id, since) in &old {
        let v = chain::verified(ctx, &keyed_client(ctx, "gruntas telegram")?, &me)?;
        let Some(d) = v.chain.devices().iter().find(|d| d.id().to_string() == *id) else {
            continue;
        };
        let q = crate::output::problem::Question::yes_no(
            "remove",
            format!("Remove '{}' (paired {since})?", printable(&d.name)),
        )
        .default("y")
        .person_only();
        if after_pairing(
            super::input::confirm(ctx, &q, None),
            &added.name,
            full,
            removed.len(),
        )? {
            let name = d.name.clone();
            super::devices::carry_out(ctx, &me, &v, &[d])?;
            removed.push(name);
        }
    }

    let summary = format!("'{}' is paired.", printable(&added.name));
    if ctx.format == crate::output::Format::Human {
        let _ = writeln!(ctx.io.stdout, "{summary}");
        return Ok(());
    }
    let data = json!({ "name": printable(&added.name), "os": printable(&added.os), "remote_full": full, "approval_key": pinned.map(|p| p.fingerprint), "removed": removed });
    super::sessions::emit_data(ctx, data, summary)
}

/// The person's yes recorded by the registry, as `CONSENT_VERSION`, by
/// `device` (this machine); any failure says why, and that nothing was
/// paired. The registry's own code goes in the failure's `cause`.
fn record_consent(client: &gruntas_api::Client, device: e2e::DeviceId) -> Result<(), Error> {
    let (why, cause) = match client.telegram_consent(CONSENT_VERSION) {
        Ok(c)
            if c.version == CONSENT_VERSION
                && !c.given_at.is_empty()
                && e2e::DeviceId::parse(&c.device) == Some(device) =>
        {
            return Ok(());
        }
        Ok(c) => (
            format!(
                "the registry's answer doesn't record it as given by this machine in wording '{CONSENT_VERSION}' (it said '{}', by '{}')",
                printable(&c.version),
                printable(&c.device)
            ),
            String::new(),
        ),
        // A registry from before consent was recorded.
        Err(e) if e.status == 404 => ("your registry doesn't record it yet".to_string(), e.code()),
        // A registry from before this wording: its own message would say
        // to update gruntas, which is already the newest here.
        Err(e) if e.code() == "telegram_consent_version" => (
            "your registry doesn't know this wording of it yet, so try again once it updates"
                .to_string(),
            e.code(),
        ),
        Err(e) => {
            let text = |k: &str| {
                e.body
                    .get(k)
                    .and_then(|m| m.as_str())
                    .filter(|m| !m.is_empty())
                    .map(str::to_string)
            };
            // Not reached, or no answer (status 0): the client's own fix
            // names other calls, so only the failure is said.
            let why = match (text("message"), text("detail")) {
                (_, d) if e.status == 0 => format!(
                    "the registry couldn't be reached ({})",
                    d.unwrap_or_else(|| e.code())
                ),
                (Some(m), _) => m,
                (None, Some(d)) => format!("the registry answered {}: {d}", e.status),
                (None, None) => format!("the registry answered {} ({})", e.status, e.code()),
            };
            (why, e.code())
        }
    };
    let mut err = fail(
        "telegram_consent_unrecorded",
        format!(
            "your yes to going through Telegram wasn't recorded: {}. Nothing was paired.",
            printable(why.trim_end_matches('.'))
        ),
    );
    if !cause.is_empty() {
        err.body
            .insert("cause".into(), serde_json::Value::String(cause));
    }
    Err(err)
}

/// The approval key the phone put into the pairing after its
/// acknowledgement, pinned only when its new device key signed it for this
/// person: the registry carries it, and cannot swap it.
fn approval_pin(added: &Added) -> Option<Pin> {
    let deadline = Instant::now() + APPROVAL_KEY_WAIT;
    let raw = loop {
        match added.client.show_pairing(&added.pairing) {
            Ok(p) if !p.approval_key.is_empty() => break e2e::unhex(&p.approval_key)?,
            Ok(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(500)),
            Err(e) if e.status == 0 && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(500))
            }
            _ => return None,
        }
    };
    let published: PublishedKey = serde_json::from_slice(&raw).ok()?;
    pin_of(
        published,
        &added.user,
        &added.next,
        &added.device.to_string(),
    )
}

/// `published` as a pin, when it is `device`'s and its signature verifies on `chain`.
fn pin_of(published: PublishedKey, person: &str, chain: &Chain, device: &str) -> Option<Pin> {
    let listed = ApprovalKeys {
        keys: vec![published],
    }
    .listed(person, chain);
    listed
        .into_iter()
        .find(|l| l.device.to_string() == device)
        .map(|l| Pin {
            device: l.device.to_string(),
            fingerprint: l.fingerprint,
        })
}

/// `text` as a QR for a terminal: two modules a character, with half
/// blocks, dark on light and a quiet zone of four.
pub fn qr(text: &str) -> String {
    use qrcodegen::{QrCode, QrCodeEcc};
    let Ok(code) = QrCode::encode_text(text, QrCodeEcc::Low) else {
        return String::new();
    };
    let (size, quiet) = (code.size(), 4);
    let dark = |x: i32, y: i32| x >= 0 && y >= 0 && x < size && y < size && code.get_module(x, y);
    let mut out = String::new();
    let mut y = -quiet;
    while y < size + quiet {
        for x in -quiet..size + quiet {
            // Light modules are drawn, dark ones left blank: a terminal's
            // background is usually dark, and a scanner wants dark on light.
            out.push(match (dark(x, y), dark(x, y + 1)) {
                (false, false) => '█',
                (false, true) => '▀',
                (true, false) => '▄',
                (true, true) => ' ',
            });
        }
        out.push('\n');
        y += 2;
    }
    out.pop();
    out
}

/// An answer asked once the phone is on the list: Esc is a no, so the
/// pairing goes on; Ctrl-C stops it, saying what was already done: the
/// phone added, with full control here when it was given it, and how many
/// older ones were removed.
fn after_pairing(
    answer: Result<bool, Error>,
    phone: &str,
    full: bool,
    removed: usize,
) -> Result<bool, Error> {
    match answer {
        Err(e) if e.code() == "selection_cancelled" => Ok(false),
        Err(e) if e.code() == "input_interrupted" => {
            let mut why = String::from("The phone is on your list");
            if full {
                why += ", with full control here";
            }
            why += &match removed {
                0 => ", and older ones are kept".to_string(),
                1 => ", and 1 older one was removed".to_string(),
                n => format!(", and {n} older ones were removed"),
            };
            Err(crate::output::problem::Problem::new(
                "input_interrupted",
                format!("Stopped after adding {}", printable(phone)),
            )
            .why(why)
            .fix_elsewhere(
                "To take it off",
                format!("gruntas machines remove {}", shell_word(&printable(phone))),
            )
            .into())
        }
        other => other,
    }
}

/// `s` as one shell word: as it is when it is plain, else single-quoted.
fn shell_word(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._:/@+=".contains(c))
    {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D6: the QR carries the session's link and nothing else, and its
    /// rows are whole.
    #[test]
    fn d6_the_qr_is_the_link_alone() {
        let link = format!("{BOT_LINK}{}", "0f".repeat(16));
        let q = qr(&link);
        let rows: Vec<&str> = q.lines().collect();
        assert!(rows.len() > 10);
        assert!(
            rows.iter()
                .all(|r| r.chars().count() == rows[0].chars().count())
        );
        assert!(!link.contains("code"));
    }

    #[test]
    fn a_day_reads_as_a_person_says_it() {
        assert_eq!(day(Some(1_763_000_000)), "13 Nov 2025");
        assert_eq!(day(None), "an unknown day");
    }
}
