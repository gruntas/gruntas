//! The people list's project entries and the workspace key (projects spec
//! PJ09; R-PRJ-21, R-PRJ-22, D23, D28): shared vectors every implementation
//! reads alike (`fixtures/project_entry_vectors.json`), which
//! `gruntas/cloud`'s registry reuses (PC01) to keep each workspace's
//! readable project record — its projects' ids and whether each is
//! restricted — and to hold the plan gates.
//!
//! The file holds:
//!
//! - `keys`: the fixed workspace key generations and project keys, and
//!   what each construction makes of them byte for byte — a key's id, the
//!   link from generation 2 to 1, an origin tag, a project id and a
//!   share's wrapped keys (`workspace_key`);
//! - `chains`: two people's device lists, alice (owner, admin) and bob;
//! - `list`: a people list using every project entry kind, and `state`,
//!   what it leaves: the workspace key generations and each shared
//!   project (id, the seq of its share, its generation, wrapped keys and
//!   tags, the cluster it is restricted to, the people removed from it);
//! - `refusals`: lists each refused with its code.
//!
//! PJ09b added kind 15, an origin added to a shared project (its
//! repository renamed, D8): the list ends with one, and kind 16 is the
//! first one still reserved.
//!
//! WSROT added `rotation`: a list where bob is removed from the workspace
//! after a share under generation 1, then generation 2 is signed (its link
//! carrying 1) and a project shared under it; `due`, after each entry,
//! whether the workspace key is due to be made again; and a refusal, a
//! share after the removal before generation 2 is made.
//!
//! Every key is derived from a fixed seed, Ed25519 is deterministic and
//! each wrap's nonce is fixed, so `UPDATE=1 cargo test -p gruntas-core
//! --test project_entries` writes the file again byte for byte. Under
//! `make wasm-test` the vectors run in WebAssembly too.

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

use gruntas_core::device_chain::{Chain, SignedEntry as DeviceEntry};
use gruntas_core::e2e::{self, hex};
use gruntas_core::people_list::{PeopleList, SignedEntry};
use gruntas_core::workspace_key::{self, ProjectKeys, WorkspaceKey};
use serde_json::{Value, json};

const VECTORS: &str = include_str!("fixtures/project_entry_vectors.json");
const WS: &str = "ws_acme";
const ORIGIN: &str = "github.com/acme/app";
const SIBLING: &str = "github.com/acme/app-cloud";
/// The origin the first project's repository is renamed to (PJ09b, D8).
const RENAMED: &str = "github.com/acme/application";

fn vectors() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

fn unhex(v: &Value) -> Vec<u8> {
    e2e::unhex(v.as_str().unwrap()).unwrap()
}

fn chains(v: &Value) -> Vec<Chain> {
    v["chains"]
        .as_object()
        .unwrap()
        .values()
        .map(|es| {
            let entries: Vec<DeviceEntry> = es
                .as_array()
                .unwrap()
                .iter()
                .map(|e| {
                    DeviceEntry::from_parts(unhex(&e["bytes"]), &unhex(&e["signatures"])).unwrap()
                })
                .collect();
            Chain::verify(&entries, None).unwrap()
        })
        .collect()
}

fn entries(v: &Value) -> Vec<SignedEntry> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|e| SignedEntry::from_parts(unhex(&e["bytes"]), &unhex(&e["signature"])).unwrap())
        .collect()
}

