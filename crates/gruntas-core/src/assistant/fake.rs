//! The fakes every slice of the assistant tests with (the `fakes`
//! feature, for tests only): a person with devices, keys and a verified
//! device list (`Person`); the registry's person-scoped records in memory,
//! with its conditional writes and reads (`MemoryRegistry`); and a run fed
//! a script of tool calls as a harness's run would make them
//! (`ScriptedRun`).

use super::{
    AssistantRecord, Designation, Fetched, PutError, RecordKind, RecordStore, StoreRefusal, Stored,
};
use crate::device_chain::{Chain, Change, Kind, Subject};
use crate::e2e::{DeviceId, DeviceKey, SigningKey};
use crate::lists::{Decision, DecisionOption, DecisionState};
use crate::recovery::RecoveryKit;
use crate::user_key::UserKeys;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// The device list's time.
const T: u64 = 1_790_000_000;

/// One of a fake person's devices.
pub struct Device {
    pub name: String,
    pub key: DeviceKey,
    pub signing: SigningKey,
}

impl Device {
    pub fn id(&self) -> DeviceId {
        self.key.id()
    }

    fn subject(&self, kind: Kind) -> Subject {
        Subject {
            kind,
            name: self.name.clone(),
            os: if kind == Kind::Device {
                "linux".into()
            } else {
                String::new()
            },
            device: self.key.public(),
            signing: self.signing.public(),
        }
    }
}

/// A person: devices named as given, the first one starting the device
/// list, with a recovery kit, at user key generation 1.
pub struct Person {
    /// The user id.
    pub id: String,
    pub devices: Vec<Device>,
    pub kit: Device,
    pub chain: Chain,
    pub keys: UserKeys,
}

impl Person {
    pub fn new(id: &str, names: &[&str]) -> Person {
        Person::with_browsers(id, names, &[])
    }

    /// A person as `new` makes one, with browser devices named `browsers`
    /// on the list after the machines.
    pub fn with_browsers(id: &str, names: &[&str], browsers: &[&str]) -> Person {
        assert!(!names.is_empty(), "a person has a device");
        let devices: Vec<Device> = names
            .iter()
            .chain(browsers)
            .map(|n| Device {
                name: n.to_string(),
                key: DeviceKey::generate(),
                signing: SigningKey::generate(),
            })
            .collect();
        let k = RecoveryKit::generate().device();
        let kit = Device {
            name: "recovery kit".into(),
            key: k.key,
            signing: k.signing,
        };
        let first = &devices[0];
        let (chain, start) = Chain::start(
            first.subject(Kind::Device),
            &first.signing,
            Some((kit.subject(Kind::Recovery), &kit.signing)),
            T,
        )
        .expect("a device list starts");
        let adds = devices[1..]
            .iter()
            .enumerate()
            .map(|(i, d)| {
                Change::Add(d.subject(if i + 1 < names.len() {
                    Kind::Device
                } else {
                    Kind::Browser
                }))
            })
            .collect::<Vec<_>>();
        let chain = if adds.is_empty() {
            chain
        } else {
            chain
                .batch(&start.newest, adds, first.id(), &first.signing, T + 1)
                .expect("devices are added")
                .0
        };
        let keys = UserKeys::new(start.newest, []).expect("the user key");
        Person {
            id: id.into(),
            devices,
            kit,
            chain,
            keys,
        }
    }

    /// The device named `name`.
    pub fn device(&self, name: &str) -> &Device {
        self.devices
            .iter()
            .find(|d| d.name == name)
            .unwrap_or_else(|| panic!("no device {name}"))
    }

    /// `body` at `revision`, sealed as the device `by` writes it.
    pub fn seal<T: super::Body>(
        &self,
        by: &str,
        body: &T,
        revision: u64,
    ) -> Result<Vec<u8>, super::RecordRefusal> {
        let d = self.device(by);
        super::seal_record(
            body,
            &self.id,
            revision,
            &d.id(),
            &d.signing,
            &self.keys,
            self.chain.generation(),
        )
    }

