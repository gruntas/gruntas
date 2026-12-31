//! The memory record (MEM02; the memory spec D1, D2, D7, D11; R-MEM-1,
//! R-MEM-3, R-MEM-13, R-MEM-15, R-MEM-16): notes and their limits, the
//! record sealed, opened and held to the pins, a conflict read again and
//! applied again, and a removal sealed again by the devices that stay,
//! against the in-memory registry. The same against the stand-in registry
//! is `gruntas-harness/tests/memory.rs`.

use gruntas_core::assistant::fake::{MemoryClient, MemoryRegistry, Person};
use gruntas_core::assistant::{Fetched, MAX_SEALED, PutError, RecordKind, RecordStore, StoreRefusal, Stored};
use gruntas_core::device_chain::{Change as ChainChange, Chain, Kind, Subject};
use gruntas_core::memory::{self as memory, Change, Context, Held, MAX_LIST, Memory, MemoryError, MemoryRefusal, Note, Scope};
use gruntas_core::store::{Pin, Reader, Refusal, Writer};
use gruntas_core::user_key::UserKeys;
use jiff::Timestamp;

const APP: &str = "github.com/acme/app";

fn now() -> Timestamp {
    "2026-12-31T10:00:00Z".parse().unwrap()
}

fn project() -> Scope {
    Scope::Project { key: APP.into() }
}

fn add(scope: Scope, text: &str) -> Change {
    Change::Add { scope, id: memory::new_id(), text: text.into() }
}

struct World {
    p: Person,
    reg: MemoryRegistry,
}

impl World {
    fn new(devices: &[&str]) -> World {
        World { p: Person::new("u_1", devices), reg: MemoryRegistry::new() }
    }
    fn writer(&self, name: &str) -> Writer<'_> {
        let d = self.p.device(name);
        Writer { device: d.id(), signing: &d.signing, keys: &self.p.keys, current_generation: self.p.chain.generation() }
    }
    fn reader(&self) -> Reader<'_> {
        Reader { keys: &self.p.keys, chain: &self.p.chain }
    }
    fn store(&self, name: &str) -> MemoryClient {
        self.reg.as_device(self.p.device(name).id())
    }
    /// `change` saved from `name` on top of `held`.
    fn save(&self, name: &str, held: Option<&Held>, change: &Change) -> Result<Held, MemoryError> {
        let (w, r) = (self.writer(name), self.reader());
        let cx = Context { person: &self.p.id, writer: &w, reader: &r, now: now() };
        memory::write(&self.store(name), held, change, &cx).map(|(h, _)| h)
    }
    fn read(&self, name: &str, held: Option<&Held>) -> Held {
        memory::read(&self.store(name), &self.p.id, held, &self.reader()).unwrap().unwrap()
    }
}

fn texts(m: &Memory, scope: &Scope) -> Vec<String> {
    let mut v: Vec<String> = m.notes(scope).iter().map(|n| n.text.clone()).collect();
    v.sort();
    v
}

/// R-MEM-1, D11: a note is one line of 1–300 characters with an id and the
/// time it was saved; anything else is refused with its own words.
#[test]
fn mem02_a_note_is_one_line_with_an_id_and_a_date() {
    let mut m = Memory::default();
    let a = m.apply(&add(Scope::Everywhere, "Answer in British English"), now()).unwrap();
    assert_eq!((a.note.date(), a.note.id.len()), ("2026-12-31", memory::ID_LEN));
    assert_eq!(a.note.line(), format!("{} 2026-12-31 Answer in British English", a.note.id));
    for (text, code) in [("", "note_length"), ("   ", "note_length"), ("two\nlines", "note_character"), ("bidi \u{202e}", "note_character")] {
        assert_eq!(m.apply(&add(Scope::Everywhere, text), now()).unwrap_err().code(), code, "{text:?}");
    }
    assert!(m.apply(&add(Scope::Everywhere, &"x".repeat(300)), now()).is_ok());
    assert_eq!(m.apply(&add(Scope::Everywhere, &"x".repeat(301)), now()).unwrap_err().to_string(), "A note is 1–300 characters; this one is 301.");
    assert_eq!(m.apply(&Change::Add { scope: Scope::Everywhere, id: a.note.id.clone(), text: "again".into() }, now()).unwrap_err().code(), "bad_note_id");
    assert_eq!(m.apply(&Change::Forget { id: "ffffffff".into() }, now()).unwrap_err().to_string(), "No note has id ffffffff.");
}

