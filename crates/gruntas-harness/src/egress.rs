//! The open way out for an attended Claude Code session in its sandbox.
//!
//! Claude Code's sandbox sends every sandboxed command's network through a
//! proxy that asks before each new domain, and its settings have no way to
//! allow them all. An attended session is sandboxed for one reason, to keep
//! it out of the gruntas home (`launch::claude_sandbox`), not to fence its
//! network, which the person's own `claude` reaches freely. So `gruntas run
//! claude` starts this pass-through proxy beside the harness and names its
//! ports in `sandbox.network.httpProxyPort` and `socksProxyPort`, which
//! Claude Code then uses instead of its own: an HTTP proxy (`CONNECT`, and
//! plain `http://` requests) and a SOCKS5 one (`CONNECT`, no
//! authentication), each on `127.0.0.1` at a port the system picks, each
//! connection on a thread of its own, for as long as gruntas runs.
//!
//! It opens nothing a sandboxed command lacks without the sandbox: the
//! gruntas daemon listens on no TCP port, and a destination on this
//! machine is one any of the person's processes can already reach.
//!
//! **The public way out** (`public`, `public_socket`; `confine`), for the
//! commands of a session started from a chat, which run any line unasked:
//! the same proxies, connecting only to public addresses (`Reach::Public`),
//! judged on the address a name resolves to. This machine's own services,
//! the network it is on (its neighbours by their public IPv6 addresses too) and a cloud's metadata address, which hands out
//! that machine's credentials, are refused.

use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::thread;
use std::time::Duration;

/// The two ports, as `launch` puts them into Claude Code's settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Egress {
    pub http: u16,
    pub socks: u16,
}

/// How long a destination may take to answer a connect.
const CONNECT: Duration = Duration::from_secs(30);
/// The most a request's head may hold before its first blank line, and how
/// long it may take to come.
const HEAD: usize = 64 * 1024;
const HEAD_WAIT: Duration = Duration::from_secs(30);

/// Both proxies, listening, each served by a thread that ends with the
/// process.
pub fn start() -> io::Result<Egress> {
    open(Reach::Any)
}

fn open(reach: Reach) -> io::Result<Egress> {
    let http = TcpListener::bind("127.0.0.1:0")?;
    let socks = TcpListener::bind("127.0.0.1:0")?;
    let ports = Egress { http: http.local_addr()?.port(), socks: socks.local_addr()?.port() };
    serve(move || http.accept().map(|(c, _)| c), "gruntas-egress-http", move |c| http_conn(c, reach))?;
    serve(move || socks.accept().map(|(c, _)| c), "gruntas-egress-socks", move |c| socks_conn(c, reach))?;
    Ok(ports)
}

/// Where a proxy connects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// Anywhere this machine does.
    Any,
    /// Public addresses only (`is_public`).
    Public,
}

/// This process's proxies to public addresses only, begun once.
pub fn public() -> io::Result<Egress> {
    static ONE: std::sync::Mutex<Option<Egress>> = std::sync::Mutex::new(None);
    let mut one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(e) = *one {
        return Ok(e);
    }
    let e = open(Reach::Public)?;
    *one = Some(e);
    Ok(e)
}

/// This process's HTTP proxy to public addresses only, on a Unix socket in
/// `dir`, for a sandbox with no network of its own to be handed: begun once
/// for each `dir`, and again where its socket is gone.
#[cfg(unix)]
pub fn public_socket(dir: &std::path::Path) -> io::Result<std::path::PathBuf> {
    static OPEN: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());
    let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    let path = dir.join(format!("egress-{}.sock", std::process::id()));
    if open.contains(&path) && path.symlink_metadata().is_ok() {
        return Ok(path);
    }
    crate::log::private_dir(dir)?;
    let _ = std::fs::remove_file(&path);
    socket(&path, Reach::Public)?;
    open.push(path.clone());
    Ok(path)
}

