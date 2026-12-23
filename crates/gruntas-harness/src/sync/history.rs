//! A repository's history shipped machine to machine (FL22): when the
//! target cannot get the commits a job stands on from the origin — the
//! repository has none, the target cannot reach it, or the unpushed
//! history is more than a job carries (`handoff::MAX_JOB`) — the supervisor
//! sends it over a direct path between the two machines, never through the
//! registry.
//!
//! **The offer.** While it places the task, the supervisor listens
//! (`serve`) on its direct addresses (`addresses`: its tailnet address when
//! Tailscale is up, and its LAN addresses with `GRUNTAS_DIRECT_LAN=1`, as a
//! session's direct path is offered), and names them in the `run`, with a
//! fresh key (`host_command::HistoryOffer`). The key reaches the target
//! only inside that sealed and signed command.
//!
//! **The transfer.** The target dials an address and asks, in one frame,
//! for the job's base, naming the commits its clone has (`clones::haves`);
//! the supervisor answers with a git bundle of the base's history less
//! those (all of it to a target that has none), in frames of at most
//! `e2e::MAX_HISTORY_FRAME`. Every frame either way is sealed under the key
//! (`e2e::seal_history`), numbered, and bound to its way, so a network or
//! relay between them can neither read the history nor change, drop,
//! reorder or cut short any of it unseen. A transfer that breaks is tried
//! once more from the start, at every address. The target reads the bundle
//! into its clone (`git bundle unbundle`, objects checked) and holds the
//! base under `refs/krowk/jobs/<base>`.
//!
//! **No direct path.** Without one, the history goes in the job when it
//! fits, as the job's unpushed commits always have; when it does not, the
//! task is refused, saying why and what to do (`too_big`).

use gruntas_client::e2e::{self, Way};
use gruntas_client::host_command::HistoryOffer;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The most commits a target names as had.
pub const MAX_HAVES: usize = 256;
/// The most bytes of history a target takes in one transfer.
pub const MAX_HISTORY: u64 = 32 << 30;
/// How long a dial, and a silence mid-transfer, is waited for.
const PATIENCE: Duration = Duration::from_secs(20);
/// The most transfers a supervisor serves at once.
const MAX_SERVING: usize = 4;
/// The most a request frame may be.
const MAX_ASK: usize = 64 << 10;

/// The line a task is refused with when its history cannot travel (FL22):
/// no direct path, and `bytes` more than a job carries. `origin` says
/// whether the repository has an origin at all.
pub fn too_big(bytes: u64, has_origin: bool) -> String {
    let what = if has_origin {
        "unpushed history"
    } else {
        "history"
    };
    let start = if has_origin {
        "this repository's origin does not have its newest commits"
    } else {
        "this repository has no origin the target can reach"
    };
    format!(
        "{start}, and {} of {what} can't go through the relay; push it, or connect the machines directly",
        size(bytes)
    )
}

/// `n` bytes in words: "1.2 GB", "70 MB".
pub fn size(n: u64) -> String {
    const GB: f64 = 1e9;
    const MB: f64 = 1e6;
    let f = n as f64;
    if f >= GB {
        format!("{:.1} GB", f / GB)
    } else {
        format!("{} MB", (f / MB).ceil() as u64)
    }
}

/// This machine's direct addresses (as a session's direct path offers
/// them): its tailnet address when Tailscale is up, and its private LAN
/// addresses with `GRUNTAS_DIRECT_LAN=1`. Empty: no direct path.
pub fn addresses(env: &dyn Fn(&str) -> String) -> Vec<IpAddr> {
    let mut out = Vec::new();
    if let Ok(status) = super::direct::running(&super::tailscale::socket(env)) {
        let ips: Vec<IpAddr> = status
            .me
            .tailscale_ips
            .iter()
            .copied()
            .filter(super::tailscale::is_tailnet)
            .collect();
        out.extend(ips.iter().find(|i| i.is_ipv4()).or(ips.first()).copied());
    }
    if env("GRUNTAS_DIRECT_LAN") == "1" {
        out.extend(super::mdns::lan_addresses());
    }
    out.dedup();
    out
}

/// A supervisor serving a job's history (`serve`): listening until it is
/// dropped.
pub struct Serving {
    pub offer: HistoryOffer,
    stop: Arc<AtomicBool>,
    base: Arc<Mutex<Option<String>>>,
    /// How many transfers it answered, and the bytes of history it sent.
    pub served: Arc<AtomicUsize>,
    pub sent: Arc<std::sync::atomic::AtomicU64>,
}