/// R-MEM-3: a save that takes a list past 8 KB, or the record past the
/// 256 KB a person record takes, is refused naming the ways to make room,
/// and nothing already saved is dropped.
#[test]
fn mem02_a_save_past_8_kb_a_list_or_256_kb_the_record_is_refused_naming_the_ways_to_make_room_and_nothing_is_dropped() {
    let mut m = Memory::default();
    let long = "y".repeat(280);
    while memory::loaded_size(m.notes(&project())) + 300 <= MAX_LIST {
        m.apply(&add(project(), &long), now()).unwrap();
    }
    let before = m.clone();
    let refused = m.apply(&add(project(), &long), now()).unwrap_err();
    assert!(matches!(&refused, MemoryRefusal::ListFull { scope, bytes } if *scope == project() && *bytes > MAX_LIST), "{refused:?}");
    let said = refused.to_string();
    assert!(said.starts_with(&format!("The list of {APP} would hold ")) && said.contains("over the 8 KB a list holds"), "{said}");
    for way in ["replace a note", "merge two notes", "forget one"] {
        assert!(said.contains(way), "{said} names {way}");
    }
    assert_eq!(m, before, "nothing saved is dropped");
    // Replacing a note with a longer one past the limit is refused too;
    // another list has room of its own.
    let first = m.notes(&project())[0].id.clone();
    while m.apply(&add(project(), "s"), now()).is_ok() {}
    let short = m.notes(&project()).last().unwrap().id.clone();
    assert_eq!(m.apply(&Change::Replace { id: short, text: "z".repeat(300) }, now()).unwrap_err().code(), "list_full");
    m.apply(&add(Scope::Everywhere, "Another list has room"), now()).unwrap();
    // Room made by forgetting: the save goes through.
    m.apply(&Change::Forget { id: first }, now()).unwrap();
    m.apply(&add(project(), &long), now()).unwrap();

    // The record: lists each within 8 KB, together past 256 KB.
    let mut big = Memory::default();
    let mut key = 0;
    let note = |i: usize| Note { id: format!("{i:08x}"), text: "w".repeat(280), saved: "2026-12-30T10:00:00Z".into() };
    let mut i = 0;
    while big.sealed_size() <= MAX_SEALED - 8 * 1024 {
        let list = big.projects.entry(format!("github.com/acme/p{key}")).or_default();
        list.push(note(i));
        i += 1;
        if memory::loaded_size(list) + 300 > MAX_LIST {
            key += 1;
        }
    }
    while big.apply(&add(Scope::Project { key: "github.com/acme/new".into() }, &"v".repeat(280)), now()).is_ok() {}
    let before = big.clone();
    let refused = big.apply(&add(Scope::Project { key: "github.com/acme/new".into() }, &"v".repeat(280)), now()).unwrap_err();
    if let MemoryRefusal::ListFull { .. } = refused {
        panic!("the new list filled before the record: {refused}");
    }
    assert!(matches!(refused, MemoryRefusal::RecordFull { bytes } if bytes > MAX_SEALED), "{refused:?}");
    assert!(refused.to_string().starts_with("Your memory would seal to ") && refused.to_string().contains("over the 256 KB it holds. Make room first: replace a note"), "{refused}");
    assert_eq!(big, before, "nothing saved is dropped");
    assert!(big.sealed_size() <= MAX_SEALED);
}

