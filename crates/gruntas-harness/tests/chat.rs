//! The chat on the daemons (the chat-first Telegram spec): rings that carry
//! their content and buttons, replies and presses answering decisions and
//! messaging sessions, follow-ups, Gruntas answering and acting on what the
//! person writes. Each test is a later ticket's acceptance criterion, landed
//! ignored by TC01 and named with its ticket (`tcNN_`), for that ticket to
//! fill in and un-ignore. They build on `gruntas_client::chat`: the wire
//! shapes (`ChatUpdate`, `ChatSend`, `AssistantFlag`), `ChatUpdate::act`
//! (what an update asks, D2), `ChatAct::admit` (the `remote` and
//! reversibility check, D3, D6, D16) and `assistant::basis::Cites::Chat`
//! (D14). The relay's (TC02) are in web/ring/src/relay.test.ts, the Mini
//! App's (TC07) in web/keys/test/e2e.test.mjs.

// TC03 — Ring with the question and its options, answer by a tap or a reply.

#[test]
#[ignore = "TC03: tapping an option on a reversible decision's ring answers it on its machine, via telegram, and the message becomes \"Answered: <option>.\" with no buttons"]
fn tc03_a_tapped_option_answers_a_reversible_decision_and_the_ring_shows_the_answer() {
    unimplemented!("TC03")
}

#[test]
#[ignore = "TC03: replying to a reversible decision's ring in own words answers it with those words"]
fn tc03_a_reply_in_own_words_answers_a_reversible_decision() {
    unimplemented!("TC03")
}

#[test]
#[ignore = "TC03: a decision not marked reversible rings with only \"Approve with Face ID\""]
fn tc03_a_decision_not_marked_reversible_shows_only_approve_with_face_id() {
    unimplemented!("TC03")
}

#[test]
#[ignore = "TC03: a machine at remote off refuses the tap in words naming the command that raises it"]
fn tc03_a_machine_at_remote_off_refuses_the_tap_naming_the_command() {
    unimplemented!("TC03")
}

#[test]
#[ignore = "TC03: a digest has one labelled line and button per folded item, and each sends that item in full"]
fn tc03_a_digest_has_one_button_per_folded_item_that_sends_it_in_full() {
    unimplemented!("TC03")
}

// TC04 — Message a session by replying, and report back what it did.

#[test]
#[ignore = "TC04: replying to a session's follow-up delivers the text to it, recorded with via telegram and the chat message's id"]
fn tc04_a_reply_to_a_sessions_follow_up_delivers_to_it_with_the_chat_message_id() {
    unimplemented!("TC04")
}

#[test]
#[ignore = "TC04: after that message the session's finish posts one follow-up with its status summary; a later finish posts nothing unless messaged again"]
fn tc04_a_messaged_session_reports_its_first_finish_once() {
    unimplemented!("TC04")
}

#[test]
#[ignore = "TC04: a session that asks a decision after the message posts the follow-up with the decision's buttons, and no separate ring"]
fn tc04_a_decision_asked_after_the_message_comes_as_the_follow_up_not_a_ring() {
    unimplemented!("TC04")
}

#[test]
#[ignore = "TC04: a Codex session answers in one line why it can't be steered"]
fn tc04_a_codex_session_says_in_one_line_why_it_cant_be_steered() {
    unimplemented!("TC04")
}

// TC05 — Have Gruntas answer what the person writes in the chat.

#[test]
#[ignore = "TC05: free text gets typing and a reply within about 10 seconds on an idle machine, or \"Working on it…\" first"]
fn tc05_free_text_gets_typing_then_a_reply_or_working_on_it() {
    unimplemented!("TC05")
}

#[test]
#[ignore = "TC05: a question about status is answered from the machines' status; a transcript is read only from machines at remote full"]
fn tc05_status_is_answered_and_transcripts_read_only_at_remote_full() {
    unimplemented!("TC05")
}

#[test]
#[ignore = "TC05: a second question can refer to the first (\"and the other one?\") within 24 hours"]
fn tc05_a_follow_up_question_has_the_last_24_hours_as_context() {
    unimplemented!("TC05")
}

#[test]
#[ignore = "TC05: the designation flag is announced on gruntas assistant on, withdrawn on off, and moved on move"]
fn tc05_the_designation_flag_follows_on_off_and_move() {
    unimplemented!("TC05")
}

#[test]
#[ignore = "TC05: the 201st chat request in a day is answered with one line saying the cap and when it resets"]
fn tc05_the_201st_request_in_a_day_says_the_cap_and_when_it_resets() {
    unimplemented!("TC05")
}

// TC06 — Let Gruntas act on what the person writes: message, interrupt, answer.

#[test]
#[ignore = "TC06: \"Tell <session> to <x>\" delivers to that session and replies with what was sent and to whom; the act is in the ledger with the chat message id"]
fn tc06_tell_a_session_delivers_and_the_ledger_has_the_chat_message_id() {
    unimplemented!("TC06")
}

#[test]
#[ignore = "TC06: \"Stop <session>\" interrupts it; with nothing running it says so"]
fn tc06_stop_a_session_interrupts_it_or_says_nothing_runs() {
    unimplemented!("TC06")
}

#[test]
#[ignore = "TC06: \"Answer <decision> with <option>\" answers a reversible decision; a non-reversible one gets the Face ID button"]
fn tc06_answer_a_reversible_decision_or_send_the_face_id_button() {
    unimplemented!("TC06")
}

#[test]
#[ignore = "TC06: two sessions matching the words get a question back, not an act"]
fn tc06_an_ambiguous_target_gets_a_question_back() {
    unimplemented!("TC06")
}

#[test]
#[ignore = "TC06: a target with assistant off, out of reach, or below the needed remote refuses, and Gruntas relays the refusal in words"]
fn tc06_a_target_that_refuses_is_relayed_in_words() {
    unimplemented!("TC06")
}
