//! `relay_ticket::now`: the clock the CLI judges relay tickets by, which
//! gruntas-core takes from its caller.

/// The system clock, in unix seconds: the `now` the core's `verify` takes
/// from its caller. 0 for a clock set before 1970.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