/// R-MEM-16, D7: the record seals, signs and opens; a rollback, a fork, a
/// broken chain, another person's, a stranger's signature or bytes changed
/// are refused.
#[test]
fn mem02_the_record_seals_signs_opens_and_holds_to_the_pins() {
    let w = World::new(&["laptop", "desk"]);
    let mut m = Memory::default();
    m.apply(&add(Scope::Everywhere, "one"), now()).unwrap();
    let seal = |m: &Memory, rev: u64, prev: Option<&Pin>| memory::seal(m, &w.p.id, rev, prev, &w.writer("laptop")).unwrap();
    let r1 = seal(&m, 1, None);
    assert_eq!(r1.len() % 1024, 0, "padded to a multiple of 1 KiB");
    let h1 = memory::open(&r1, 1, &w.p.id, None, &w.reader()).unwrap();
    assert_eq!((h1.memory.clone(), h1.signer), (m.clone(), w.p.device("laptop").id()));
    m.apply(&add(Scope::Everywhere, "two"), now()).unwrap();
    let r2 = seal(&m, 2, Some(&h1.pin));
    let h2 = memory::open(&r2, 2, &w.p.id, Some(&h1.pin), &w.reader()).unwrap();
    let code = |sealed: &[u8], rev: u64, pin: &Pin| memory::open(sealed, rev, &w.p.id, Some(pin), &w.reader()).unwrap_err().code();
    assert_eq!(code(&r1, 1, &h2.pin), "rollback");
    let other2 = seal(&Memory::default(), 2, Some(&h1.pin));
    assert_eq!(code(&other2, 2, &h2.pin), "fork");
    assert_eq!(code(&seal(&m, 3, Some(&Pin::of(2, &other2))), 3, &h2.pin), "broken_chain");
    assert!(memory::open(&seal(&m, 3, Some(&h2.pin)), 3, &w.p.id, Some(&h2.pin), &w.reader()).is_ok());
    assert!(memory::open(&r2, 3, &w.p.id, Some(&h1.pin), &w.reader()).is_err(), "served at another revision than signed");
    assert!(memory::open(&r1, 1, "u_2", None, &w.reader()).is_err(), "another person's");
    let mut flipped = r1.clone();
    let last = flipped.len() - 1;
    flipped[last] ^= 1;
    assert!(memory::open(&flipped, 1, &w.p.id, None, &w.reader()).is_err(), "bytes changed");
    let stranger = Person::new("u_1", &["laptop"]);
    let d = stranger.device("laptop");
    let forged = memory::seal(&m, &w.p.id, 1, None, &Writer { device: d.id(), signing: &d.signing, keys: &w.p.keys, current_generation: 1 }).unwrap();
    assert_eq!(memory::open(&forged, 1, &w.p.id, None, &w.reader()).unwrap_err().code(), "unlisted_signer");
    assert!(memory::open(&r1, 1, &w.p.id, None, &Reader { keys: &stranger.keys, chain: &stranger.chain }).is_err(), "another person's key opens nothing");
}

