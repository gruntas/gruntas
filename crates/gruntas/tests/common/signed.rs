//! A program a test copied or changed, signed again so macOS runs it.

/// Signs `program` anew, ad hoc, on macOS: the kernel kills one whose bytes
/// its signature no longer fits, and a copy of one of Apple's own outside
/// its place. Elsewhere there is nothing to sign.
pub fn sign(program: &std::path::Path) {
    if cfg!(target_os = "macos") {
        // Named, or it is named after the file, which may be a temporary one.
        let out = std::process::Command::new("/usr/bin/codesign").args(["-s", "-", "-f", "-i", "gruntas-test"]).arg(program).output().unwrap();
        assert!(out.status.success(), "codesign {}: {}", program.display(), String::from_utf8_lossy(&out.stderr));
    }
}