/// An HTTP proxy with `reach` on a Unix socket at `path`.
#[cfg(unix)]
pub fn socket(path: &std::path::Path, reach: Reach) -> io::Result<()> {
    let l = std::os::unix::net::UnixListener::bind(path)?;
    serve(move || l.accept().map(|(c, _)| c), "gruntas-egress-unix", move |c| http_conn(c, reach))
}

/// Whether `ip` is an address of the public internet: not this machine's,
/// its network's, a link's (a cloud's metadata service), a carrier's or a
/// private overlay's, nor one that carries such an IPv4 address in it.
fn is_public(ip: IpAddr) -> bool {
    let v4 = |a: Ipv4Addr| {
        let o = a.octets();
        !(a.is_private()
            || a.is_loopback()
            || a.is_link_local()
            || a.is_multicast()
            || a.is_documentation()
            || o[0] == 0
            || o[0] >= 240
            || (o[0] == 100 && o[1] & 0xc0 == 64)
            || (o[0] == 192 && o[1] == 0 && o[2] == 0)
            || (o[0] == 198 && o[1] & 0xfe == 18)
            // Azure's own, which hands one of its machines its secrets.
            || o == [168, 63, 129, 16])
    };
    let v6 = |a: Ipv6Addr| {
        let s = a.segments();
        let low = Ipv4Addr::from(((s[6] as u32) << 16) | s[7] as u32);
        if let Some(m) = a.to_ipv4_mapped() {
            return v4(m);
        }
        match s[0] {
            // NAT64 and 6to4 carry an IPv4 address.
            0x64 => s[1] == 0xff9b && s[2..6] == [0; 4] && v4(low),
            0x2002 => v4(Ipv4Addr::from(((s[1] as u32) << 16) | s[2] as u32)),
            0x2001 => s[1] >= 0x200 && s[1] != 0xdb8,
            // Global unicast is 2000::/3; everything else is not.
            s0 => s0 & 0xe000 == 0x2000,
        }
    };
    match ip {
        IpAddr::V4(a) => v4(a),
        IpAddr::V6(a) => v6(a),
    }
}

/// Whether `to`, connected to from `from`, is this machine itself (a
/// connection to one of its own addresses comes from it) or a neighbour on
/// its IPv6 network, whose every device has a public address: one with the
/// same first 64 bits.
fn is_near(from: IpAddr, to: IpAddr) -> bool {
    match (from, to) {
        (IpAddr::V6(a), IpAddr::V6(b)) if b.to_ipv4_mapped().is_none() => a.segments()[..4] == b.segments()[..4],
        _ => from.to_canonical() == to.to_canonical(),
    }
}

/// A client's connection to a proxy.
trait Conn: Read + Write + Send + Sized + 'static {
    fn dup(&self) -> io::Result<Self>;
    fn end_writes(&self) -> io::Result<()>;
    fn read_within(&self, wait: Option<Duration>) -> io::Result<()>;
}

impl Conn for TcpStream {
    fn dup(&self) -> io::Result<Self> {
        self.try_clone()
    }
    fn end_writes(&self) -> io::Result<()> {
        self.shutdown(Shutdown::Write)
    }
    fn read_within(&self, wait: Option<Duration>) -> io::Result<()> {
        self.set_read_timeout(wait)
    }
}

#[cfg(unix)]
impl Conn for std::os::unix::net::UnixStream {
    fn dup(&self) -> io::Result<Self> {
        self.try_clone()
    }
    fn end_writes(&self) -> io::Result<()> {
        self.shutdown(Shutdown::Write)
    }
    fn read_within(&self, wait: Option<Duration>) -> io::Result<()> {
        self.set_read_timeout(wait)
    }
}