/// R-MEM-16: a record the registry withholds after one was pinned, or
/// serves older as newer, is refused (the caller keeps its copy).
#[test]
fn mem02_a_withheld_or_rolled_back_record_is_refused() {
    let w = World::new(&["laptop"]);
    let h1 = w.save("laptop", None, &add(Scope::Everywhere, "one")).unwrap();
    let r1 = w.reg.row(RecordKind::Memory).unwrap();
    let h2 = w.save("laptop", Some(&h1), &add(Scope::Everywhere, "two")).unwrap();
    assert_eq!(&w.read("laptop", Some(&h2)), &h2, "nothing newer: the one held");
    w.reg.set_row(RecordKind::Memory, Stored { revision: 3, ..r1 });
    assert!(matches!(memory::read(&w.store("laptop"), &w.p.id, Some(&h2), &w.reader()), Err(MemoryError::Refused(Refusal::Rollback { .. }))));
    struct Gone;
    impl RecordStore for Gone {
        fn put(&self, _: RecordKind, _: &[u8], _: u64, _: u64) -> Result<Stored, PutError> {
            unreachable!()
        }
        fn get(&self, _: RecordKind, _: u64) -> Result<Fetched, StoreRefusal> {
            Ok(Fetched::Absent)
        }
    }
    assert!(matches!(memory::read(&Gone, &w.p.id, Some(&h2), &w.reader()), Err(MemoryError::Refused(Refusal::Rollback { pinned: 2, got: 0 }))));
    assert!(matches!(memory::refresh(&Gone, &w.p.id, Some(&h2), Some(&w.writer("laptop")), &w.reader()), Err(MemoryError::Refused(Refusal::Rollback { pinned: 2, got: 0 }))));
}

/// R-MEM-13: two devices saving at once keep both notes; a replace and a
/// forget that meet a conflict read again and apply again; a second
/// conflict is reported, never written over.
#[test]
fn mem02_two_devices_saving_at_once_keep_both_notes_and_a_replace_and_a_forget_survive_a_conflict() {
    let w = World::new(&["laptop", "desk"]);
    let base = w.save("laptop", None, &add(project(), "Use pnpm")).unwrap();
    let pnpm = base.memory.notes(&project())[0].id.clone();
    let gone = w.save("laptop", Some(&base), &add(project(), "Ship on Fridays")).unwrap();
    let friday = gone.memory.notes(&project())[1].id.clone();
    // Both hold revision 2; the desk saves first, the laptop meets the
    // conflict and lands at 4 with both.
    w.save("desk", Some(&gone), &add(project(), "Desk's note")).unwrap();
    let both = w.save("laptop", Some(&gone), &add(project(), "Laptop's note")).unwrap();
    assert_eq!(both.revision, 4);
    assert_eq!(texts(&both.memory, &project()), ["Desk's note", "Laptop's note", "Ship on Fridays", "Use pnpm"]);
    // A replace and a forget from the laptop, each holding revision 4,
    // after the desk saved another.
    w.save("desk", Some(&both), &add(Scope::Everywhere, "Desk again")).unwrap();
    let replaced = w.save("laptop", Some(&both), &Change::Replace { id: pnpm.clone(), text: "Use pnpm, never npm".into() }).unwrap();
    assert_eq!(replaced.revision, 6);
    let desk_held = w.read("desk", None);
    w.save("desk", Some(&desk_held), &add(Scope::Everywhere, "Desk a third time")).unwrap();
    let forgot = w.save("laptop", Some(&replaced), &Change::Forget { id: friday.clone() }).unwrap();
    let last = w.read("desk", None);
    assert_eq!(last, forgot);
    assert_eq!(texts(&last.memory, &project()), ["Desk's note", "Laptop's note", "Use pnpm, never npm"]);
    assert_eq!(texts(&last.memory, &Scope::Everywhere), ["Desk a third time", "Desk again"]);
    assert_eq!(last.memory.forgotten, [friday]);

    struct Busy(MemoryRegistry, gruntas_core::e2e::DeviceId);
    impl RecordStore for Busy {
        fn put(&self, _: RecordKind, _: &[u8], _: u64, _: u64) -> Result<Stored, PutError> {
            Err(PutError::Conflict { stored: 9 })
        }
        fn get(&self, kind: RecordKind, known: u64) -> Result<Fetched, StoreRefusal> {
            self.0.as_device(self.1).get(kind, known)
        }
    }
    let (wl, r) = (w.writer("laptop"), w.reader());
    let cx = Context { person: &w.p.id, writer: &wl, reader: &r, now: now() };
    let busy = Busy(w.reg.clone(), w.p.device("laptop").id());
    assert!(matches!(memory::write(&busy, Some(&last), &add(project(), "x"), &cx), Err(MemoryError::Conflict { stored: 9 })));
    assert_eq!(w.read("desk", None), last, "nothing written");
}

