//! MEM02's acceptance tests (the memory spec, D1, D2, D6, D7, D10, D11;
//! R-MEM-1 to R-MEM-3, R-MEM-12, R-MEM-13, R-MEM-15 to R-MEM-19): three
//! machines of one person against one stand-in registry
//! (gruntas-devregistry, which serves the `memory` person record and
//! misbehaves on it through `POST /_records/hostile`), each with its own
//! gruntas home, reaching the record through `sync::records::Registry` as
//! the CLI and the daemon do. The record's own rules are tested in
//! `gruntas-core/tests/memory.rs`; `gruntas memory`'s output in
//! `gruntas/src/cli/memory.rs`.

use gruntas_api::sync::ListPost;
use gruntas_api::Client;
use gruntas_client::assistant::{Fetched, PutError, RecordKind, RecordStore, StoreRefusal, Stored};
use gruntas_client::device_chain::{Chain, Change as ListChange, Kind, SignedEntry, Subject};
use gruntas_client::e2e::{hex, DeviceKey, DeviceSigner, SigningKey};
use gruntas_client::memory::{self as record, Change, MemoryError, Scope};
use gruntas_client::store::{Reader, Refusal};
use gruntas_client::user_key::UserKeys;
use gruntas_harness::sync::memory::{self as memory, Me};
use gruntas_harness::sync::records::Registry;
use std::cell::{Cell, RefCell};
use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;

const T0: u64 = 1_790_000_000;
const APP: &str = "github.com/acme/app";

/// One machine of the person's: its keys, its signed client, its own
/// gruntas home.
struct Node {
    name: &'static str,
    device: DeviceKey,
    signing: SigningKey,
    client: Client,
    home: PathBuf,
}

