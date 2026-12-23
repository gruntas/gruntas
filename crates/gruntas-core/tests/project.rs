//! The Project record and the ledger record (projects spec PJ01; D7, D9,
//! D21; R-PRJ-7, R-PRJ-19): the shared vectors every implementation opens
//! alike (`fixtures/project_vectors.json`).
//!
//! The vectors are a person's device list (alpha and bravo), their user
//! key, their id key, and sealed records each with what opening it gives:
//! a body, or a refusal's code. Ids are checked byte for byte; a sealed
//! record is random per seal, so it is checked by opening it.
//! `UPDATE=1 cargo test -p gruntas-core --test project` writes the file
//! again.
//!
//! Under `make wasm-test` the vectors run in WebAssembly too, against the
//! core as the browser links it.

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

use gruntas_core::device_chain::{Chain, SignedEntry};
use gruntas_core::e2e::{self, DeviceId};
use gruntas_core::store::id_key::ProjectId;
use gruntas_core::store::ledger::{self, LedgerProject};
use gruntas_core::store::project;
use gruntas_core::store::{IdKey, Kind, Pin, Reader, RecordId, Stored};
use gruntas_core::user_key::{UserKey, UserKeys};
use serde_json::{Value, json};

const VECTORS: &str = include_str!("fixtures/project_vectors.json");

fn vectors() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

fn unhex(v: &Value) -> Vec<u8> {
    e2e::unhex(v.as_str().unwrap()).unwrap()
}

fn id(v: &Value) -> RecordId {
    RecordId::parse(v.as_str().unwrap()).unwrap()
}

struct World {
    chain: Chain,
    keys: UserKeys,
    ids: IdKey,
}

impl World {
    fn from(v: &Value) -> World {
        let entries: Vec<SignedEntry> = v["chain"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| SignedEntry::from_parts(unhex(&e["bytes"]), &unhex(&e["signatures"])).unwrap())
            .collect();
        let chain = Chain::verify(&entries, None).unwrap();
        let k = &v["userKeys"];
        let newest = UserKey::from_bytes(
            k["generation"].as_u64().unwrap() as u32,
            unhex(&k["key"]).try_into().unwrap(),
        )
        .unwrap();
        let keys = UserKeys::new(newest, k["wraps"].as_array().unwrap().iter().map(unhex)).unwrap();
        World {
            chain,
            keys,
            ids: IdKey::from_bytes(unhex(&v["idKey"]).try_into().unwrap()),
        }
    }

    fn reader(&self) -> Reader<'_> {
        Reader {
            keys: &self.keys,
            chain: &self.chain,
        }
    }
}

fn stored(r: &Value) -> Stored {
    let kind: Kind = serde_json::from_value(r["kind"].clone()).unwrap();
    Stored {
        id: id(&r["id"]),
        kind,
        version: r["version"].as_u64().unwrap(),
        sealed: unhex(&r["sealed"]),
    }
}

fn pin(p: &Value) -> Option<Pin> {
    (!p.is_null()).then(|| Pin {
        version: p["version"].as_u64().unwrap(),
        hash: unhex(&p["hash"]).try_into().unwrap(),
    })
}

/// Opens a vector's record as its kind's own reader does, giving the
/// body as signed or the refusal's code.
fn open(w: &World, c: &Value) -> Result<String, String> {
    let s = stored(c);
    let p = pin(&c["pin"]);
    match s.kind {
        Kind::Project => project::open_project(&s, p.as_ref(), &w.ids, &w.reader())
            .map(|(_, o)| o.body)
            .map_err(|r| r.code().to_string()),
        Kind::Ledger => ledger::open_ledger(&s, p.as_ref(), &w.ids, &w.reader())
            .map(|(_, o)| o.body)
            .map_err(|r| r.code().to_string()),
        k => panic!("{k:?} is not a projects vector"),
    }
}