/// The device list after `gone` is removed by `by`, and the keys the
/// devices that stay hold: the new generation and the links down to the
/// older ones.
fn removed(p: &Person, gone: &str, by: &str) -> (Chain, UserKeys) {
    let (d, by) = (p.device(gone), p.device(by));
    let subject = Subject { kind: Kind::Device, name: d.name.clone(), os: "linux".into(), device: d.key.public(), signing: d.signing.public() };
    let (chain, batch) = p.chain.batch(p.keys.newest(), vec![ChainChange::Remove(subject)], by.id(), &by.signing, 1_800_000_000).unwrap();
    assert!(chain.generation() > p.chain.generation(), "the removal rotates the key");
    (chain, UserKeys::new(batch.newest, batch.links).unwrap())
}

/// R-MEM-15, three devices: the studio is removed. Before, the laptop read
/// the studio's last note and the desk did not; the desk refreshes first,
/// writing its copy over the studio's write it never read; the laptop's
/// refresh then merges back what it had read. Both end with every note
/// either had read, sealed under the new key, which the studio cannot
/// open; a note forgotten before stays forgotten; and the laptop's keys
/// still open what was sealed under the older generation.
#[test]
fn mem02_three_devices_one_removed_the_next_refresh_seals_under_the_new_key_and_keeps_every_note_read() {
    let w = World::new(&["laptop", "desk", "studio"]);
    let laptop = w.save("laptop", None, &add(Scope::Everywhere, "laptop's")).unwrap();
    let forgotten = laptop.memory.everywhere[0].id.clone();
    let desk = w.save("desk", Some(&laptop), &add(project(), "desk's")).unwrap();
    let desk = w.save("desk", Some(&desk), &Change::Forget { id: forgotten.clone() }).unwrap();
    let laptop = w.read("laptop", Some(&laptop));
    let laptop = w.save("laptop", Some(&laptop), &add(project(), "laptop's second")).unwrap();
    let studio = w.read("studio", None);
    w.save("studio", Some(&studio), &add(project(), "studio's, read by the laptop")).unwrap();
    let laptop = w.read("laptop", Some(&laptop));
    w.save("studio", Some(&laptop), &add(project(), "studio's, read by no one")).unwrap();
    assert_eq!(laptop.signer, w.p.device("studio").id());
    let before = w.reg.row(RecordKind::Memory).unwrap();

    let (chain, keys) = removed(&w.p, "studio", "laptop");
    let after = Reader { keys: &keys, chain: &chain };
    // The keys that stay open what the older generation sealed: a removal
    // never locks a remaining device out of its own memory.
    assert!(memory::open(&before.sealed, before.revision, &w.p.id, None, &Reader { keys: &keys, chain: &w.p.chain }).is_ok());
    assert!(memory::stale(&desk, &after) && memory::stale(&laptop, &after));
    let writer = |name: &str| {
        let d = w.p.device(name);
        Writer { device: d.id(), signing: &d.signing, keys: &keys, current_generation: chain.generation() }
    };
    let refresh = |name: &str, held: &Held| memory::refresh(&w.store(name), &w.p.id, Some(held), Some(&writer(name)), &after).unwrap().held.unwrap();

    let desk = refresh("desk", &desk);
    assert_eq!(desk.generation, chain.generation(), "sealed under the new key");
    assert_eq!(texts(&desk.memory, &project()), ["desk's"], "the studio's write it never read is not taken");
    let laptop = refresh("laptop", &laptop);
    assert_eq!(laptop.generation, chain.generation());
    let all = ["desk's", "laptop's second", "studio's, read by the laptop"];
    assert_eq!(texts(&laptop.memory, &project()), all, "every note the laptop had read is back");
    assert!(laptop.memory.everywhere.is_empty() && laptop.memory.forgotten == std::slice::from_ref(&forgotten), "the forgotten one stays forgotten");
    let desk = refresh("desk", &desk);
    assert_eq!((texts(&desk.memory, &project()), desk.revision), (all.map(String::from).to_vec(), laptop.revision), "the desk reads them too, nothing more written");

    // The studio, holding only the older generation, opens no later version.
    let row = w.reg.row(RecordKind::Memory).unwrap();
    assert!(memory::open(&row.sealed, row.revision, &w.p.id, None, &w.reader()).is_err(), "the removed device cannot open it");
    assert!(memory::open(&row.sealed, row.revision, &w.p.id, None, &after).is_ok());
}