    /// What a reader of this person holds a record to, having seen `seen`.
    pub fn reader(&self, seen: Option<u64>) -> super::OpenRecord<'_> {
        super::OpenRecord {
            person: &self.id,
            keys: &self.keys,
            chain: &self.chain,
            seen,
            pins: &[],
            epoch: 0,
            attributed: false,
            floors: super::attributed::Floors::NONE,
        }
    }

    /// An assistant record with the assistant on: `device` designated
    /// under epoch 1 on account `claude:work`, reaching `reach`, its lease
    /// started at `lease_start`.
    pub fn designated(&self, device: &str, reach: &[&str], lease_start: &str) -> AssistantRecord {
        AssistantRecord {
            epoch: 1,
            designation: Some(Designation {
                device: self.device(device).id().to_string(),
                account: "claude:work".into(),
                harness: None,
                epoch: 1,
                previous: None,
                reach: reach
                    .iter()
                    .map(|r| self.device(r).id().to_string())
                    .collect(),
                lease_start: lease_start.into(),
                brief: super::DEFAULT_BRIEF.into(),
            }),
            ..AssistantRecord::default()
        }
    }
}

/// An open decision as tests build one: on `project`'s list `list`, of
/// `kind`, its options labelled `labels` (ids a, b, …), reversible.
pub fn decision(
    id: &str,
    project: &str,
    list: &str,
    kind: Option<&str>,
    labels: &[&str],
) -> Decision {
    Decision {
        id: id.into(),
        key: format!("key-{id}"),
        project: project.into(),
        list: list.into(),
        task: None,
        kind: kind.map(String::from),
        question: "Which one?".into(),
        context: None,
        options: labels
            .iter()
            .zip(crate::lists::OPTION_IDS)
            .map(|(l, i)| DecisionOption {
                id: i.into(),
                label: l.to_string(),
            })
            .collect(),
        recommendation: None,
        reversible: true,
        evidence: Vec::new(),
        blocks: Vec::new(),
        opened_by: "0190f3c2-0000-7000-8000-0000000000aa".into(),
        opened_at: "2026-11-29T08:00:00Z".into(),
        state: DecisionState::Open,
        answer: None,
        permission: None,
        group: None,
        resolved_at: None,
        asked_again: None,
    }
}

/// The registry's person-scoped records (the AS02 ticket) in memory: one
/// row per kind, latest only, written only against the revision it holds,
/// read only when the stored revision is above the one asked. Shared by every device's
/// handle (`as_device`), as the registry is.
#[derive(Clone, Default)]
pub struct MemoryRegistry {
    rows: Arc<Mutex<BTreeMap<RecordKind, Stored>>>,
    downloads: Arc<Mutex<u32>>,
    revoked: Arc<Mutex<Vec<DeviceId>>>,
}

impl MemoryRegistry {
    pub fn new() -> MemoryRegistry {
        MemoryRegistry::default()
    }

    /// This registry as `device` calls it.
    pub fn as_device(&self, device: DeviceId) -> MemoryClient {
        MemoryClient {
            registry: self.clone(),
            device,
        }
    }

    /// How many reads returned a record's bytes: an unchanged record's
    /// read costs none.
    pub fn downloads(&self) -> u32 {
        *self.downloads.lock().unwrap()
    }

    /// The row of `kind`, as the registry holds it.
    pub fn row(&self, kind: RecordKind) -> Option<Stored> {
        self.rows.lock().unwrap().get(&kind).cloned()
    }

    /// `device` revoked: its calls are refused `403 device_revoked`.
    pub fn revoke(&self, device: DeviceId) {
        self.revoked.lock().unwrap().push(device);
    }

    /// The row of `kind` replaced outright, as a hostile registry might.
    pub fn set_row(&self, kind: RecordKind, row: Stored) {
        self.rows.lock().unwrap().insert(kind, row);
    }
}

/// One device's handle on a `MemoryRegistry`.
#[derive(Clone)]
pub struct MemoryClient {
    registry: MemoryRegistry,
    device: DeviceId,
}

fn refused(code: &str, message: String) -> StoreRefusal {
    StoreRefusal {
        code: code.into(),
        message,
    }
}

impl MemoryClient {
    fn revoked(&self) -> Result<(), StoreRefusal> {
        match self.registry.revoked.lock().unwrap().contains(&self.device) {
            true => Err(refused(
                super::wire::REVOKED,
                "this device is revoked".into(),
            )),
            false => Ok(()),
        }
    }
}