impl Drop for Node {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

/// The stand-in and the person's machines on their device list, with the
/// list and the user key as the machines that stay hold them.
struct Person {
    registry: gruntas_devregistry::Running,
    chain: Chain,
    keys: UserKeys,
    id: String,
    nodes: Vec<Node>,
}

fn subject(m: &Node) -> Subject {
    Subject { kind: Kind::Device, name: m.name.into(), os: "linux".into(), device: m.device.public(), signing: m.signing.public() }
}

fn entries(b: &[SignedEntry]) -> Vec<(String, String)> {
    b.iter().map(|e| (hex(&e.bytes), hex(&e.signatures_bytes()))).collect()
}

/// A machine of the person's, not yet on any list.
fn node(url: &str, test: &str, name: &'static str) -> Node {
    let (device, signing) = (DeviceKey::generate(), SigningKey::generate());
    let own = SigningKey::from_secret(&*signing.secret_bytes()).unwrap();
    let client = Client::new(url, &format!("krowk_sk_mem02#{name}")).signed_by(DeviceSigner::new(device.id(), own).shared());
    let home = std::env::temp_dir().join(format!("gruntas-mem02-{test}-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    Node { name, device, signing, client, home }
}

fn person(test: &str, names: &[&'static str]) -> Person {
    let registry = gruntas_devregistry::start(TcpListener::bind("127.0.0.1:0").unwrap(), gruntas_devregistry::Config::default()).unwrap();
    let url = format!("{}/v1", registry.url());
    let nodes: Vec<Node> = names.iter().map(|&name| node(&url, test, name)).collect();
    let a = &nodes[0];
    let (chain, start) = Chain::start(subject(a), &a.signing, None, T0).unwrap();
    a.client.init_device_list(&ListPost { entries: entries(&start.entries), links: Vec::new(), wraps: vec![(a.device.id().to_string(), hex(&start.newest.wrap_to(&a.device.public()).unwrap()))], start_over: false }).unwrap();
    let rest: Vec<ListChange> = nodes[1..].iter().map(|n| ListChange::Add(subject(n))).collect();
    let (chain, added) = chain.batch(&start.newest, rest, a.device.id(), &a.signing, T0 + 1).unwrap();
    if nodes.len() > 1 {
        let wraps = nodes[1..].iter().map(|n| (n.device.id().to_string(), hex(&added.newest.wrap_to(&n.device.public()).unwrap()))).collect();
        a.client.append_device_list(&ListPost { entries: entries(&added.entries), links: Vec::new(), wraps, start_over: false }).unwrap();
    }
    for n in &nodes[1..] {
        n.client.claim_key_device().unwrap();
    }
    let id = a.client.user_id().unwrap();
    Person { registry, chain, keys: UserKeys::new(added.newest, []).unwrap(), id, nodes }
}

impl Person {
    fn node(&self, name: &str) -> &Node {
        self.nodes.iter().find(|n| n.name == name).unwrap()
    }

    fn me<'a>(&'a self, n: &'a Node, store: &'a dyn RecordStore) -> Me<'a> {
        Me { store, user: &self.id, chain: &self.chain, keys: &self.keys, device: n.device.id(), signing: &n.signing, home: &n.home }
    }

    fn save(&self, at: &str, change: &Change) -> Result<String, MemoryError> {
        let n = self.node(at);
        self.save_through(at, &Registry(&n.client), change)
    }

    fn save_through(&self, at: &str, store: &dyn RecordStore, change: &Change) -> Result<String, MemoryError> {
        memory::save(&self.me(self.node(at), store), change).map(|a| a.note.id)
    }

    fn add(&self, at: &str, scope: Scope, text: &str) -> String {
        self.save(at, &Change::Add { scope, id: record::new_id(), text: text.into() }).unwrap()
    }

    /// `at`'s refresh, as its daemon runs it.
    fn refresh(&self, at: &str) -> memory::Current {
        let n = self.node(at);
        memory::refresh(&self.me(n, &Registry(&n.client)))
    }

    /// The notes `at`'s copy holds, sorted: what its sessions load.
    fn kept(&self, at: &str, key: Option<&str>) -> Vec<String> {
        let (everywhere, project) = memory::kept_lists(&self.node(at).home, &self.id, key);
        let mut all: Vec<String> = everywhere.into_iter().chain(project).map(|n| n.text).collect();
        all.sort();
        all
    }

    /// `gone` removed from the device list by `by`, posted to the stand-in:
    /// the new generation wrapped to the machines that stay, which hold it
    /// and the links down to the older ones from now on.
    fn remove(&mut self, gone: &str, by: &str) {
        let (g, b) = (self.node(gone), self.node(by));
        let (chain, batch) = self.chain.batch(self.keys.newest(), vec![ListChange::Remove(subject(g))], b.device.id(), &b.signing, T0 + 2).unwrap();
        assert!(chain.generation() > self.chain.generation(), "the removal rotates the key");
        let wraps = self.nodes.iter().filter(|n| n.name != gone).map(|n| (n.device.id().to_string(), hex(&batch.newest.wrap_to(&n.device.public()).unwrap()))).collect();
        b.client.append_device_list(&ListPost { entries: entries(&batch.entries), links: batch.links.iter().map(|l| hex(l)).collect(), wraps, start_over: false }).unwrap();
        self.keys = UserKeys::new(batch.newest, batch.links).unwrap();
        self.chain = chain;
    }

    /// A machine `name` added to the list by `by`, posted to the stand-in:
    /// the same generation, nothing rotated.
    fn add_node(&mut self, test: &str, name: &'static str, by: &str) {
        let n = node(&format!("{}/v1", self.registry.url()), test, name);
        let b = self.node(by);
        let (chain, batch) = self.chain.batch(self.keys.newest(), vec![ListChange::Add(subject(&n))], b.device.id(), &b.signing, T0 + 3).unwrap();
        assert_eq!(chain.generation(), self.chain.generation());
        b.client.append_device_list(&ListPost { entries: entries(&batch.entries), links: Vec::new(), wraps: vec![(n.device.id().to_string(), hex(&batch.newest.wrap_to(&n.device.public()).unwrap()))], start_over: false }).unwrap();
        n.client.claim_key_device().unwrap();
        self.chain = chain;
        self.nodes.push(n);
    }

    /// The stand-in told to misbehave on the memory record.
    fn hostile(&self, query: &str) {
        let addr = self.registry.url().trim_start_matches("http://").to_string();
        let mut conn = std::net::TcpStream::connect(addr).unwrap();
        write!(conn, "POST /_records/hostile?{query} HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        let mut answer = String::new();
        conn.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    }
}

fn project() -> Scope {
    Scope::Project { key: APP.into() }
}

/// The registry as `at` reaches it, with another machine's save landing
/// just before this one's first write: two saves at once, made in order.
struct Racing<'a> {
    registry: Registry<'a>,
    first: RefCell<Option<Box<dyn FnOnce() + 'a>>>,
    conflicts: Cell<u32>,
}

impl RecordStore for Racing<'_> {
    fn put(&self, kind: RecordKind, sealed: &[u8], revision: u64, replaces: u64) -> Result<Stored, PutError> {
        if let Some(other) = self.first.borrow_mut().take() {
            other();
        }
        let put = self.registry.put(kind, sealed, revision, replaces);
        if matches!(put, Err(PutError::Conflict { .. })) {
            self.conflicts.set(self.conflicts.get() + 1);
        }
        put
    }

    fn get(&self, kind: RecordKind, known: u64) -> Result<Fetched, StoreRefusal> {
        self.registry.get(kind, known)
    }
}

fn racing<'a>(client: &'a Client, first: Box<dyn FnOnce() + 'a>) -> Racing<'a> {
    Racing { registry: Registry(client), first: RefCell::new(Some(first)), conflicts: Cell::new(0) }
}

/// R-MEM-12, D6: a note saved on one machine is in the other's copy (what
/// its sessions load) after that machine's next refresh, and not before.
#[test]
fn mem02_a_note_added_on_one_device_is_in_the_others_copy_after_its_next_refresh() {
    let p = person("sync", &["laptop", "desk"]);
    assert!(p.refresh("desk").held.is_none(), "no memory yet");
    p.add("laptop", project(), "Use pnpm, never npm: the lockfile is pnpm's");
    p.add("laptop", Scope::Everywhere, "Answer in British English");
    assert!(p.kept("desk", Some(APP)).is_empty(), "nothing before the refresh");
    let c = p.refresh("desk");
    assert!(c.refused.is_none(), "{:?}", c.refused);
    assert_eq!(p.kept("desk", Some(APP)), ["Answer in British English", "Use pnpm, never npm: the lockfile is pnpm's"]);
    assert_eq!(p.kept("desk", Some("github.com/acme/other")), ["Answer in British English"], "another project has its own list");
    assert_eq!(p.kept("desk", None), ["Answer in British English"]);
    // The registry sees the envelope only: no note's text in its bytes.
    let row = Registry(&p.node("desk").client).get(RecordKind::Memory, 0).unwrap();
    let Fetched::Record(row) = row else { panic!("a record") };
    assert!(!String::from_utf8_lossy(&row.sealed).contains("pnpm"));
}

/// R-MEM-13: two machines saving at once keep both notes; a replace and a
/// forget meeting a conflict read again, apply again, and land.
#[test]
fn mem02_two_devices_saving_at_once_keep_both_notes_and_a_replace_and_a_forget_survive_a_conflict() {
    let p = person("conflict", &["laptop", "desk"]);
    let pnpm = p.add("laptop", project(), "Use pnpm");
    let fridays = p.add("laptop", project(), "Ship on Fridays");
    p.refresh("desk");

    let store = racing(&p.node("desk").client, Box::new(|| {
        p.add("laptop", project(), "The laptop's note");
    }));
    p.save_through("desk", &store, &Change::Add { scope: project(), id: record::new_id(), text: "The desk's note".into() }).unwrap();
    assert_eq!(store.conflicts.get(), 1, "one conflict, then the retry");

    let store = racing(&p.node("desk").client, Box::new(|| {
        p.add("laptop", Scope::Everywhere, "Another from the laptop");
    }));
    p.save_through("desk", &store, &Change::Replace { id: pnpm, text: "Use pnpm, never npm".into() }).unwrap();
    assert_eq!(store.conflicts.get(), 1);

    let store = racing(&p.node("desk").client, Box::new(|| {
        p.add("laptop", Scope::Everywhere, "A third from the laptop");
    }));
    p.save_through("desk", &store, &Change::Forget { id: fridays }).unwrap();
    assert_eq!(store.conflicts.get(), 1);

    p.refresh("laptop");
    let want = ["A third from the laptop", "Another from the laptop", "The desk's note", "The laptop's note", "Use pnpm, never npm"];
    assert_eq!(p.kept("laptop", Some(APP)), want);
    assert_eq!(p.kept("desk", Some(APP)), want);
    assert_eq!(memory::kept(&p.node("laptop").home, &p.id).unwrap().revision, memory::kept(&p.node("desk").home, &p.id).unwrap().revision, "one record on both");
}

/// R-MEM-19: a save that cannot reach the registry is refused, says why,
/// and leaves this machine's copy as it was: no offline queue.
#[test]
fn mem02_a_save_that_cannot_reach_the_registry_is_refused_says_why_and_leaves_the_copy_as_it_was() {
    let p = person("offline", &["laptop"]);
    p.add("laptop", Scope::Everywhere, "Saved while online");
    let n = p.node("laptop");
    let file = n.home.join(memory::FILE);
    let before = std::fs::read(&file).unwrap();
    // Nothing listens there.
    let gone = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", gone.local_addr().unwrap());
    drop(gone);
    let own = SigningKey::from_secret(&*n.signing.secret_bytes()).unwrap();
    let offline = Client::new(&url, "krowk_sk_mem02#laptop").signed_by(DeviceSigner::new(n.device.id(), own).shared());
    let refused = p.save_through("laptop", &Registry(&offline), &Change::Add { scope: Scope::Everywhere, id: record::new_id(), text: "Saved while offline".into() }).unwrap_err();
    assert!(matches!(refused, MemoryError::Store(_)), "{refused:?}");
    let said = refused.not_saved();
    assert!(said.starts_with("Not saved: the registry could not be reached"), "{said}");
    assert_eq!(std::fs::read(&file).unwrap(), before, "this machine's copy is as it was");
    assert_eq!(p.kept("laptop", None), ["Saved while online"]);
    assert_eq!(p.refresh("laptop").held.unwrap().revision, 1, "nothing was queued: the registry still has the one note");
}

/// R-MEM-15, three machines, one removed. Before it: the laptop read the
/// studio's last-but-one note, nobody its last. The desk refreshes first
/// and seals the record under the new key; the laptop's refresh brings
/// back what it had read; both end with every note either had read, and
/// the studio, holding only the older generation, opens no later version.
#[test]
fn mem02_three_devices_one_removed_the_next_refresh_seals_under_the_new_key_both_keep_every_note_read_and_the_removed_cannot_open_it() {
    let mut p = person("removal", &["laptop", "desk", "studio"]);
    p.add("laptop", project(), "The laptop's first");
    p.add("desk", project(), "The desk's");
    p.add("laptop", Scope::Everywhere, "The laptop's second");
    p.add("studio", project(), "The studio's, read by the laptop");
    p.refresh("laptop");
    p.add("studio", project(), "The studio's, read by no one");
    let studio_copy = std::fs::read(p.node("studio").home.join(memory::FILE)).unwrap();
    let old_keys = UserKeys::new(p.keys.newest().clone(), []).unwrap();
    let old_chain = p.chain.clone();

    p.remove("studio", "laptop");
    // Either may refresh first: the desk does here, the studio's write it
    // never read written over; the laptop then brings back what it read.
    for at in ["desk", "laptop"] {
        let c = p.refresh(at);
        assert!(c.refused.is_none(), "{at}: {:?}", c.refused);
        assert_eq!(c.held.as_ref().unwrap().generation, p.chain.generation(), "{at} sealed it under the new key");
    }
    p.refresh("desk");
    let every = ["The desk's", "The laptop's first", "The laptop's second", "The studio's, read by the laptop"];
    assert_eq!(p.kept("desk", Some(APP)), every);
    assert_eq!(p.kept("laptop", Some(APP)), every);

    // The next version: the machines that stay open it; the studio cannot.
    let Fetched::Record(row) = Registry(&p.node("desk").client).get(RecordKind::Memory, 0).unwrap() else { panic!("a record") };
    assert!(record::open(&row.sealed, row.revision, &p.id, None, &Reader { keys: &p.keys, chain: &p.chain }).is_ok());
    let refused = record::open(&row.sealed, row.revision, &p.id, None, &Reader { keys: &old_keys, chain: &old_chain }).unwrap_err();
    assert!(matches!(refused, Refusal::Unreadable(_)), "{refused:?}");
    // Its own refresh, on the list it last held: refused (by the registry,
    // or as unreadable), its copy as it was.
    let studio = p.node("studio");
    let c = memory::refresh(&Me { store: &Registry(&studio.client), user: &p.id, chain: &old_chain, keys: &old_keys, device: studio.device.id(), signing: &studio.signing, home: &studio.home });
    assert!(c.refused.is_some());
    assert_eq!(std::fs::read(studio.home.join(memory::FILE)).unwrap(), studio_copy);
}

/// R-MEM-16, D7: the stand-in rolling back and forking the memory record:
/// refused, the last good copy kept and still loaded, and a save over it
/// refused with why.
#[test]
fn mem02_a_rolled_back_forked_or_unverified_record_is_refused_and_the_last_good_copy_stays_in_use() {
    let p = person("hostile", &["laptop", "desk"]);
    p.hostile("act=record");
    p.add("desk", Scope::Everywhere, "One");
    p.refresh("laptop");
    p.add("desk", Scope::Everywhere, "Two");
    p.refresh("laptop");
    let kept_good = || {
        assert_eq!(p.kept("laptop", None), ["One", "Two"], "the last good copy");
        assert_eq!(memory::kept(&p.node("laptop").home, &p.id).unwrap().revision, 2);
    };

    // Rolled back: revision 1 served again, as itself and relabelled 3.
    for query in ["index=0", "index=0&revision=3"] {
        p.hostile(&format!("act=serve&kind=memory&{query}"));
        let c = p.refresh("laptop");
        assert!(matches!(c.refused, Some(MemoryError::Refused(Refusal::Rollback { pinned: 2, .. }))), "{query}: {:?}", c.refused);
        kept_good();
        let refused = p.save("laptop", &Change::Add { scope: Scope::Everywhere, id: record::new_id(), text: "Three".into() }).unwrap_err();
        assert!(refused.not_saved().starts_with("Not saved: the memory the registry serves is refused"), "{}", refused.not_saved());
        kept_good();
    }

    // Forked: the desk, its copy lost, writes a revision 2 of its own over
    // the rolled-back revision 1, which the laptop is served.
    p.hostile("act=serve&kind=memory&index=0");
    std::fs::remove_file(p.node("desk").home.join(memory::FILE)).unwrap();
    p.add("desk", Scope::Everywhere, "Somewhere else");
    p.hostile("act=serve&kind=memory&index=2");
    let c = p.refresh("laptop");
    assert!(matches!(c.refused, Some(MemoryError::Refused(Refusal::Fork { version: 2 }))), "{:?}", c.refused);
    kept_good();

    // Does not verify: bytes another person's key sealed, served as the
    // next revision.
    let stranger = person("stranger", &["laptop"]);
    stranger.add("laptop", Scope::Everywhere, "Not yours");
    let Fetched::Record(theirs) = Registry(&stranger.node("laptop").client).get(RecordKind::Memory, 0).unwrap() else { panic!("a record") };
    struct Serves(Vec<u8>);
    impl RecordStore for Serves {
        fn put(&self, _: RecordKind, _: &[u8], _: u64, _: u64) -> Result<Stored, PutError> {
            panic!("nothing is written over a record that does not verify")
        }
        fn get(&self, _: RecordKind, _: u64) -> Result<Fetched, StoreRefusal> {
            Ok(Fetched::Record(Stored { revision: 3, device: None, sealed: self.0.clone() }))
        }
    }
    let laptop = p.node("laptop");
    let c = memory::refresh(&p.me(laptop, &Serves(theirs.sealed)));
    assert!(matches!(c.refused, Some(MemoryError::Refused(_))), "{:?}", c.refused);
    kept_good();
}

/// A scratch directory of repositories and a daemon directory.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let root = std::env::temp_dir().join(format!("gruntas-mem02-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("daemon")).unwrap();
        Scratch(root.canonicalize().unwrap())
    }

    fn git(&self, dir: &Path, args: &[&str]) {
        std::fs::create_dir_all(dir).unwrap();
        let out = Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "init.defaultBranch=main", "-c", "protocol.file.allow=always"]).args(args).current_dir(dir).env("GIT_CONFIG_NOSYSTEM", "1").env_remove("GIT_DIR").env_remove("GIT_WORK_TREE").output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    fn repo(&self, at: &str, url: Option<&str>) -> PathBuf {
        let dir = self.0.join(at);
        self.git(&dir, &["init", "-q"]);
        self.git(&dir, &["commit", "-q", "--allow-empty", "-m", "first"]);
        if let Some(url) = url {
            self.git(&dir, &["remote", "add", "origin", url]);
        }
        dir
    }

    fn key(&self, dir: &Path) -> Option<String> {
        memory::project_key(&self.0.join("daemon"), dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// R-MEM-2: two clones and a worktree of one repository share a list, a
/// renamed repository keeps it, and a repository with no remote has a list
/// of its own that its clone does not share.
#[test]
fn mem02_two_clones_and_a_worktree_share_a_list_a_renamed_repository_keeps_it_and_one_with_no_remote_has_its_own() {
    let s = Scratch::new("keys");
    let first = s.repo("first/app", Some("git@github.com:acme/app.git"));
    let second = s.repo("second/app", Some("https://github.com/Acme/app"));
    s.git(&first, &["worktree", "add", "-q", "../app-worktree"]);
    let worktree = s.0.join("first/app-worktree");
    let key = s.key(&first);
    assert_eq!(key.as_deref(), Some(APP));
    assert_eq!(s.key(&second), key, "a second clone");
    assert_eq!(s.key(&worktree), key, "a worktree");
    std::fs::create_dir_all(first.join("sub/dir")).unwrap();
    assert_eq!(s.key(&first.join("sub/dir")), key, "anywhere inside it");

    // Renamed on the host: the remote now names another origin; the list
    // stays under the first.
    s.git(&first, &["remote", "set-url", "origin", "git@github.com:acme/application.git"]);
    assert_eq!(s.key(&first), key, "a renamed repository keeps its list");

    // No remote: a list of its own, and its clone's is another.
    let local = s.repo("scratch", None);
    let own = s.key(&local).expect("a local project has a list");
    assert!(own.starts_with("local:"), "{own}");
    assert_eq!(s.key(&local), Some(own.clone()), "stable");
    s.git(&s.0, &["clone", "-q", local.to_str().unwrap(), "scratch-clone"]);
    let clone = s.key(&s.0.join("scratch-clone"));
    assert_ne!(clone, Some(own.clone()), "its clone does not share it");
    assert_ne!(s.key(&s.repo("other", None)), Some(own), "another repository with no remote has its own");
    assert_eq!(s.key(&s.0), None, "outside a repository: none");
}

/// Review S1(a): a machine added a moment ago writes a note; a machine whose
/// list does not have it yet refuses that record, writes nothing over it,
/// and takes it once its list has caught up. The note survives.
#[test]
fn mem02_a_note_from_a_device_another_machines_list_lacks_yet_is_refused_never_written_over() {
    let mut p = person("added", &["laptop", "desk"]);
    p.add("laptop", Scope::Everywhere, "Before the new machine");
    p.refresh("desk");
    let behind = p.chain.clone();
    p.add_node("added", "studio", "laptop");
    p.add("studio", Scope::Everywhere, "From the new machine");
    let desk = p.node("desk");
    let c = memory::refresh(&Me { store: &Registry(&desk.client), user: &p.id, chain: &behind, keys: &p.keys, device: desk.device.id(), signing: &desk.signing, home: &desk.home });
    assert!(matches!(c.refused, Some(MemoryError::Refused(_))), "{:?}", c.refused);
    assert_eq!(p.kept("desk", None), ["Before the new machine"], "the last good copy");
    assert_eq!(memory::kept(&p.node("studio").home, &p.id).unwrap().revision, 2);
    let c = p.refresh("desk");
    assert!(c.refused.is_none(), "{:?}", c.refused);
    assert_eq!(p.kept("desk", None), ["Before the new machine", "From the new machine"], "its list caught up, the note is there");
    assert_eq!(c.held.unwrap().revision, 2, "nothing was written over it");
}

/// Review S1(b): a hostile registry replays a removed machine's genuine old
/// record, labelled past the pins. The studio wrote revision 1 (note A) and
/// was removed; the laptop and the desk sealed it again (2); the laptop
/// added X (3) and forgot A (4); the registry serves the studio's revision
/// 1 as 5. Neither machine writes over it or takes it: X stays, A stays
/// forgotten.
#[test]
fn mem02_a_removed_devices_old_record_replayed_past_the_pins_is_refused_and_nothing_is_lost() {
    let mut p = person("replay", &["laptop", "desk", "studio"]);
    p.hostile("act=record");
    let a = p.add("studio", Scope::Everywhere, "A, from the studio");
    p.refresh("laptop");
    p.refresh("desk");
    p.remove("studio", "laptop");
    assert_eq!(p.refresh("laptop").held.unwrap().revision, 2);
    assert_eq!(p.refresh("desk").held.unwrap().revision, 2);
    p.add("laptop", Scope::Everywhere, "X, from the laptop");
    p.save("laptop", &Change::Forget { id: a }).unwrap();
    p.hostile("act=serve&kind=memory&index=0&revision=5");
    for at in ["desk", "laptop"] {
        let c = p.refresh(at);
        assert!(matches!(c.refused, Some(MemoryError::Refused(_))), "{at}: {:?}", c.refused);
    }
    let Fetched::Record(row) = Registry(&p.node("laptop").client).get(RecordKind::Memory, 0).unwrap() else { panic!("a record") };
    assert_eq!(row.revision, 5, "nothing written over the replay");
    assert_eq!(p.kept("laptop", None), ["X, from the laptop"], "X kept, A still forgotten");
    assert_eq!(p.kept("desk", None), ["A, from the studio"], "the desk keeps its last good copy");
}