/// R-MEM-15: a removed device's last write that one remaining device read
/// and the other did not; the one that read it refreshes first: its copy is
/// sealed again unchanged, and the other takes it.
#[test]
fn mem02_after_a_removal_the_device_that_read_the_last_write_rewraps_it_and_the_other_takes_it() {
    let w = World::new(&["laptop", "desk", "studio"]);
    let desk = w.save("desk", None, &add(Scope::Everywhere, "desk's")).unwrap();
    let studio = w.read("studio", Some(&desk));
    w.save("studio", Some(&studio), &add(Scope::Everywhere, "studio's")).unwrap();
    let laptop = w.read("laptop", None);
    let (chain, keys) = removed(&w.p, "studio", "laptop");
    let after = Reader { keys: &keys, chain: &chain };
    let writer = |name: &str| {
        let d = w.p.device(name);
        Writer { device: d.id(), signing: &d.signing, keys: &keys, current_generation: chain.generation() }
    };
    let laptop = memory::refresh(&w.store("laptop"), &w.p.id, Some(&laptop), Some(&writer("laptop")), &after).unwrap().held.unwrap();
    assert_eq!((laptop.revision, laptop.generation, texts(&laptop.memory, &Scope::Everywhere)), (3, chain.generation(), vec!["desk's".to_string(), "studio's".to_string()]));
    let desk = memory::refresh(&w.store("desk"), &w.p.id, Some(&desk), Some(&writer("desk")), &after).unwrap().held.unwrap();
    assert_eq!(desk, laptop, "the desk takes the laptop's, writing nothing");
    // Read only (no writer): nothing is written.
    let fresh = memory::refresh(&w.store("desk"), &w.p.id, None, None, &after).unwrap().held.unwrap();
    assert_eq!(fresh.revision, 3);
}

/// Merging a copy from before a removal: a note it holds comes back, a
/// note forgotten since does not, and the later of two texts stays.
#[test]
fn mem02_merge_brings_back_what_was_read_and_never_what_was_forgotten() {
    let mut old = Memory::default();
    let a = old.apply(&add(Scope::Everywhere, "a"), now()).unwrap().note.id;
    let b = old.apply(&add(Scope::Everywhere, "b"), now()).unwrap().note.id;
    let c = old.apply(&add(project(), "c"), now()).unwrap().note.id;
    let mut new = old.clone();
    new.apply(&Change::Forget { id: a.clone() }, now()).unwrap();
    new.apply(&Change::Replace { id: b.clone(), text: "b, later".into() }, "2027-01-01T00:00:00Z".parse().unwrap()).unwrap();
    new.projects.clear();
    let merged = new.merge(&old);
    assert_eq!(texts(&merged, &Scope::Everywhere), ["b, later"]);
    assert_eq!(merged.notes(&project())[0].id, c, "the note lost to a rewrap is back in its list");
    assert_eq!(merged.forgotten, [a]);
    let mut forgot_old = old.clone();
    forgot_old.apply(&Change::Forget { id: c.clone() }, now()).unwrap();
    assert!(old.merge(&forgot_old).notes(&project()).is_empty(), "a forget the older copy holds is applied");
}