impl RecordStore for MemoryClient {
    fn put(
        &self,
        kind: RecordKind,
        sealed: &[u8],
        revision: u64,
        replaces: u64,
    ) -> Result<Stored, PutError> {
        self.revoked().map_err(PutError::Refused)?;
        if sealed.len() > super::MAX_SEALED {
            return Err(PutError::Refused(refused(
                super::wire::TOO_LARGE,
                format!("the record is over {} bytes", super::MAX_SEALED),
            )));
        }
        if revision <= replaces {
            return Err(PutError::Refused(refused(
                super::wire::INVALID,
                "the revision is not above the one it replaces".into(),
            )));
        }
        let mut rows = self.registry.rows.lock().unwrap();
        let stored = rows.get(&kind).map_or(0, |r| r.revision);
        if stored != replaces {
            return Err(PutError::Conflict { stored });
        }
        let row = Stored {
            revision,
            device: Some(self.device.to_string()),
            sealed: sealed.to_vec(),
        };
        rows.insert(kind, row.clone());
        Ok(row)
    }

    fn get(&self, kind: RecordKind, known: u64) -> Result<Fetched, StoreRefusal> {
        self.revoked()?;
        let row = self.registry.rows.lock().unwrap().get(&kind).cloned();
        Ok(match row {
            None => Fetched::Absent,
            Some(r) if r.revision <= known => Fetched::Unchanged,
            Some(r) => {
                *self.registry.downloads.lock().unwrap() += 1;
                Fetched::Record(r)
            }
        })
    }
}

/// One tool call a run makes: the tool's name and its arguments.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub name: String,
    pub arguments: Value,
}

/// A call as it went: what the tool answered, or why it failed.
#[derive(Debug, Clone, PartialEq)]
pub struct Called {
    pub call: ToolCall,
    pub result: Result<Value, String>,
}

/// What a run did: its calls in order and its final output.
#[derive(Debug, Clone, PartialEq)]
pub struct Ran {
    pub calls: Vec<Called>,
    pub output: String,
}

/// A run of the assistant fed a script instead of a model: it reports its
/// tools (the allow-list unless told otherwise), makes the scripted calls
/// in order and ends with the scripted output. A call to a tool the run
/// was not given fails as a harness's would ("no such tool") and never
/// reaches the daemon's tools.
#[derive(Debug, Clone, Default)]
pub struct ScriptedRun {
    tools: Option<Vec<String>>,
    calls: Vec<ToolCall>,
    output: String,
}

impl ScriptedRun {
    pub fn new() -> ScriptedRun {
        ScriptedRun::default()
    }

    /// The tools the run reports, in place of the allow-list: for a
    /// harness that would give it more, or fewer.
    pub fn reporting(mut self, tools: &[&str]) -> ScriptedRun {
        self.tools = Some(tools.iter().map(|t| t.to_string()).collect());
        self
    }

    /// Then a call of `name` with `arguments`.
    pub fn call(mut self, name: &str, arguments: Value) -> ScriptedRun {
        self.calls.push(ToolCall {
            name: name.into(),
            arguments,
        });
        self
    }

    /// The run's final output: a brief's text, or a request's reply.
    pub fn saying(mut self, output: &str) -> ScriptedRun {
        self.output = output.into();
        self
    }

    /// The tools the run reports, as a harness lists them.
    pub fn tools(&self) -> Vec<String> {
        self.tools
            .clone()
            .unwrap_or_else(|| super::TOOLS.iter().map(|t| t.to_string()).collect())
    }

    /// The run, its calls handed to `tools` (the daemon's side) in order.
    pub fn run(&self, tools: &mut dyn FnMut(&str, &Value) -> Result<Value, String>) -> Ran {
        let given = self.tools();
        let calls = self
            .calls
            .iter()
            .map(|c| {
                let result = if given.contains(&c.name) {
                    tools(&c.name, &c.arguments)
                } else {
                    Err(format!("no such tool: {}", c.name))
                };
                Called {
                    call: c.clone(),
                    result,
                }
            })
            .collect();
        Ran {
            calls,
            output: self.output.clone(),
        }
    }
}