/// PJ01: every vector opens with its body, or is refused with its own
/// reason — among them a rolled-back and a forked Project record, and one
/// sealed to another person, each with a distinct code.
#[test]
fn pj01_every_project_and_ledger_vector_opens_or_is_refused_with_its_own_reason() {
    let v = vectors();
    let w = World::from(&v);
    let mut codes = std::collections::BTreeMap::new();
    for c in v["records"].as_array().unwrap() {
        match (&c["expect"]["refused"], open(&w, c)) {
            (Value::Null, Ok(body)) => {
                assert_eq!(body, c["expect"]["body"].as_str().unwrap(), "{}", c["case"])
            }
            (Value::String(code), Err(got)) => {
                assert_eq!(&got, code, "{}", c["case"]);
                codes.insert(c["case"].as_str().unwrap().to_string(), got);
            }
            (want, got) => panic!("{}: wanted {want}, got {got:?}", c["case"]),
        }
    }
    let code = |case: &str| {
        codes
            .get(case)
            .unwrap_or_else(|| panic!("no vector {case}"))
            .clone()
    };
    let (rollback, fork, other) = (
        code("a rolled-back project record is refused"),
        code("a forked project record is refused"),
        code("another person's project record is refused"),
    );
    assert_eq!((rollback.as_str(), fork.as_str()), ("rollback", "fork"));
    assert!(
        other != rollback && other != fork,
        "another person's record is refused for a reason of its own: {other}"
    );
}

/// PJ01: the ids are the vectors' byte for byte: the Project record's by
/// its project, the ledger's by device, project and day, an unattributed
/// day apart from every project's.
#[test]
fn pj01_ids_are_the_vectors_byte_for_byte() {
    let v = vectors();
    let w = World::from(&v);
    let ids = &v["ids"];
    let device = DeviceId(unhex(&ids["device"]).try_into().unwrap());
    let project = w.ids.canonical_project(ids["origin"].as_str().unwrap());
    assert_eq!(e2e::hex(&project.0), ids["project"].as_str().unwrap());
    assert_eq!(w.ids.project_record(&project), id(&ids["projectRecordId"]));
    assert_eq!(
        w.ids.ledger(
            &device,
            &LedgerProject::Project(project),
            ids["day"].as_str().unwrap()
        ),
        id(&ids["ledgerId"])
    );
    assert_eq!(
        w.ids.ledger(
            &device,
            &LedgerProject::Unattributed,
            ids["day"].as_str().unwrap()
        ),
        id(&ids["unattributedId"])
    );
    assert_ne!(
        w.ids.project_record(&project),
        w.ids.list(&project, ""),
        "a project's record is not a list of it"
    );
}