/// Serves what `accept` takes on a thread of its own. That thread, and every
/// connection's it starts, which inherit its mask, take no signal: the
/// launcher's relay waits for SIGINT, SIGTERM and the rest on its own
/// thread and passes them on to the harness, and a signal sent to gruntas
/// that reached one of these threads would end gruntas instead. A failed
/// accept (descriptors run out) waits a moment rather than spin.
fn serve<C: Conn>(accept: impl Fn() -> io::Result<C> + Send + 'static, name: &str, conn: impl Fn(C) -> io::Result<()> + Clone + Send + 'static) -> io::Result<()> {
    thread::Builder::new().name(name.into()).spawn(move || {
        block_signals();
        loop {
            match accept() {
                Ok(c) => {
                    let conn = conn.clone();
                    let _ = thread::Builder::new().spawn(move || conn(c));
                }
                Err(_) => thread::sleep(Duration::from_millis(50)),
            }
        }
    })?;
    Ok(())
}

/// Every signal but the faults a thread raises itself, which still end
/// gruntas as they would anywhere (a stack overflow still says so).
#[cfg(unix)]
fn block_signals() {
    // SAFETY: the mask is on this stack; pthread_sigmask sets this
    // thread's own.
    unsafe {
        let mut all: libc::sigset_t = std::mem::zeroed();
        libc::sigfillset(&mut all);
        for fault in [libc::SIGSEGV, libc::SIGBUS, libc::SIGFPE, libc::SIGILL] {
            libc::sigdelset(&mut all, fault);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &all, std::ptr::null_mut());
    }
}

#[cfg(not(unix))]
fn block_signals() {}

fn dial(host: &str, port: u16, reach: Reach) -> io::Result<TcpStream> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, format!("{host} has no address"));
    // Judged on the address connected to, never the name.
    for addr in (host, port).to_socket_addrs()?.filter(|a| reach == Reach::Any || is_public(a.ip())) {
        match TcpStream::connect_timeout(&addr, CONNECT) {
            // Nothing is sent to one of this machine's own addresses, or its
            // neighbours', however public.
            Ok(s) if reach == Reach::Public && s.local_addr().map_or(true, |a| is_near(a.ip(), addr.ip())) => {
                last = io::Error::new(io::ErrorKind::PermissionDenied, format!("{host} is on this machine or its network"));
            }
            Ok(s) => return Ok(s),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Bytes both ways until either side ends.
fn splice<C: Conn>(a: C, b: TcpStream) -> io::Result<()> {
    let (mut a2, mut b2) = (a.dup()?, b.try_clone()?);
    let up = thread::Builder::new().spawn(move || {
        let _ = io::copy(&mut a2, &mut b2);
        let _ = b2.shutdown(Shutdown::Write);
    })?;
    let (mut a, mut b) = (a, b);
    let _ = io::copy(&mut b, &mut a);
    let _ = a.end_writes();
    let _ = up.join();
    Ok(())
}

/// The request's head up to its blank line, and whatever came after it.
fn head<C: Conn>(c: &mut C) -> io::Result<(String, Vec<u8>)> {
    c.read_within(Some(HEAD_WAIT))?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = buf.split_off(i + 4);
            return Ok((String::from_utf8_lossy(&buf).into_owned(), rest));
        }
        if buf.len() > HEAD {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "request head too long"));
        }
        let n = c.read(&mut chunk)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            c.read_within(None)?;
        }
    }
}

/// `host:port`, `[v6]:port`, or a host alone on `default`.
fn host_port(s: &str, default: u16) -> Option<(String, u16)> {
    let (host, port) = match s.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') || h.ends_with(']') => (h, p.parse().ok()?),
        _ => (s, default),
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    (!host.is_empty()).then(|| (host.to_string(), port))
}