/// What a verified list's project entries leave, as the file writes it.
fn state(l: &PeopleList) -> Value {
    json!({
        "workspaceKeys": l.workspace_keys().iter().map(|k| json!({"generation": k.generation, "id": hex(&k.id), "link": hex(&k.link)})).collect::<Vec<_>>(),
        "projects": l.projects().iter().map(|p| json!({
            "project": hex(&p.project), "seq": p.seq, "generation": p.generation, "keys": hex(&p.keys),
            "tags": p.tags.iter().map(|t| hex(t)).collect::<Vec<_>>(),
            "restricted": p.restricted, "removed": p.removed.iter().map(|r| hex(r)).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

fn key(v: &Value, generation: u32) -> WorkspaceKey {
    WorkspaceKey::from_bytes(
        generation,
        unhex(&v["keys"][format!("workspaceKey{generation}")])
            .try_into()
            .unwrap(),
    )
}

fn project_keys(v: &Value) -> ProjectKeys {
    ProjectKeys::from_bytes(
        unhex(&v["keys"]["projectKey"]).try_into().unwrap(),
        unhex(&v["keys"]["projectIdKey"]).try_into().unwrap(),
    )
}

#[test]
fn pj09_the_constructions_make_their_bytes() {
    let v = vectors();
    let k = &v["keys"];
    let (g1, g2) = (key(&v, 1), key(&v, 2));
    assert_eq!(hex(&g1.id(WS)), k["workspaceKey1Id"]);
    assert_eq!(hex(&g2.id(WS)), k["workspaceKey2Id"]);
    assert_eq!(
        g2.unlink(&unhex(&k["link2"]), WS).unwrap(),
        g1,
        "generation 2's link opens to 1"
    );
    assert_eq!(
        hex(&workspace_key::origin_tag(&g1, WS, ORIGIN).unwrap()),
        k["originTag"]
    );
    let pk = project_keys(&v);
    let project: [u8; 32] = pk.project_id(ORIGIN);
    assert_eq!(hex(&project), k["projectId"]);
    let wrapped: [u8; 104] = unhex(&k["wrappedKeys"]).try_into().unwrap();
    assert_eq!(
        ProjectKeys::unwrap(&wrapped, &g1, WS, &project).unwrap(),
        pk
    );
}

#[test]
fn pj09_the_list_with_project_entries_verifies_to_its_state_and_its_keys_open() {
    let v = vectors();
    let l = PeopleList::verify(&entries(&v["list"]), None, &chains(&v), WS).unwrap();
    assert_eq!(state(&l), v["state"]);
    // The newest generation opens every older one, each held to its id.
    let ring = workspace_key::ring(&l, key(&v, 2)).unwrap();
    assert_eq!(ring, vec![key(&v, 1), key(&v, 2)]);
    assert_eq!(
        workspace_key::ring(&l, key(&v, 1)).unwrap(),
        vec![key(&v, 1)],
        "an older generation starts a ring that ends at it"
    );
    assert!(
        workspace_key::ring(&l, WorkspaceKey::from_bytes(2, [9; 32])).is_err(),
        "a key the list does not name starts none"
    );
    // Every share's keys open under the generation it names; the tag finds it.
    for p in l.projects() {
        ProjectKeys::unwrap(&p.keys, &ring[p.generation as usize - 1], WS, &p.project).unwrap();
    }
    let tag = workspace_key::origin_tag(&ring[0], WS, ORIGIN).unwrap();
    assert_eq!(
        hex(&l.shared_as(&tag).unwrap().project),
        v["keys"]["projectId"]
    );
}

#[test]
fn wsrot_a_removal_makes_the_workspace_key_due_and_a_share_after_it_opens_only_under_generation_2()
{
    let v = vectors();
    let r = &v["rotation"];
    let es = entries(&r["list"]);
    let cs = chains(&v);
    let due: Vec<bool> = (1..=es.len())
        .map(|n| {
            PeopleList::verify(&es[..n], None, &cs, WS)
                .unwrap()
                .workspace_key_due()
        })
        .collect();
    assert_eq!(serde_json::to_value(&due).unwrap(), r["due"]);
    let l = PeopleList::verify(&es, None, &cs, WS).unwrap();
    assert_eq!(state(&l), r["state"]);
    assert_eq!(
        l.workspace_key().unwrap().link,
        unhex(&v["keys"]["link2"]),
        "generation 2's entry is the one the main list carries"
    );
    let ring = workspace_key::ring(&l, key(&v, 2)).unwrap();
    assert_eq!(
        ring,
        vec![key(&v, 1), key(&v, 2)],
        "those left open both generations"
    );
    // The project shared after the removal: under generation 2, which the
    // removed person never held; generation 1, which they did, opens none
    // of it.
    let after = l.projects().last().unwrap();
    assert_eq!(after.generation, 2);
    ProjectKeys::unwrap(&after.keys, &key(&v, 2), WS, &after.project).unwrap();
    assert!(ProjectKeys::unwrap(&after.keys, &key(&v, 1), WS, &after.project).is_err());
    assert!(
        ProjectKeys::unwrap(
            &after.keys,
            &WorkspaceKey::from_bytes(2, *key(&v, 1).as_bytes()),
            WS,
            &after.project
        )
        .is_err()
    );
}

#[test]
fn pj09_every_refused_list_is_refused_with_its_own_code() {
    let v = vectors();
    let cs = chains(&v);
    for c in v["refusals"].as_array().unwrap() {
        let got = PeopleList::verify(&entries(&c["entries"]), None, &cs, WS);
        assert_eq!(
            got.as_ref().map_err(|e| e.code()).err(),
            Some(c["code"].as_str().unwrap()),
            "{}: {got:?}",
            c["case"]
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;

    /// Writes `fixtures/project_entry_vectors.json` when `UPDATE=1`;
    /// otherwise holds the file to what this build derives, byte for byte.
    #[test]
    fn pj09_the_vectors_file_is_current() {
        let fresh = serde_json::to_string_pretty(&generate::vectors()).unwrap() + "\n";
        if std::env::var("UPDATE").as_deref() == Ok("1") {
            std::fs::write(
                concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/project_entry_vectors.json"
                ),
                fresh,
            )
            .unwrap();
            return;
        }
        assert!(
            fresh == VECTORS,
            "run UPDATE=1 cargo test -p gruntas-core --test project_entries"
        );
    }

    /// A workspace key wrapped to a person's devices opens on each of
    /// them as the generation the list names, and is refused for a list
    /// that names another key (the registry's own wrap).
    #[test]
    fn pj09_a_workspace_key_wrapped_to_a_person_opens_only_as_the_list_names_it() {
        let v = vectors();
        let l = PeopleList::verify(&entries(&v["list"]), None, &chains(&v), WS).unwrap();
        let (admin, admin_signing) = (
            gruntas_core::e2e::DeviceKey::from_secret(&[1; 32]).unwrap(),
            gruntas_core::e2e::SigningKey::from_secret(&[101; 32]).unwrap(),
        );
        let bob = gruntas_core::e2e::DeviceKey::from_secret(&[3; 32]).unwrap();
        let g2 = key(&v, 2);
        let blob = workspace_key::seal_to_person_devices(
            &g2,
            WS,
            &admin.id(),
            &admin_signing,
            &[bob.public()],
        )
        .unwrap();
        assert_eq!(
            workspace_key::open_from_admin(&blob, &l, &admin.id(), &admin_signing.public(), &bob)
                .unwrap(),
            g2
        );
        let forged = workspace_key::seal_to_person_devices(
            &WorkspaceKey::from_bytes(2, [9; 32]),
            WS,
            &admin.id(),
            &admin_signing,
            &[bob.public()],
        )
        .unwrap();
        assert!(
            workspace_key::open_from_admin(&forged, &l, &admin.id(), &admin_signing.public(), &bob)
                .is_err()
        );
        assert!(
            workspace_key::open_from_admin(&blob, &l, &admin.id(), &admin_signing.public(), &admin)
                .is_err(),
            "not sealed to the admin"
        );
    }

    mod generate {
        use super::*;
        use gruntas_core::device_chain::{Action, Entry as DeviceList, Kind, Subject};
        use gruntas_core::e2e::{DeviceKey, SigningKey};
        use gruntas_core::people_list::{Change, KeyEntry, Person, Share, Signer};
        use gruntas_core::user_key::UserKeyId;

        const T: u64 = 1_790_000_000;

        struct Who {
            user: &'static str,
            key: DeviceKey,
            signing: SigningKey,
            entry: DeviceEntry,
            chain: Chain,
        }

        impl Who {
            fn new(seed: u8, user: &'static str) -> Who {
                let (key, signing) = (
                    DeviceKey::from_secret(&[seed; 32]).unwrap(),
                    SigningKey::from_secret(&[seed + 100; 32]).unwrap(),
                );
                let subject = Subject {
                    kind: Kind::Device,
                    name: "desk".into(),
                    os: "linux".into(),
                    device: key.public(),
                    signing: signing.public(),
                };
                let entry = DeviceList {
                    seq: 0,
                    prev: [0; 32],
                    action: Action::Add,
                    subjects: vec![subject],
                    generation: 1,
                    key_id: UserKeyId([seed; 16]),
                    time: T,
                    signers: Vec::new(),
                }
                .sign(&[(key.id(), &signing)])
                .unwrap();
                let chain = Chain::verify(std::slice::from_ref(&entry), None).unwrap();
                Who {
                    user,
                    key,
                    signing,
                    entry,
                    chain,
                }
            }
            fn person(&self) -> Person {
                Person {
                    root: self.chain.root(),
                    epoch: 1,
                    device_seq: 0,
                    user: format!("user_{}", self.user),
                    name: self.user.into(),
                }
            }
            fn signer(&self) -> Signer {
                Signer {
                    root: self.chain.root(),
                    device_seq: 0,
                    device: self.key.id(),
                }
            }
        }

        fn wire(e: &SignedEntry) -> Value {
            json!({"bytes": hex(&e.bytes), "signature": hex(&e.signature), "hash": hex(&e.hash())})
        }

        /// `es` with `change` signed by `who` after its first `at` entries.
        fn then(
            es: &[SignedEntry],
            at: usize,
            change: Change,
            who: &Who,
            chains: &[Chain],
        ) -> Vec<SignedEntry> {
            let l = PeopleList::verify(&es[..at], None, chains, WS).unwrap();
            let mut out = es[..at].to_vec();
            out.push(
                l.next_entry(change, who.signer(), T + 100 * at as u64)
                    .sign(&who.signing)
                    .unwrap(),
            );
            out
        }

        pub fn vectors() -> Value {
            let (alice, bob) = (Who::new(1, "alice"), Who::new(3, "bob"));
            let chains = vec![alice.chain.clone(), bob.chain.clone()];
            let (g1, g2) = (
                WorkspaceKey::from_bytes(1, [0x11; 32]),
                WorkspaceKey::from_bytes(2, [0x12; 32]),
            );
            let link2 = g2.link_with(&g1, WS, [0x31; 24]);
            let pk = ProjectKeys::from_bytes([0x21; 32], [0x22; 32]);
            let project = pk.project_id(ORIGIN);
            let wrapped = pk.wrap_with(&g1, WS, &project, [0x32; 24]);
            let tag = workspace_key::origin_tag(&g1, WS, ORIGIN).unwrap();
            let pk2 = ProjectKeys::from_bytes([0x23; 32], [0x24; 32]);
            let project2 = pk2.project_id("github.com/acme/web");
            let wrapped2 = pk2.wrap_with(&g2, WS, &project2, [0x33; 24]);
            let tags2 = vec![
                workspace_key::origin_tag(&g1, WS, "github.com/acme/web").unwrap(),
                workspace_key::origin_tag(&g1, WS, SIBLING).unwrap(),
            ];
            let renamed = workspace_key::origin_tag(&g1, WS, RENAMED).unwrap();

            let key1 = Change::WorkspaceKey(KeyEntry {
                generation: 1,
                id: g1.id(WS),
                link: Vec::new(),
            });
            let share1 = Change::Share(Share {
                project,
                generation: 1,
                keys: wrapped,
                tags: vec![tag],
            });
            let (_, start) = PeopleList::start(
                WS,
                alice.person(),
                &alice.chain,
                alice.key.id(),
                &alice.signing,
                T,
            )
            .unwrap();
            let steps = vec![
                Change::Add(bob.person()),
                key1.clone(),
                share1.clone(),
                Change::CreateCluster("design".into()),
                Change::Restrict(project, "design".into()),
                Change::Removal(project, bob.chain.root()),
                Change::Open(project),
                Change::WorkspaceKey(KeyEntry {
                    generation: 2,
                    id: g2.id(WS),
                    link: link2.clone(),
                }),
                Change::Share(Share {
                    project: project2,
                    generation: 2,
                    keys: wrapped2,
                    tags: tags2.clone(),
                }),
                // PJ09b: the first project's repository renamed, an admin's yes.
                Change::AddOrigin(project, renamed),
            ];
            let mut es = vec![start];
            for c in steps {
                es = then(&es, es.len(), c, &alice, &chains);
            }
            let l = PeopleList::verify(&es, None, &chains, WS).unwrap();

            // WSROT: bob removed from the workspace after a share under
            // generation 1; generation 2 made, and a project shared under it.
            let (_, start) = PeopleList::start(
                WS,
                alice.person(),
                &alice.chain,
                alice.key.id(),
                &alice.signing,
                T,
            )
            .unwrap();
            let share2 = Change::Share(Share {
                project: project2,
                generation: 2,
                keys: wrapped2,
                tags: tags2.clone(),
            });
            let mut rot = vec![start];
            for c in [
                Change::Add(bob.person()),
                key1.clone(),
                share1.clone(),
                Change::Remove(bob.chain.root()),
                Change::WorkspaceKey(KeyEntry {
                    generation: 2,
                    id: g2.id(WS),
                    link: link2.clone(),
                }),
                share2,
            ] {
                rot = then(&rot, rot.len(), c, &alice, &chains);
            }
            let due: Vec<bool> = (1..=rot.len())
                .map(|n| {
                    PeopleList::verify(&rot[..n], None, &chains, WS)
                        .unwrap()
                        .workspace_key_due()
                })
                .collect();
            let rot_state = state(&PeopleList::verify(&rot, None, &chains, WS).unwrap());
            let under_g1 = Change::Share(Share {
                project: project2,
                generation: 1,
                keys: pk2.wrap_with(&g1, WS, &project2, [0x34; 24]),
                tags: tags2.clone(),
            });

            let share_again = |generation, keys, tags| {
                Change::Share(Share {
                    project: [0x77; 32],
                    generation,
                    keys,
                    tags,
                })
            };
            let mut cases: Vec<(&str, Vec<SignedEntry>, &str)> = vec![
                (
                    "a second share of an origin already shared",
                    then(&es, 4, share_again(1, wrapped, vec![tag]), &alice, &chains),
                    "invalid",
                ),
                (
                    "a share of a project already shared",
                    then(&es, 4, share1.clone(), &alice, &chains),
                    "invalid",
                ),
                (
                    "a share signed by someone who is not an admin",
                    then(&es, 3, share1.clone(), &bob, &chains),
                    "not_admin",
                ),
                (
                    "a share before the workspace has a key",
                    then(&es, 2, share1.clone(), &alice, &chains),
                    "invalid",
                ),
                (
                    "a share under a generation that is not the current one",
                    then(
                        &es,
                        9,
                        share_again(1, wrapped, vec![[0x55; 32]]),
                        &alice,
                        &chains,
                    ),
                    "invalid",
                ),
                (
                    "a share naming one origin twice",
                    then(
                        &es,
                        4,
                        share_again(1, wrapped, vec![[0x55; 32], [0x55; 32]]),
                        &alice,
                        &chains,
                    ),
                    "invalid",
                ),
                (
                    "a workspace key skipping a generation",
                    then(
                        &es,
                        2,
                        Change::WorkspaceKey(KeyEntry {
                            generation: 2,
                            id: g2.id(WS),
                            link: link2.clone(),
                        }),
                        &alice,
                        &chains,
                    ),
                    "invalid",
                ),
                (
                    "a workspace key signed by someone who is not an admin",
                    then(&es, 2, key1.clone(), &bob, &chains),
                    "not_admin",
                ),
                (
                    "a restriction to a cluster that does not exist",
                    then(
                        &es,
                        4,
                        Change::Restrict(project, "ops".into()),
                        &alice,
                        &chains,
                    ),
                    "invalid",
                ),
                (
                    "a restriction of a project not shared",
                    then(
                        &es,
                        5,
                        Change::Restrict([0x77; 32], "design".into()),
                        &alice,
                        &chains,
                    ),
                    "invalid",
                ),
                (
                    "an open project opened",
                    then(&es, 4, Change::Open(project), &alice, &chains),
                    "invalid",
                ),
                (
                    "a removal of someone not on the list",
                    then(
                        &es,
                        4,
                        Change::Removal(project, [0x99; 32]),
                        &alice,
                        &chains,
                    ),
                    "invalid",
                ),
                (
                    "an origin added that another share holds",
                    then(
                        &es,
                        10,
                        Change::AddOrigin(project, tags2[0]),
                        &alice,
                        &chains,
                    ),
                    "invalid",
                ),
                (
                    "an origin added that the project holds",
                    then(&es, 10, Change::AddOrigin(project, tag), &alice, &chains),
                    "invalid",
                ),
                (
                    "an origin added to a project not shared",
                    then(
                        &es,
                        10,
                        Change::AddOrigin([0x77; 32], renamed),
                        &alice,
                        &chains,
                    ),
                    "invalid",
                ),
                (
                    "an origin added by someone who is not an admin",
                    then(&es, 10, Change::AddOrigin(project, renamed), &bob, &chains),
                    "not_admin",
                ),
                (
                    "a share after a person's removal, under the generation they held",
                    then(&rot, 5, under_g1, &alice, &chains),
                    "invalid",
                ),
            ];
            // A workspace key entry whose link is cut: not one canonical entry.
            let mut cut = es[..3].to_vec();
            let n = cut[2].bytes.len();
            let link_len_at = n - (8 + 32 + 8 + 16) - 2;
            cut[2].bytes[link_len_at + 1] = 1;
            cases.push((
                "a workspace key at generation 1 with a link",
                cut,
                "malformed",
            ));
            let mut newer = es[..2].to_vec();
            newer.push(
                PeopleList::verify(&newer, None, &chains, WS)
                    .unwrap()
                    .next_entry(Change::Refresh, alice.signer(), T + 1)
                    .sign(&alice.signing)
                    .unwrap(),
            );
            let kind_at = newer[2].bytes.len() - (8 + 32 + 8 + 16) - 1;
            newer[2].bytes[kind_at] = 16;
            cases.push((
                "a kind Projects still reserves, newer than this version reads",
                newer,
                "newer",
            ));

            json!({
                "workspace": WS,
                "origin": ORIGIN,
                "keys": {
                    "workspaceKey1": hex(g1.as_bytes()), "workspaceKey1Id": hex(&g1.id(WS)),
                    "workspaceKey2": hex(g2.as_bytes()), "workspaceKey2Id": hex(&g2.id(WS)),
                    "link2": hex(&link2),
                    "originTag": hex(&tag),
                    "projectKey": "2121212121212121212121212121212121212121212121212121212121212121",
                    "projectIdKey": "2222222222222222222222222222222222222222222222222222222222222222",
                    "projectId": hex(&project),
                    "wrappedKeys": hex(&wrapped),
                },
                "chains": {
                    "alice": [{"bytes": hex(&alice.entry.bytes), "signatures": hex(&alice.entry.signatures_bytes())}],
                    "bob": [{"bytes": hex(&bob.entry.bytes), "signatures": hex(&bob.entry.signatures_bytes())}],
                },
                "list": es.iter().map(wire).collect::<Vec<_>>(),
                "state": state(&l),
                "rotation": {"list": rot.iter().map(wire).collect::<Vec<_>>(), "due": due, "state": rot_state},
                "refusals": cases.into_iter().map(|(case, es, code)| json!({"case": case, "entries": es.iter().map(wire).collect::<Vec<_>>(), "code": code})).collect::<Vec<_>>(),
            })
        }
    }
}