/// Review S2: a list or a record a merge left over its limit still takes a
/// forget and a replace with a shorter note, the ways the refusal names;
/// only a change that grows it is refused.
#[test]
fn mem02_over_its_limit_a_list_or_the_record_takes_a_forget_and_a_shorter_replace_and_refuses_only_growth() {
    let note = |i: usize, len: usize| Note { id: format!("{i:08x}"), text: "w".repeat(len), saved: "2026-12-30T10:00:00Z".into() };
    let mut m = Memory::default();
    m.projects.insert(APP.into(), (0..40).map(|i| note(i, 280)).collect());
    assert!(memory::loaded_size(m.notes(&project())) > MAX_LIST);
    assert_eq!(m.apply(&add(project(), "more"), now()).unwrap_err().code(), "list_full");
    assert_eq!(m.apply(&Change::Replace { id: note(0, 0).id, text: "z".repeat(290) }, now()).unwrap_err().code(), "list_full", "a longer note grows it");
    m.apply(&Change::Replace { id: note(0, 0).id, text: "shorter".into() }, now()).unwrap();
    m.apply(&Change::Forget { id: note(1, 0).id }, now()).unwrap();

    let mut big = Memory::default();
    for i in 0..1000 {
        big.projects.entry(format!("github.com/acme/p{}", i / 25)).or_default().push(note(1000 + i, 280));
    }
    assert!(big.sealed_size() > MAX_SEALED);
    assert_eq!(big.apply(&add(Scope::Everywhere, "more"), now()).unwrap_err().code(), "memory_full");
    big.apply(&Change::Replace { id: note(1000, 0).id, text: "shorter".into() }, now()).unwrap();
    big.apply(&Change::Forget { id: note(1001, 0).id }, now()).unwrap();
}

/// Many notes, ids from `from`, in lists of 25.
fn many(from: usize, count: usize) -> Memory {
    let mut m = Memory::default();
    for i in from..from + count {
        m.projects.entry(format!("github.com/acme/p{}", i / 25)).or_default().push(Note { id: format!("{i:08x}"), text: "w".repeat(280), saved: "2026-12-30T10:00:00Z".into() });
    }
    m
}

/// Review S2: after a removal, the desk's copy from before it merged into
/// what it reads would seal past 256 KB. The refresh does not wedge: the
/// record read is sealed again under the new key, and what did not fit is
/// set aside, not dropped.
#[test]
fn mem02_a_merge_that_would_not_seal_sets_notes_aside_and_the_refresh_goes_on() {
    let w = World::new(&["laptop", "desk", "studio"]);
    let (a, b) = (many(0, 450), many(10_000, 450));
    assert!(a.merge(&b).sealed_size() > MAX_SEALED && b.sealed_size() <= MAX_SEALED);
    let r1 = memory::seal(&a, &w.p.id, 1, None, &w.writer("laptop")).unwrap();
    w.store("laptop").put(RecordKind::Memory, &r1, 1, 0).unwrap();
    let desk = w.read("desk", None);
    let r2 = memory::seal(&b, &w.p.id, 2, Some(&desk.pin), &w.writer("laptop")).unwrap();
    w.store("laptop").put(RecordKind::Memory, &r2, 2, 1).unwrap();

    let (chain, keys) = removed(&w.p, "studio", "laptop");
    let after = Reader { keys: &keys, chain: &chain };
    let d = w.p.device("desk");
    let by = Writer { device: d.id(), signing: &d.signing, keys: &keys, current_generation: chain.generation() };
    let done = memory::refresh(&w.store("desk"), &w.p.id, Some(&desk), Some(&by), &after).unwrap();
    let held = done.held.unwrap();
    assert_eq!((held.revision, held.generation, &held.memory), (3, chain.generation(), &b), "the record read, sealed under the new key");
    let aside: usize = done.aside.projects.values().map(Vec::len).sum();
    assert_eq!(aside, 450, "every note the desk held that did not fit is set aside");
    // And the next refresh and a save go on.
    let again = memory::refresh(&w.store("desk"), &w.p.id, Some(&held), Some(&by), &after).unwrap();
    assert_eq!(again.held.as_ref(), Some(&held));
    let cx = Context { person: &w.p.id, writer: &by, reader: &after, now: now() };
    memory::write(&w.store("desk"), Some(&held), &Change::Forget { id: format!("{:08x}", 10_000) }, &cx).unwrap();
}

