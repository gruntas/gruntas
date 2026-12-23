//! W1's seeded machine (R-BRD-10), for the weekly intuition test (T1):
//!
//! ```text
//! cargo run -p gruntas --features harness --example board_fixture -- /tmp/board
//! ```
//!
//! builds a fresh gruntas home under the directory given with 15 pieces of
//! work on one machine (crates/gruntas/tests/common/board_fixture.rs says
//! which), holds its daemon's socket open, and prints the environment to
//! run a debug `gruntas status --all` in. Then: name what needs you, from
//! the board's first group, in ten seconds. Ctrl-C ends it.

#[path = "../tests/common/board_fixture.rs"]
mod board_fixture;

fn main() {
    let Some(dir) = std::env::args().nth(1) else {
        eprintln!("usage: board_fixture <empty directory>");
        std::process::exit(2);
    };
    let root = std::path::PathBuf::from(dir);
    if root.read_dir().is_ok_and(|mut d| d.next().is_some()) {
        eprintln!("{} is not empty: give an empty directory", root.display());
        std::process::exit(2);
    }
    let f = board_fixture::build(&root);
    let _daemon = f.hold();
    println!("The seeded machine is up. In another terminal:\n");
    let env: Vec<String> = f
        .env()
        .into_iter()
        .map(|(k, v)| format!("{k}='{}'", v.replace('\'', "'\\''")))
        .collect();
    println!(
        "  env -i {} target/debug/gruntas status --all\n",
        env.join(" ")
    );
    println!("Ctrl-C ends it.");
    loop {
        std::thread::park();
    }
}