/// PJ01: a record written by a later build keeps the fields it added
/// when this build rewrites it, so a rename here never drops them.
#[test]
fn pj01_a_later_builds_fields_survive_a_rewrite_here() {
    let v = vectors();
    let w = World::from(&v);
    let c = v["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["case"] == "a project record from a later build opens with the fields it added")
        .unwrap();
    let (mut r, _) = project::open_project(&stored(c), None, &w.ids, &w.reader()).unwrap();
    r.name = "renamed here".into();
    let again: Value = serde_json::to_value(&r).unwrap();
    assert_eq!(again["restricted"], json!({"cluster": "acme/design"}));
    assert_eq!(again["repos"][0]["label"], json!("web"));
    assert_eq!(again["scope"], json!({"kind": "personal", "epoch": 3}));
    assert_eq!(again["name"], "renamed here");
}

/// PJ01: the bodies' bounds and the ledger's 90 days.
#[test]
fn pj01_bounds_and_retention() {
    let rec = |alias: &str| project::ProjectRecord {
        id: "ab".repeat(32),
        name: "gruntas".into(),
        alias: alias.into(),
        cluster: None,
        scope: project::Scope::personal(),
        repos: vec![project::Repo {
            origins: vec!["github.com/trip1/gruntas".into()],
            path: None,
            extra: Default::default(),
        }],
        extra: Default::default(),
    };
    assert_eq!(rec("gruntas").check(), Ok(()));
    for bad in ["", "local", "Gruntas", "grun tas", "g/x"] {
        assert!(rec(bad).check().is_err(), "alias {bad:?}");
    }
    let mut twice = rec("gruntas");
    twice.repos.push(project::Repo {
        origins: vec!["github.com/trip1/gruntas".into()],
        path: None,
        extra: Default::default(),
    });
    assert!(
        twice.check().unwrap_err().contains("held twice"),
        "an origin is in one repository of a project (D14)"
    );
    let mut scoped = rec("gruntas");
    scoped.repos[0].path = Some("packages/web".into());
    assert!(scoped.check().is_err(), "path scopes are reserved (D16)");
    let mut shared = rec("gruntas");
    shared.scope = project::Scope::workspace("ws_acme");
    assert_eq!(shared.check(), Ok(()));
    shared.scope.workspace = None;
    assert!(shared.check().is_err(), "a workspace's project names it");
    let mut later = rec("gruntas");
    later.scope = project::Scope {
        kind: "someday".into(),
        workspace: None,
        extra: Default::default(),
    };
    assert_eq!(
        later.check(),
        Ok(()),
        "a scope a later build adds is kept, not refused"
    );
    later.scope.kind = "Personal".into();
    assert!(
        later.check().is_err(),
        "a misspelt kind of this build's is refused"
    );
    later.scope = project::Scope {
        kind: "someday".into(),
        workspace: Some("bad\u{7}".into()),
        extra: Default::default(),
    };
    assert!(
        later.check().is_err(),
        "a workspace is bounded whatever the kind"
    );
    let mut clustered = rec("gruntas");
    clustered.cluster = Some("acme/design".into());
    assert_eq!(clustered.check(), Ok(()));
    clustered.cluster = Some("design".into());
    assert!(clustered.check().is_err());

    let cost = |m: &str| ledger::Cost {
        account: "claude:work".into(),
        model: m.into(),
        input_tokens: 1,
        output_tokens: 1,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        usd_micros: 1,
    };
    let day = |cost: Vec<ledger::Cost>| ledger::LedgerRecord {
        device: "11".repeat(16),
        project: LedgerProject::Unattributed,
        day: "2026-12-12".into(),
        written_at: "2026-12-12T00:00:00Z".into(),
        activity: ledger::Activity::default(),
        cost,
    };
    assert_eq!(day(vec![cost("a"), cost("b")]).check(), Ok(()));
    assert!(
        day(vec![cost("a"), cost("a")])
            .check()
            .unwrap_err()
            .contains("two cost lines"),
        "one line per account and model"
    );
    assert!(
        !ledger::expired("2026-09-13", "2026-12-12"),
        "90 days old is kept"
    );
    assert!(
        ledger::expired("2026-09-12", "2026-12-12"),
        "91 days old is deleted"
    );
    assert!(ledger::expired("not a day", "2026-12-12"));
    assert_eq!(
        ledger::day_of("2026-12-12T23:59:59Z".parse().unwrap()),
        "2026-12-12"
    );
    assert_eq!(
        ledger::day_of("2026-12-13T00:00:00+02:00".parse().unwrap()),
        "2026-12-12",
        "the UTC day"
    );
    let _ = ProjectId([0; 32]);
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;
    use gruntas_core::device_chain::{Change, Kind as DeviceKind, Subject};
    use gruntas_core::e2e::SigningKey;
    use gruntas_core::store::ledger::{Activity, Cost, LedgerRecord};
    use gruntas_core::store::project::{ProjectRecord, Repo, Scope};
    use gruntas_core::store::{self, Writer};

    /// Writes `fixtures/project_vectors.json` when `UPDATE=1`; otherwise
    /// checks that what this build derives deterministically — the ids,
    /// the cases and what each expects — is what the file holds.
    #[test]
    fn pj01_the_vectors_file_is_current() {
        let fresh = generate();
        if std::env::var("UPDATE").as_deref() == Ok("1") {
            let path = concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/project_vectors.json"
            );
            std::fs::write(path, serde_json::to_string_pretty(&fresh).unwrap() + "\n").unwrap();
            return;
        }
        let on_file = vectors();
        let w = World::from(&on_file);
        assert_eq!(
            deterministic(&w.ids),
            on_file["ids"],
            "run UPDATE=1 cargo test -p gruntas-core --test project"
        );
        let cases = |v: &Value| {
            v["records"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| (c["case"].clone(), c["expect"]["refused"].clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            cases(&fresh),
            cases(&on_file),
            "run UPDATE=1 cargo test -p gruntas-core --test project"
        );
    }

    /// A seal that bypasses a kind's own checks, for a vector that must
    /// carry what the writer would refuse.
    #[test]
    fn pj01_a_writer_refuses_what_a_reader_would() {
        let g = Gen::new();
        let mut r = g.project("gruntas");
        r.repos[0].path = Some("packages/web".into());
        assert!(project::seal_project(&r, 1, None, &g.ids, &g.writer(&g.alpha)).is_err());
        let mut l = g.ledger(&g.alpha, LedgerProject::Unattributed);
        l.device = g.bravo.id().to_string();
        assert!(
            ledger::seal_ledger(&l, 1, None, &g.ids, &g.writer(&g.alpha)).is_err(),
            "a ledger record is its own device's"
        );
    }

    const T: u64 = 1_790_000_000;
    const ORIGIN: &str = "github.com/trip1/gruntas";
    const DAY: &str = "2026-12-12";

    struct Dev {
        name: &'static str,
        key: e2e::DeviceKey,
        signing: SigningKey,
    }

    impl Dev {
        fn new(name: &'static str) -> Dev {
            Dev {
                name,
                key: e2e::DeviceKey::generate(),
                signing: SigningKey::generate(),
            }
        }
        fn subject(&self) -> Subject {
            Subject {
                kind: DeviceKind::Device,
                name: self.name.into(),
                os: "linux".into(),
                device: self.key.public(),
                signing: self.signing.public(),
            }
        }
        fn id(&self) -> DeviceId {
            self.key.id()
        }
    }

    struct Gen {
        alpha: Dev,
        bravo: Dev,
        chain: Chain,
        entries: Vec<SignedEntry>,
        keys: UserKeys,
        ids: IdKey,
    }

    impl Gen {
        fn new() -> Gen {
            let (alpha, bravo) = (Dev::new("alpha"), Dev::new("bravo"));
            let (chain, start) = Chain::start(alpha.subject(), &alpha.signing, None, T).unwrap();
            let mut entries = start.entries.clone();
            let (chain, added) = chain
                .batch(
                    &start.newest,
                    vec![Change::Add(bravo.subject())],
                    alpha.id(),
                    &alpha.signing,
                    T + 1,
                )
                .unwrap();
            entries.extend(added.entries);
            Gen {
                alpha,
                bravo,
                chain,
                entries,
                keys: UserKeys::new(start.newest, []).unwrap(),
                ids: IdKey::mint(),
            }
        }

        fn writer<'a>(&'a self, d: &'a Dev) -> Writer<'a> {
            Writer {
                device: d.id(),
                signing: &d.signing,
                keys: &self.keys,
                current_generation: self.chain.generation(),
            }
        }

        fn project(&self, alias: &str) -> ProjectRecord {
            let id = self.ids.canonical_project(ORIGIN);
            ProjectRecord {
                id: e2e::hex(&id.0),
                name: "gruntas".into(),
                alias: alias.into(),
                cluster: None,
                scope: Scope::personal(),
                repos: vec![Repo {
                    origins: vec![ORIGIN.into(), "github-work/trip1/gruntas".into()],
                    path: None,
                    extra: Default::default(),
                }],
                extra: Default::default(),
            }
        }

        fn ledger(&self, by: &Dev, project: LedgerProject) -> LedgerRecord {
            LedgerRecord {
                device: by.id().to_string(),
                project,
                day: DAY.into(),
                written_at: "2026-12-12T09:15:00Z".into(),
                activity: Activity {
                    sessions: 3,
                    turns: 41,
                    active_minutes: 97,
                },
                cost: vec![Cost {
                    account: "claude:work".into(),
                    model: "claude-opus-5-5".into(),
                    input_tokens: 120_000,
                    output_tokens: 18_000,
                    cache_read_tokens: 900_000,
                    cache_write_tokens: 40_000,
                    usd_micros: 4_210_000,
                }],
            }
        }
    }

    fn deterministic(ids: &IdKey) -> Value {
        let device = DeviceId([0x11; 16]);
        let project = ids.canonical_project(ORIGIN);
        json!({
            "device": device.to_string(), "origin": ORIGIN, "day": DAY, "project": e2e::hex(&project.0),
            "projectRecordId": ids.project_record(&project).to_string(),
            "ledgerId": ids.ledger(&device, &LedgerProject::Project(project), DAY).to_string(),
            "unattributedId": ids.ledger(&device, &LedgerProject::Unattributed, DAY).to_string(),
        })
    }

    fn rec(
        case: &str,
        kind: Kind,
        id: RecordId,
        version: u64,
        sealed: &[u8],
        pin: Option<Pin>,
        expect: Value,
    ) -> Value {
        json!({"case": case, "kind": kind, "id": id.to_string(), "version": version, "sealed": e2e::hex(sealed), "pin": pin.map(|p| json!({"version": p.version, "hash": e2e::hex(&p.hash)})), "expect": expect})
    }

    fn body<T: serde::Serialize>(t: &T) -> String {
        serde_json::to_string(t).unwrap()
    }

    fn generate() -> Value {
        let g = Gen::new();
        let other = Gen::new();
        let project = g.ids.canonical_project(ORIGIN);
        let (r1, r2) = (
            g.project("gruntas"),
            ProjectRecord {
                name: "Gruntas".into(),
                ..g.project("gruntas")
            },
        );
        let (pid, v1) = project::seal_project(&r1, 1, None, &g.ids, &g.writer(&g.alpha)).unwrap();
        let (_, v2) =
            project::seal_project(&r2, 2, Some(&v1.bytes), &g.ids, &g.writer(&g.bravo)).unwrap();
        let fork = ProjectRecord {
            alias: "gruntas-fork".into(),
            ..g.project("gruntas")
        };
        let (_, v2_fork) =
            project::seal_project(&fork, 2, Some(&v1.bytes), &g.ids, &g.writer(&g.alpha)).unwrap();
        // Their own record of the same repository, written where the registry
        // could serve it to this person: under this person's id for it.
        let theirs = other.project("gruntas");
        let other_person = store::seal(
            &store::Write {
                kind: Kind::Project,
                id: pid,
                version: 1,
                previous: None,
                body: body(&theirs).as_bytes(),
            },
            &other.writer(&other.alpha),
        )
        .unwrap();
        let elsewhere = g.ids.canonical_project("github.com/trip1/elsewhere");
        let moved = store::seal(
            &store::Write {
                kind: Kind::Project,
                id: g.ids.project_record(&elsewhere),
                version: 1,
                previous: None,
                body: body(&r1).as_bytes(),
            },
            &g.writer(&g.alpha),
        )
        .unwrap();
        let scoped = {
            let mut r = g.project("gruntas");
            r.repos[0].path = Some("packages/web".into());
            r
        };
        let scoped_sealed = store::seal(
            &store::Write {
                kind: Kind::Project,
                id: pid,
                version: 1,
                previous: None,
                body: body(&scoped).as_bytes(),
            },
            &g.writer(&g.alpha),
        )
        .unwrap();

        let (_, v3_unchained) = project::seal_project(
            &ProjectRecord {
                name: "gruntas 3".into(),
                ..g.project("gruntas")
            },
            3,
            Some(&v1.bytes),
            &g.ids,
            &g.writer(&g.alpha),
        )
        .unwrap();
        let unrooted = ProjectRecord {
            repos: vec![Repo {
                origins: vec!["github.com/someone/else".into()],
                path: None,
                extra: Default::default(),
            }],
            ..g.project("gruntas")
        };
        let unrooted_sealed = store::seal(
            &store::Write {
                kind: Kind::Project,
                id: pid,
                version: 1,
                previous: None,
                body: body(&unrooted).as_bytes(),
            },
            &g.writer(&g.alpha),
        )
        .unwrap();
        let newer = {
            let mut b: Value = serde_json::to_value(&r1).unwrap();
            b["restricted"] = json!({"cluster": "acme/design"});
            b["repos"][0]["label"] = json!("web");
            b["scope"]["epoch"] = json!(3);
            b.to_string()
        };
        let newer_sealed = store::seal(
            &store::Write {
                kind: Kind::Project,
                id: pid,
                version: 1,
                previous: None,
                body: newer.as_bytes(),
            },
            &g.writer(&g.alpha),
        )
        .unwrap();

        // A workspace's project, and a scope a later build added: neither is
        // keyed under the person's id key, so neither lists its id's origin.
        let shared = ProjectRecord {
            scope: Scope::workspace("ws_acme"),
            repos: vec![Repo {
                origins: vec!["github.com/acme/app".into()],
                path: None,
                extra: Default::default(),
            }],
            ..g.project("gruntas")
        };
        let shared_sealed = store::seal(
            &store::Write {
                kind: Kind::Project,
                id: pid,
                version: 1,
                previous: None,
                body: body(&shared).as_bytes(),
            },
            &g.writer(&g.alpha),
        )
        .unwrap();
        let someday = ProjectRecord {
            scope: Scope {
                kind: "someday".into(),
                workspace: None,
                extra: Default::default(),
            },
            ..shared.clone()
        };
        let someday_sealed = store::seal(
            &store::Write {
                kind: Kind::Project,
                id: pid,
                version: 1,
                previous: None,
                body: body(&someday).as_bytes(),
            },
            &g.writer(&g.alpha),
        )
        .unwrap();

        let l = g.ledger(&g.alpha, LedgerProject::Project(project));
        let (lid, l1) = ledger::seal_ledger(&l, 1, None, &g.ids, &g.writer(&g.alpha)).unwrap();
        let l_later = LedgerRecord {
            written_at: "2026-12-12T09:30:00Z".into(),
            activity: Activity {
                sessions: 3,
                turns: 44,
                active_minutes: 104,
            },
            ..l.clone()
        };
        let (_, l2) =
            ledger::seal_ledger(&l_later, 2, Some(&l1.bytes), &g.ids, &g.writer(&g.alpha)).unwrap();
        let un = g.ledger(&g.bravo, LedgerProject::Unattributed);
        let (uid, u1) = ledger::seal_ledger(&un, 1, None, &g.ids, &g.writer(&g.bravo)).unwrap();
        let impostor = store::seal(
            &store::Write {
                kind: Kind::Ledger,
                id: lid,
                version: 1,
                previous: None,
                body: body(&l).as_bytes(),
            },
            &g.writer(&g.bravo),
        )
        .unwrap();
        let other_project = LedgerRecord {
            project: LedgerProject::Project(elsewhere),
            ..l.clone()
        };
        let wrong_project = store::seal(
            &store::Write {
                kind: Kind::Ledger,
                id: lid,
                version: 1,
                previous: None,
                body: body(&other_project).as_bytes(),
            },
            &g.writer(&g.alpha),
        )
        .unwrap();
        let other_day = LedgerRecord {
            day: "2026-12-11".into(),
            ..l.clone()
        };
        let wrong_day = store::seal(
            &store::Write {
                kind: Kind::Ledger,
                id: lid,
                version: 1,
                previous: None,
                body: body(&other_day).as_bytes(),
            },
            &g.writer(&g.alpha),
        )
        .unwrap();

        let ok = |b: String| json!({"body": b});
        let refused = |c: &str| json!({"refused": c});
        let records = vec![
            rec(
                "a project record opens",
                Kind::Project,
                pid,
                1,
                &v1.bytes,
                None,
                ok(body(&r1)),
            ),
            rec(
                "a renamed project record chains from the pinned one",
                Kind::Project,
                pid,
                2,
                &v2.bytes,
                Some(v1.pin),
                ok(body(&r2)),
            ),
            rec(
                "a rolled-back project record is refused",
                Kind::Project,
                pid,
                1,
                &v1.bytes,
                Some(v2.pin),
                refused("rollback"),
            ),
            rec(
                "a forked project record is refused",
                Kind::Project,
                pid,
                2,
                &v2_fork.bytes,
                Some(v2.pin),
                refused("fork"),
            ),
            rec(
                "another person's project record is refused",
                Kind::Project,
                pid,
                1,
                &other_person.bytes,
                None,
                refused("record_unreadable"),
            ),
            rec(
                "a project record moved to another project's id is refused",
                Kind::Project,
                g.ids.project_record(&elsewhere),
                1,
                &moved.bytes,
                None,
                refused("record_unreadable"),
            ),
            rec(
                "a project record whose version 3 does not chain from the pinned version 2 is refused",
                Kind::Project,
                pid,
                3,
                &v3_unchained.bytes,
                Some(v2.pin),
                refused("broken_chain"),
            ),
            rec(
                "a personal project record listing no origin its id derives from is refused",
                Kind::Project,
                pid,
                1,
                &unrooted_sealed.bytes,
                None,
                refused("record_unreadable"),
            ),
            rec(
                "a project record from a later build opens with the fields it added",
                Kind::Project,
                pid,
                1,
                &newer_sealed.bytes,
                None,
                ok(newer.clone()),
            ),
            rec(
                "a workspace's project record opens without listing its id's origin",
                Kind::Project,
                pid,
                1,
                &shared_sealed.bytes,
                None,
                ok(body(&shared)),
            ),
            rec(
                "a project record with a later build's scope kind opens as read",
                Kind::Project,
                pid,
                1,
                &someday_sealed.bytes,
                None,
                ok(body(&someday)),
            ),
            rec(
                "a project record with a path scope is refused",
                Kind::Project,
                pid,
                1,
                &scoped_sealed.bytes,
                None,
                refused("record_unreadable"),
            ),
            rec(
                "a ledger record opens",
                Kind::Ledger,
                lid,
                1,
                &l1.bytes,
                None,
                ok(body(&l)),
            ),
            rec(
                "a ledger record rewritten later chains from the pinned one",
                Kind::Ledger,
                lid,
                2,
                &l2.bytes,
                Some(l1.pin),
                ok(body(&l_later)),
            ),
            rec(
                "a stale ledger record served again is refused",
                Kind::Ledger,
                lid,
                1,
                &l1.bytes,
                Some(l2.pin),
                refused("rollback"),
            ),
            rec(
                "an unattributed ledger record opens",
                Kind::Ledger,
                uid,
                1,
                &u1.bytes,
                None,
                ok(body(&un)),
            ),
            rec(
                "a ledger record signed by another device than its own is refused",
                Kind::Ledger,
                lid,
                1,
                &impostor.bytes,
                None,
                refused("record_unreadable"),
            ),
            rec(
                "a ledger record of another project than its id names is refused",
                Kind::Ledger,
                lid,
                1,
                &wrong_project.bytes,
                None,
                refused("record_unreadable"),
            ),
            rec(
                "a ledger record of another day than its id names is refused",
                Kind::Ledger,
                lid,
                1,
                &wrong_day.bytes,
                None,
                refused("record_unreadable"),
            ),
        ];
        json!({
            "about": "Shared vectors of the Project record and the ledger record (projects PJ01): a person's device list (alpha, bravo) at user key generation 1, the user key, the id key, deterministic ids, and sealed records each with what opening it gives — its body as signed, or a refusal's code. `UPDATE=1 cargo test -p gruntas-core --test project` writes this file.",
            "chain": g.entries.iter().map(|e| json!({"bytes": e2e::hex(&e.bytes), "signatures": e2e::hex(&e.signatures_bytes())})).collect::<Vec<_>>(),
            "userKeys": {"generation": g.keys.newest().generation(), "key": e2e::hex(g.keys.newest().as_bytes()), "wraps": g.keys.wraps().map(|(_, w)| e2e::hex(w)).collect::<Vec<_>>()},
            "idKey": e2e::hex(g.ids.as_bytes()),
            "ids": deterministic(&g.ids),
            "records": records,
        })
    }
}