impl Serving {
    /// The commit it serves the history of: until it is set, a target is
    /// answered with an error.
    pub fn set_base(&self, base: &str) {
        *self.base.lock().unwrap_or_else(|e| e.into_inner()) = Some(base.to_string());
    }
}

impl Drop for Serving {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// Listens on each of `ips` for a target asking for the history of the
/// repository at `repo` (the supervisor's own), at the base `set_base`
/// names. None when no address could be listened on.
pub fn serve(repo: &Path, ips: &[IpAddr]) -> Option<Serving> {
    let key: [u8; 32] = e2e::random();
    let stop = Arc::new(AtomicBool::new(false));
    let base = Arc::new(Mutex::new(None));
    let served = Arc::new(AtomicUsize::new(0));
    let sent = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let busy = Arc::new(AtomicUsize::new(0));
    let mut addresses = Vec::new();
    for ip in ips {
        let Ok(l) = TcpListener::bind((*ip, 0)).and_then(|l| l.set_nonblocking(true).map(|()| l))
        else {
            continue;
        };
        let Ok(at) = l.local_addr() else { continue };
        addresses.push(at.to_string());
        let (stop, base, served, sent, busy, repo) = (
            stop.clone(),
            base.clone(),
            served.clone(),
            sent.clone(),
            busy.clone(),
            repo.to_path_buf(),
        );
        let _ = std::thread::Builder::new()
            .name("gruntas-history".into())
            .spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    match l.accept() {
                        Ok((s, _)) => {
                            if busy.fetch_add(1, Ordering::SeqCst) >= MAX_SERVING {
                                busy.fetch_sub(1, Ordering::SeqCst);
                                continue;
                            }
                            let (base, served, sent, busy, repo, stop) = (
                                base.clone(),
                                served.clone(),
                                sent.clone(),
                                busy.clone(),
                                repo.clone(),
                                stop.clone(),
                            );
                            let _ = std::thread::Builder::new()
                                .name("gruntas-history-send".into())
                                .spawn(move || {
                                    let b = base.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                    if answer(s, &repo, b.as_deref(), &key, &stop, &sent).is_ok() {
                                        served.fetch_add(1, Ordering::SeqCst);
                                    }
                                    busy.fetch_sub(1, Ordering::SeqCst);
                                });
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(50))
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(200)),
                    }
                }
            });
    }
    if addresses.is_empty() {
        return None;
    }
    Some(Serving {
        offer: HistoryOffer {
            addresses,
            key: e2e::hex(&key),
        },
        stop,
        base,
        served,
        sent,
    })
}

/// What a target asks for.
#[derive(serde::Serialize, serde::Deserialize)]
struct Ask {
    base: String,
    #[serde(default)]
    haves: Vec<String>,
}

fn write_frame(s: &mut TcpStream, frame: &[u8]) -> std::io::Result<()> {
    s.write_all(&(frame.len() as u32).to_be_bytes())?;
    s.write_all(frame)
}

fn read_frame(s: &mut TcpStream, most: usize) -> Result<Vec<u8>, String> {
    let mut len = [0u8; 4];
    s.read_exact(&mut len)
        .map_err(|e| format!("the transfer broke: {e}"))?;
    let len = u32::from_be_bytes(len) as usize;
    if len > most {
        return Err("the transfer sent a frame larger than any it sends".into());
    }
    let mut frame = vec![0u8; len];
    s.read_exact(&mut frame)
        .map_err(|e| format!("the transfer broke: {e}"))?;
    Ok(frame)
}

fn commit_id(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|c| c.is_ascii_hexdigit())
}

