//! Lists and decisions' host commands, as the owning daemon answers them
//! (lists-and-decisions spec, D6, D8–D10, D12): `lists`, this machine's
//! lists and decisions, and `decide`, an answer to one of its decisions.
//! Delivered as every host command is (`super::commands`) and answered on
//! the command's own thread; an answer too big for 4 KB goes in the
//! command's answer record on its way out.
//!
//! A `decide` is told `from`, the device that sent it as the command
//! opened: the answerer's device (D10), never what the command claims.
//!
//! Each slice fills its own: `lists` (LD02), `decide` (LD04). Until a
//! slice lands, its answer is `not_yet`, naming the ticket.

use super::auto::Config;
use gruntas_client::e2e::DeviceId;
use gruntas_client::host_command::{refusal, DecideRequest, HostAnswer, ListsQuery};

/// The answer to `lists`: `HostAnswer::Lists`.
pub(crate) fn lists(_c: &Config, _query: &ListsQuery) -> HostAnswer {
    not_yet("lists", "LD02")
}

/// The answer to `decide` from the device `from`: `HostAnswer::Decided`,
/// or refused with a `lists::Refusal`'s code.
pub(crate) fn decide(_c: &Config, _from: &DeviceId, _request: DecideRequest) -> HostAnswer {
    not_yet("decide", "LD04")
}

/// The answer of a slice not built yet.
fn not_yet(what: &str, ticket: &str) -> HostAnswer {
    HostAnswer::refused(refusal::NOT_YET, format!("this machine's gruntas does not answer {what} yet ({ticket})"))
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "LD02: a lists command answers this machine's lists with their counts, holder health and open decisions, one list's tasks in pages of 50"]
    fn ld02_lists_answers_the_machines_lists_and_a_page_of_tasks() {
        unimplemented!("LD02")
    }

    #[test]
    #[ignore = "LD04: a decide is recorded with the sending device and the person's user id; the same answer again succeeds, a different one is refused already_answered naming the winner"]
    fn ld04_the_first_answer_wins_and_records_who_gave_it() {
        unimplemented!("LD04")
    }

    #[test]
    #[ignore = "LD04: a decide is held to the decide setting (children, attended, any) as a steer of the holder would be, a free-text answer to steer too, and the asking session never answers its own"]
    fn ld04_decide_is_held_to_the_decide_and_steer_settings() {
        unimplemented!("LD04")
    }
}
