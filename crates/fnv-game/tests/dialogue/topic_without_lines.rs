//! A topic with a name but no line of its own, reached only through a line it shares
//! (INFC / INFX, "Shared Infos", dialogue.md §1.2), offered in the topic list after an
//! answer adds it (#10550). The shape of Veronica's first talk at the 188, with our own ids
//! and texts [observed: p168na-p168nd, FalloutNV.esm]:
//!
//! - her question offers "Go ahead" (Say Once) and a refusal;
//! - the refusal adds a topic that has a name but no line, and whose record connects it
//!   to the line of "Go ahead";
//! - the original offers that topic beside Goodbye, in that talk and in later ones.

use super::*;

const T_ASKS: u32 = 0xC70;
const T_GO_AHEAD: u32 = 0xC71;
const T_REFUSE: u32 = 0xC72;
const T_COME_BACK: u32 = 0xC73;
const ASKS: u32 = 0xC80;
const GO_AHEAD: u32 = 0xC81;
const REFUSED: u32 = 0xC82;

fn line(id: u32, text: &'static str) -> L {
    L { id, quest: QA, speaker: Some(NPC1), responses: vec![(1, text, 0)], ..L::default() }
}

fn fixture_10550() -> Fixture {
    let asks = topic(T_ASKS, "RecruitAsks", "May I come?", topic_type::TOPIC, 0, 50.0, vec![L { choices: vec![T_GO_AHEAD, T_REFUSE], ..line(ASKS, "May I?") }]);
    let go = topic(T_GO_AHEAD, "RecruitGoAhead", "Go ahead.", topic_type::TOPIC, 0, 50.0, vec![L { flags: info_flag::SAY_ONCE, ..line(GO_AHEAD, "Then let's go.") }]);
    let refuse = topic(T_REFUSE, "RecruitRefuse", "Some other time.", topic_type::TOPIC, 0, 50.0, vec![L { add: vec![T_COME_BACK], ..line(REFUSED, "Your loss.") }]);
    let back = topic_sharing(T_COME_BACK, "RecruitComeBack", "About coming along...", topic_type::TOPIC, 0, 50.0, &[(QA, GO_AHEAD, 0)], vec![]);
    fixture_bytes(&[plugin_bytes(), top(b"DIAL", &[asks, go, refuse, back].concat())].concat())
}

/// After the refusal the topic that has no line of its own is offered with the topic list,
/// in that talk and in the next one, and choosing it says the line it shares
/// [hypothesis, `GameData::lines_tried`: probe p212 asks what the original says].
#[test]
fn a_topic_with_no_line_of_its_own_is_offered_by_the_line_it_shares() {
    let f = fixture_10550();
    assert!(f.data.lines_by_priority(FormId(T_COME_BACK)).is_empty(), "no line of its own");
    assert_eq!(f.data.lines_tried(FormId(T_COME_BACK)), vec![FormId(GO_AHEAD)]);
    let mut g = game(&f);
    assert_eq!(g.start_dialogue(actor(), Some(FormId(T_ASKS))), Ok(FormId(ASKS)));
    listen(&mut g);
    assert_eq!(pick(&mut g, T_REFUSE), FormId(REFUSED));
    listen(&mut g);
    assert!(offered(&g).contains(&T_COME_BACK), "in that talk: {:X?}", offered(&g));
    assert!(g.dialogue_choices().iter().any(|c| c.goodbye), "beside a Goodbye: {:X?}", offered(&g));
    assert!(g.end_dialogue());
    // A later talk opens with the greeting that leads to the topic list (`at_topic_list`).
    g.said.insert((actor(), FormId(A_FIRST)));
    assert_eq!(g.start_dialogue(actor(), None), Ok(FormId(A_LATER)));
    listen(&mut g);
    assert!(offered(&g).contains(&T_COME_BACK), "in a later talk: {:X?}", offered(&g));
    assert_eq!(pick(&mut g, T_COME_BACK), FormId(GO_AHEAD), "says the line it shares");
}