/// One transfer answered: the ask opened, then the bundle sent in sealed
/// frames, the last an error when it could not be made.
fn answer(
    mut s: TcpStream,
    repo: &Path,
    base: Option<&str>,
    key: &[u8; 32],
    stop: &AtomicBool,
    sent: &std::sync::atomic::AtomicU64,
) -> Result<(), String> {
    s.set_nonblocking(false).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(PATIENCE))
        .map_err(|e| e.to_string())?;
    s.set_write_timeout(Some(PATIENCE))
        .map_err(|e| e.to_string())?;
    // Nothing is said to one that does not hold the key.
    let (ask, _) =
        e2e::open_history(&read_frame(&mut s, MAX_ASK)?, key, Way::Ask, 0).map_err(|e| e.0)?;
    let ask: Ask = serde_json::from_slice(&ask).map_err(|e| e.to_string())?;
    let mut at = 0u64;
    let mut send = |s: &mut TcpStream, last: bool, kind: u8, bytes: &[u8]| -> Result<(), String> {
        if kind == b'd' {
            sent.fetch_add(bytes.len() as u64, Ordering::SeqCst);
        }
        let frame = e2e::seal_history(key, Way::Answer, at, last, &[&[kind][..], bytes].concat());
        at += 1;
        write_frame(s, &frame).map_err(|e| format!("the transfer broke: {e}"))
    };
    let base = match base {
        Some(b) if b == ask.base => b,
        _ => {
            return send(
                &mut s,
                true,
                b'e',
                b"the supervisor serves the history of another commit",
            );
        }
    };
    let haves: Vec<&String> = ask
        .haves
        .iter()
        .filter(|h| commit_id(h))
        .take(MAX_HAVES)
        .collect();
    let mut child = match bundle(repo, base, &haves) {
        Ok((head, c)) => {
            send(&mut s, false, b'd', &head)?;
            c
        }
        Err(e) => return send(&mut s, true, b'e', e.as_bytes()),
    };
    let mut out = child.stdout.take().expect("piped");
    let mut buf = vec![0u8; e2e::MAX_HISTORY_FRAME - 1];
    loop {
        if stop.load(Ordering::SeqCst) {
            let _ = child.kill();
            return Err("stopped".into());
        }
        let n = match read_full(&mut out, &mut buf) {
            Ok(n) => n,
            Err(e) => {
                let _ = child.kill();
                return send(
                    &mut s,
                    true,
                    b'e',
                    format!("the bundle could not be read: {e}").as_bytes(),
                );
            }
        };
        if n == 0 {
            break;
        }
        if let Err(e) = send(&mut s, false, b'd', &buf[..n]) {
            let _ = child.kill();
            return Err(e);
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() {
        let mut said = String::new();
        let _ = child.stderr.take().map(|mut e| e.read_to_string(&mut said));
        return send(
            &mut s,
            true,
            b'e',
            format!("git could not bundle the history: {}", said.trim()).as_bytes(),
        );
    }
    send(&mut s, true, b'd', &[])
}

fn read_full(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// A git bundle of `base`'s history less what `haves` reach, as git's own
/// bundle format (v2, v3 for SHA-256): its header
/// written here, its pack by `git pack-objects` on the child's stdout. The
/// haves this repository does not have are left out first.
fn bundle(
    repo: &Path,
    base: &str,
    haves: &[&String],
) -> Result<(Vec<u8>, std::process::Child), String> {
    use std::process::Stdio;
    let query = |args: &[&str], input: &str| -> Result<String, String> {
        let mut c = gruntas_api::git::query(repo)
            .map_err(|e| e.to_string())?
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut i = c.stdin.take().expect("piped");
        let input = input.to_string();
        let w = std::thread::spawn(move || i.write_all(input.as_bytes()));
        let out = c.wait_with_output().map_err(|e| e.to_string())?;
        let _ = w.join();
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
        }
    };
    let format = query(&["rev-parse", "--show-object-format"], "")?
        .trim()
        .to_string();
    if !commit_id(base) || query(&["cat-file", "-e", &format!("{base}^{{commit}}")], "").is_err() {
        return Err(format!("this machine no longer has commit {base}"));
    }
    let asked: String = haves.iter().map(|h| format!("{h}^{{commit}}\n")).collect();
    let checked = if haves.is_empty() {
        String::new()
    } else {
        query(
            &["cat-file", "--batch-check=%(objectname) %(objecttype)"],
            &asked,
        )?
    };
    let had: Vec<&str> = checked
        .lines()
        .filter_map(|l| l.strip_suffix(" commit"))
        .collect();
    let mut head = if format == "sha256" {
        "# v3 git bundle\n@object-format=sha256\n".to_string()
    } else {
        "# v2 git bundle\n".to_string()
    };
    for h in &had {
        head.push_str(&format!("-{h}\n"));
    }
    head.push_str(&format!("{base} refs/gruntas/history\n\n"));
    let revs: String = std::iter::once(format!("{base}\n"))
        .chain(had.iter().map(|h| format!("^{h}\n")))
        .collect();
    let mut pack = gruntas_api::git::query(repo)
        .map_err(|e| e.to_string())?
        .args([
            "pack-objects",
            "--revs",
            "--stdout",
            "--quiet",
            "--delta-base-offset",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("git pack-objects: {e}"))?;
    let mut i = pack.stdin.take().expect("piped");
    std::thread::spawn(move || i.write_all(revs.as_bytes()));
    Ok((head.into_bytes(), pack))
}

/// The target's half (FL22): the history of `base` read from the
/// supervisor's offer into `repo`, the commits it has named so only the
/// rest comes, and `base` held under `refs/krowk/jobs/<base>`. Each address
/// tried in turn; a transfer that breaks is tried once more from the start.
pub fn fetch(
    offer: &HistoryOffer,
    repo: &Path,
    base: &str,
    haves: &[String],
) -> Result<u64, String> {
    let key =
        super::handoff::key_from_hex(&offer.key).ok_or("the offer's key is not 64 hex digits")?;
    if !commit_id(base) {
        return Err(format!("{base:?} is not a commit id"));
    }
    let addresses: Vec<SocketAddr> = offer
        .addresses
        .iter()
        .filter_map(|a| a.parse().ok())
        .collect();
    if addresses.is_empty() {
        return Err("the supervisor offered no address to read the history from".into());
    }
    let mut why = Vec::new();
    for _ in 0..2 {
        for at in &addresses {
            match fetch_from(at, &key, repo, base, haves) {
                Ok(n) => return Ok(n),
                Err(e) => why.push(format!("{at}: {e}")),
            }
        }
    }
    why.dedup();
    Err(format!(
        "the history could not be read from the supervisor directly ({})",
        why.join("; ")
    ))
}

fn fetch_from(
    at: &SocketAddr,
    key: &[u8; 32],
    repo: &Path,
    base: &str,
    haves: &[String],
) -> Result<u64, String> {
    use std::process::Stdio;
    let mut s =
        TcpStream::connect_timeout(at, PATIENCE).map_err(|e| format!("not reached: {e}"))?;
    s.set_read_timeout(Some(PATIENCE))
        .map_err(|e| e.to_string())?;
    s.set_write_timeout(Some(PATIENCE))
        .map_err(|e| e.to_string())?;
    let ask = serde_json::to_vec(&Ask {
        base: base.to_string(),
        haves: haves.iter().take(MAX_HAVES).cloned().collect(),
    })
    .expect("an ask encodes");
    write_frame(&mut s, &e2e::seal_history(key, Way::Ask, 0, true, &ask))
        .map_err(|e| format!("the transfer broke: {e}"))?;
    let mut child = gruntas_api::git::command(repo)
        .map_err(|e| e.to_string())?
        .args(["-c", "transfer.fsckObjects=true", "bundle", "unbundle", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("git bundle: {e}"))?;
    let mut stdin = child.stdin.take().expect("piped");
    let mut total = 0u64;
    let result = (|| {
        for at in 0u64.. {
            let frame = read_frame(&mut s, e2e::MAX_HISTORY_FRAME + 64)?;
            let (plain, last) = e2e::open_history(&frame, key, Way::Answer, at).map_err(|e| e.0)?;
            let (kind, bytes) = plain.split_first().ok_or("an empty frame")?;
            match kind {
                b'e' => {
                    return Err(format!(
                        "the supervisor said: {}",
                        String::from_utf8_lossy(bytes)
                    ));
                }
                b'd' => {}
                _ => return Err("a frame of a kind this gruntas does not know".into()),
            }
            total += bytes.len() as u64;
            if total > MAX_HISTORY {
                return Err(format!("the history is more than {}", size(MAX_HISTORY)));
            }
            stdin
                .write_all(bytes)
                .map_err(|e| format!("git bundle stopped reading: {e}"))?;
            if last {
                return Ok(());
            }
        }
        unreachable!("frames are counted")
    })();
    drop(stdin);
    if let Err(e) = result {
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "git could not read the bundle: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let job = format!("{}{base}", super::handoff::JOB_REFS);
    let ok = gruntas_api::git::command(repo)
        .and_then(|mut c| c.args(["update-ref", &job, base]).output())
        .is_ok_and(|o| o.status.success());
    if !ok {
        return Err(format!("the history came, but commit {base} is not in it"));
    }
    Ok(total)
}

/// The supervisor's repository top for `cwd`, which `serve` reads.
pub fn top(cwd: &Path) -> Option<PathBuf> {
    let out = gruntas_api::git::query(cwd)
        .ok()?
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
}