fn http_conn<C: Conn>(mut c: C, reach: Reach) -> io::Result<()> {
    let (head, rest) = head(&mut c)?;
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or_default();
    let mut words = first.split(' ');
    let (method, target, version) = (words.next().unwrap_or_default(), words.next().unwrap_or_default(), words.next().unwrap_or("HTTP/1.1"));
    let refuse = |c: &mut C, code: &str| c.write_all(format!("HTTP/1.1 {code}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes());
    if method.eq_ignore_ascii_case("CONNECT") {
        let Some((host, port)) = host_port(target, 443) else { return refuse(&mut c, "400 Bad Request") };
        let Ok(mut up) = dial(&host, port, reach) else { return refuse(&mut c, "502 Bad Gateway") };
        c.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
        up.write_all(&rest)?;
        return splice(c, up);
    }
    // A plain request names its whole URL: sent on in origin form, one
    // request to the connection, without the proxy's own headers.
    let Some(url) = target.strip_prefix("http://") else { return refuse(&mut c, "400 Bad Request") };
    let (authority, path) = url.find('/').map_or((url, "/"), |i| (&url[..i], &url[i..]));
    let Some((host, port)) = host_port(authority, 80) else { return refuse(&mut c, "400 Bad Request") };
    let Ok(mut up) = dial(&host, port, reach) else { return refuse(&mut c, "502 Bad Gateway") };
    let mut out = format!("{method} {path} {version}\r\n");
    for line in lines.filter(|l| !l.is_empty()) {
        let name = line.split(':').next().unwrap_or_default().trim().to_ascii_lowercase();
        if !matches!(name.as_str(), "connection" | "proxy-connection" | "proxy-authorization" | "keep-alive") {
            out.push_str(line);
            out.push_str("\r\n");
        }
    }
    out.push_str("Connection: close\r\n\r\n");
    up.write_all(out.as_bytes())?;
    up.write_all(&rest)?;
    splice(c, up)
}

fn socks_conn(mut c: TcpStream, reach: Reach) -> io::Result<()> {
    c.set_read_timeout(Some(HEAD_WAIT))?;
    let mut b = [0u8; 2];
    c.read_exact(&mut b)?;
    if b[0] != 5 {
        return Ok(());
    }
    let mut methods = vec![0u8; b[1] as usize];
    c.read_exact(&mut methods)?;
    if !methods.contains(&0) {
        return c.write_all(&[5, 0xff]);
    }
    c.write_all(&[5, 0])?;
    let mut req = [0u8; 4];
    c.read_exact(&mut req)?;
    let reply = |c: &mut TcpStream, code: u8| c.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]);
    let host = match req[3] {
        1 => {
            let mut a = [0u8; 4];
            c.read_exact(&mut a)?;
            std::net::Ipv4Addr::from(a).to_string()
        }
        3 => {
            let mut n = [0u8; 1];
            c.read_exact(&mut n)?;
            let mut name = vec![0u8; n[0] as usize];
            c.read_exact(&mut name)?;
            String::from_utf8_lossy(&name).into_owned()
        }
        4 => {
            let mut a = [0u8; 16];
            c.read_exact(&mut a)?;
            std::net::Ipv6Addr::from(a).to_string()
        }
        _ => return reply(&mut c, 8),
    };
    let mut p = [0u8; 2];
    c.read_exact(&mut p)?;
    if req[1] != 1 {
        return reply(&mut c, 7);
    }
    let Ok(up) = dial(&host, u16::from_be_bytes(p), reach) else { return reply(&mut c, 5) };
    reply(&mut c, 0)?;
    c.set_read_timeout(None)?;
    splice(c, up)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One echo server on this machine, its port.
    fn echo() -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                thread::spawn(move || {
                    let mut r = s.try_clone().unwrap();
                    let _ = io::copy(&mut r, &mut s);
                });
            }
        });
        port
    }

    fn read_to(c: &mut TcpStream, end: &[u8]) -> Vec<u8> {
        let mut got = Vec::new();
        let mut b = [0u8; 1];
        while !got.ends_with(end) {
            c.read_exact(&mut b).unwrap();
            got.push(b[0]);
        }
        got
    }

    /// A signal sent to gruntas never lands on a proxy thread: neither
    /// the listeners' nor a connection's.
    #[cfg(target_os = "linux")]
    #[test]
    fn its_threads_take_no_signal() {
        let e = start().unwrap();
        let dest = echo();
        let mut c = TcpStream::connect(("127.0.0.1", e.http)).unwrap();
        c.write_all(format!("CONNECT 127.0.0.1:{dest} HTTP/1.1\r\n\r\n").as_bytes()).unwrap();
        read_to(&mut c, b"\r\n\r\n");
        // Its echo has come back through both of the tunnel's threads.
        c.write_all(b"x").unwrap();
        read_to(&mut c, b"x");
        let mut masks = Vec::new();
        for task in std::fs::read_dir("/proc/self/task").unwrap().flatten() {
            let status = std::fs::read_to_string(task.path().join("status")).unwrap_or_default();
            let field = |k: &str| status.lines().find_map(|l| l.strip_prefix(k)).unwrap_or_default().trim().to_string();
            let mask = u64::from_str_radix(&field("SigBlk:"), 16).unwrap_or_default();
            masks.push((field("Name:"), mask));
        }
        // A connection's threads carry their listener's name on Linux.
        let ours: Vec<_> = masks.iter().filter(|(n, _)| n.starts_with("gruntas-egress")).collect();
        assert!(ours.len() >= 4, "the two listeners and the open tunnel's two: {masks:?}");
        for (name, mask) in ours {
            for sig in [libc::SIGINT, libc::SIGQUIT, libc::SIGTERM, libc::SIGHUP] {
                assert!(mask & (1 << (sig - 1)) != 0, "{name}: signal {sig} not blocked ({mask:x})");
            }
            assert!(mask & (1 << (libc::SIGSEGV - 1)) == 0, "{name}: a fault still ends it");
        }
    }

    /// The public way out reaches no address of this machine, its network
    /// or a cloud's metadata service, whatever names it.
    #[test]
    fn oc01_the_public_way_out_reaches_public_addresses_only() {
        for a in ["127.0.0.1", "10.1.2.3", "172.16.0.1", "192.168.1.1", "169.254.169.254", "100.64.0.1", "0.0.0.0", "224.0.0.1", "255.255.255.255", "198.18.0.1", "168.63.129.16", "::1", "::", "fe80::1", "fd00:ec2::254", "ff02::1", "::ffff:127.0.0.1", "::ffff:169.254.169.254", "64:ff9b::a9fe:a9fe", "2002:7f00:1::", "2001:db8::1", "::7f00:1"] {
            assert!(!is_public(a.parse().unwrap()), "{a}");
        }
        for a in ["1.1.1.1", "93.184.216.34", "2606:4700:4700::1111", "64:ff9b::101:101", "::ffff:1.1.1.1"] {
            assert!(is_public(a.parse().unwrap()), "{a}");
        }
        for (from, to, near) in [("203.0.113.7", "203.0.113.7", true), ("203.0.113.7", "203.0.113.8", false), ("2a01:4f8:1:2::10", "2a01:4f8:1:2:aaaa::1", true), ("2a01:4f8:1:2::10", "2a01:4f8:1:3::1", false), ("::ffff:9.9.9.9", "::ffff:1.1.1.1", false)] {
            assert_eq!(is_near(from.parse().unwrap(), to.parse().unwrap()), near, "{from} to {to}");
        }
        let dest = echo();
        let e = public().unwrap();
        assert_eq!(e, public().unwrap(), "one for the process");
        for host in ["127.0.0.1", "localhost"] {
            let mut c = TcpStream::connect(("127.0.0.1", e.http)).unwrap();
            c.write_all(format!("CONNECT {host}:{dest} HTTP/1.1\r\n\r\n").as_bytes()).unwrap();
            assert!(String::from_utf8(read_to(&mut c, b"\r\n\r\n")).unwrap().starts_with("HTTP/1.1 502"), "{host}");
            let mut c = TcpStream::connect(("127.0.0.1", e.http)).unwrap();
            c.write_all(format!("GET http://{host}:{dest}/ HTTP/1.1\r\n\r\n").as_bytes()).unwrap();
            assert!(String::from_utf8(read_to(&mut c, b"\r\n\r\n")).unwrap().starts_with("HTTP/1.1 502"), "{host}");
        }
        let mut c = TcpStream::connect(("127.0.0.1", e.socks)).unwrap();
        c.write_all(&[5, 1, 0, 5, 1, 0, 1, 127, 0, 0, 1]).unwrap();
        c.write_all(&dest.to_be_bytes()).unwrap();
        let mut r = [0u8; 12];
        c.read_exact(&mut r).unwrap();
        assert_eq!(r[3], 5, "refused");
    }

    #[test]
    fn host_ports_read_as_written() {
        assert_eq!(host_port("example.com:8443", 443), Some(("example.com".into(), 8443)));
        assert_eq!(host_port("example.com", 80), Some(("example.com".into(), 80)));
        assert_eq!(host_port("[::1]:22", 443), Some(("::1".into(), 22)));
        assert_eq!(host_port("[::1]", 443), Some(("::1".into(), 443)));
        assert_eq!(host_port(":443", 443), None);
        assert_eq!(host_port("example.com:x", 443), None);
    }

    #[test]
    fn http_connect_reaches_any_destination() {
        let e = start().unwrap();
        let dest = echo();
        let mut c = TcpStream::connect(("127.0.0.1", e.http)).unwrap();
        c.write_all(format!("CONNECT 127.0.0.1:{dest} HTTP/1.1\r\nHost: x\r\n\r\nearly").as_bytes()).unwrap();
        assert!(String::from_utf8(read_to(&mut c, b"\r\n\r\n")).unwrap().starts_with("HTTP/1.1 200"));
        assert_eq!(read_to(&mut c, b"early"), b"early", "what came with the head goes on");
        c.write_all(b"ping").unwrap();
        assert_eq!(read_to(&mut c, b"ping"), b"ping");
    }

    #[test]
    fn a_plain_request_goes_on_in_origin_form_without_proxy_headers() {
        let e = start().unwrap();
        let dest = echo();
        let mut c = TcpStream::connect(("127.0.0.1", e.http)).unwrap();
        c.write_all(format!("GET http://127.0.0.1:{dest}/a?b HTTP/1.1\r\nHost: 127.0.0.1\r\nProxy-Connection: keep-alive\r\n\r\n").as_bytes()).unwrap();
        let got = String::from_utf8(read_to(&mut c, b"\r\n\r\n")).unwrap();
        assert_eq!(got, "GET /a?b HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    }

    #[test]
    fn socks5_connects_by_name_and_refuses_what_it_does_not_speak() {
        let e = start().unwrap();
        let dest = echo();
        let mut c = TcpStream::connect(("127.0.0.1", e.socks)).unwrap();
        c.write_all(&[5, 1, 0]).unwrap();
        let mut m = [0u8; 2];
        c.read_exact(&mut m).unwrap();
        assert_eq!(m, [5, 0]);
        let mut req = vec![5, 1, 0, 3, 9];
        req.extend_from_slice(b"localhost");
        req.extend_from_slice(&dest.to_be_bytes());
        c.write_all(&req).unwrap();
        let mut r = [0u8; 10];
        c.read_exact(&mut r).unwrap();
        assert_eq!(r[1], 0);
        c.write_all(b"ping").unwrap();
        assert_eq!(read_to(&mut c, b"ping"), b"ping");

        let mut c = TcpStream::connect(("127.0.0.1", e.socks)).unwrap();
        c.write_all(&[5, 1, 2]).unwrap();
        c.read_exact(&mut m).unwrap();
        assert_eq!(m, [5, 0xff], "only no authentication");
        let mut c = TcpStream::connect(("127.0.0.1", e.socks)).unwrap();
        c.write_all(&[5, 1, 0, 5, 2, 0, 1, 127, 0, 0, 1, 0, 80]).unwrap();
        let mut r = [0u8; 12];
        c.read_exact(&mut r[..2]).unwrap();
        c.read_exact(&mut r[2..]).unwrap();
        assert_eq!(r[3], 7, "BIND is not supported");
    }
}