/// Review S3: a device whose signing key is not the one the list names for
/// it (its key lost and replaced) only reads: it writes nothing every other
/// device would refuse.
#[test]
fn mem02_a_device_whose_signing_key_the_list_does_not_name_only_reads() {
    let w = World::new(&["laptop", "desk", "studio"]);
    w.save("laptop", None, &add(Scope::Everywhere, "one")).unwrap();
    let desk = w.read("desk", None);
    let (chain, keys) = removed(&w.p, "studio", "laptop");
    let after = Reader { keys: &keys, chain: &chain };
    let wrong = gruntas_core::e2e::SigningKey::generate();
    let by = Writer { device: w.p.device("desk").id(), signing: &wrong, keys: &keys, current_generation: chain.generation() };
    let read = memory::refresh(&w.store("desk"), &w.p.id, Some(&desk), Some(&by), &after).unwrap().held.unwrap();
    assert_eq!(read.revision, 1, "nothing written");
    assert_eq!(w.reg.row(RecordKind::Memory).unwrap().revision, 1);
    let laptop = w.p.device("laptop");
    let ok = Writer { device: laptop.id(), signing: &laptop.signing, keys: &keys, current_generation: chain.generation() };
    let held = memory::refresh(&w.store("laptop"), &w.p.id, Some(&desk), Some(&ok), &after).unwrap().held.unwrap();
    assert_eq!(held.revision, 2, "a device with its listed key rewraps it");
}

/// Review M1: an older-generation record whose signature is forged (the
/// removed studio's id under another key) or whose signer the list never
/// held is refused: nothing is written over it, and the desk keeps its
/// last good copy.
#[test]
fn mem02_a_forged_old_generation_record_is_refused_never_written_over() {
    let w = World::new(&["laptop", "desk", "studio"]);
    w.save("laptop", None, &add(Scope::Everywhere, "A")).unwrap();
    let desk = w.read("desk", None);
    let (chain, keys) = removed(&w.p, "studio", "laptop");
    let after = Reader { keys: &keys, chain: &chain };
    let d = w.p.device("desk");
    let by = Writer { device: d.id(), signing: &d.signing, keys: &keys, current_generation: chain.generation() };
    let other = gruntas_core::e2e::SigningKey::generate();
    let stranger = Person::new("u_1", &["studio"]);
    let s = stranger.device("studio");
    for (what, device, signing) in [("the studio's id, another key", w.p.device("studio").id(), &other), ("an id the list never held", s.id(), &s.signing)] {
        let reg = MemoryRegistry::new();
        let row = w.reg.row(RecordKind::Memory).unwrap();
        reg.set_row(RecordKind::Memory, row);
        let forger = Writer { device, signing, keys: &w.p.keys, current_generation: w.p.chain.generation() };
        let forged = memory::seal(&Memory::default(), &w.p.id, 2, Some(&desk.pin), &forger).unwrap();
        reg.set_row(RecordKind::Memory, Stored { revision: 2, device: None, sealed: forged });
        let got = memory::refresh(&reg.as_device(d.id()), &w.p.id, Some(&desk), Some(&by), &after);
        assert!(matches!(got, Err(MemoryError::Refused(Refusal::BadSignature { .. } | Refusal::UnlistedSigner { .. }))), "{what}: {got:?}");
        assert_eq!(reg.row(RecordKind::Memory).unwrap().revision, 2, "{what}: nothing written over it");
    }
}
