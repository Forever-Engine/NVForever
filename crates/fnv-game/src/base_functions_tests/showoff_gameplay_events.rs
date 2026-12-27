#![cfg(test)]

//! Player events through the same compiled UDFs and game state as the command tests.
use super::*;
use crate::game::menus;

const QUEST_A: u32 = 0x930;
const QUEST_B: u32 = 0x931;
const SKILL_BOOK: FormId = FormId(0x932);
const LORE_BOOK: FormId = FormId(0x933);
const SKILL_REF: FormId = FormId(0xFF00_0202);

fn fixture() -> Fixture {
    let quest = |id, name: &str| {
        let mut subs = vec![sub(b"EDID", z(name)), sub(b"DATA", vec![0; 8])];
        for index in [10i32, 20, 30] {
            subs.push(sub(b"QOBJ", index.to_le_bytes().to_vec()));
            subs.push(sub(b"NNAM", z("Reach the overlook")));
        }
        record(b"QUST", 0, id, &subs)
    };
    let book = |id: FormId, name: &str, skill| {
        let mut data = vec![0; 10];
        data[1] = skill;
        record(b"BOOK", 0, id.0, &[sub(b"EDID", z(name)), sub(b"DATA", data)])
    };
    fixture_with_records(&[
        top(b"QUST", &[quest(QUEST_A, "FirstJourney"), quest(QUEST_B, "SecondJourney")].concat()),
        top(b"BOOK", &[book(SKILL_BOOK, "TestSkillGuns", 9), book(LORE_BOOK, "TestLore", 255)].concat()),
    ].concat())
}

fn query(g: &mut Game, body: &str) -> XVal {
    g.run_query(&format!("Begin Function {{}}\n{body}\nEnd"), Default::default()).unwrap()
}

fn num(g: &mut Game, key: &str) -> f64 {
    n(g, &format!("GetModLocalData \"{key}\""))
}

fn form(g: &mut Game, key: &str) -> FormId {
    let XVal::Ref(id) = query(g, &format!(r#"SetFunctionValue (GetModLocalData "{key}")"#)) else {
        panic!("expected ref for {key}")
    };
    FormId(id)
}

fn no_errors(g: &Game) {
    assert!(!g.events.iter().any(|e| matches!(e.kind, crate::trace::EventKind::ScriptError { .. })), "{:?}", g.events);
}

#[test]
fn stat_reports_committed_player_total_once() {
    let f = fixture();
    let mut g = game(&f);
    query(&mut g, r#"SetEventHandler "ShowOff:OnPCMiscStatChange" (Begin Function {int iCode, int iDelta, int iTotal}
SetModLocalData "stat.calls" ((GetModLocalData "stat.calls") + 1)
SetModLocalData "stat.actor" GetSelfAlt
SetModLocalData "stat.code" iCode
SetModLocalData "stat.delta" iDelta
SetModLocalData "stat.total" iTotal
SetModLocalData "stat.inside" (GetPCMiscStat "Locations Discovered")
End)"#);
    g.set_found_markers([FormId(101), FormId(102)]);
    assert_eq!(num(&mut g, "stat.calls"), 1.0);
    assert_eq!(form(&mut g, "stat.actor"), FormId::PLAYER_REF);
    assert_eq!(num(&mut g, "stat.code"), 1.0);
    assert_eq!(num(&mut g, "stat.delta"), 2.0);
    assert_eq!(num(&mut g, "stat.total"), 2.0);
    g.set_found_markers([FormId(102), FormId(103)]);
    query(&mut g, r#"ModPCMiscStat "Locations Discovered" 0
InitExtraMiscStat "Independent"
ModExtraMiscStat "Independent" 4
ModPCMiscStat "Locations Discovered" -1"#);
    assert_eq!(n(&mut g, r#"GetExtraMiscStat "Independent""#), 4.0);
    assert_eq!(num(&mut g, "stat.calls"), 2.0);
    assert_eq!(num(&mut g, "stat.delta"), -1.0);
    assert_eq!(num(&mut g, "stat.total"), 1.0);
    assert_eq!(num(&mut g, "stat.inside"), 1.0);
    g.count_stat(2, 0.0);
    g.count_stat(2, 0.5);
    g.count_stat(2, 0.5);
    assert_eq!(num(&mut g, "stat.calls"), 3.0);
    assert_eq!(num(&mut g, "stat.code"), 2.0);
    assert_eq!(num(&mut g, "stat.delta"), 1.0);
    no_errors(&g);
}

const WATCH_ADDED: &str = r#"SetModLocalData "added.calls" 0
SetEventHandlerAlt "ShowOff:OnQuestAdded" (Begin Function {ref rQuest}
SetModLocalData "added.calls" ((GetModLocalData "added.calls") + 1)
SetModLocalData "added.quest" rQuest
End)"#;

#[test]
fn journal_first_insertion_survives_hiding_and_reload() {
    let mut f = fixture();
    let q = FormId(QUEST_A);
    let def = f.data.quests.get_mut(&q).unwrap();
    def.name = Some("Le passage".into());
    def.stages.insert(1, vec![]);
    def.stages.insert(2, vec![]);
    let mut g = game(&f);
    query(&mut g, WATCH_ADDED);
    assert!(g.set_stage(q, 1));
    assert!(!g.set_stage(q, 1));
    assert!(!g.set_objective(q, 999, Some(true), None));
    assert!(g.set_objective(FormId(QUEST_B), 10, Some(true), None));
    assert_eq!(num(&mut g, "added.calls"), 0.0);
    assert!(g.set_objective(q, 10, Some(true), None));
    assert_eq!(form(&mut g, "added.quest"), q);
    assert!(g.set_stage(q, 2));
    for on in [true, false, true, false] {
        assert!(g.set_objective(q, 10, Some(on), None));
    }
    assert_eq!(num(&mut g, "added.calls"), 1.0);
    no_errors(&g);
    let saved = serde_json::from_slice(&serde_json::to_vec(&g.snapshot()).unwrap()).unwrap();
    let mut loaded = Game::restore(&f.data, World::new(&f.forms, &f.refs, Default::default()), GameConfig::default(), &saved).unwrap();
    query(&mut loaded, WATCH_ADDED);
    assert!(loaded.set_objective(q, 30, Some(true), None));
    assert_eq!(num(&mut loaded, "added.calls"), 0.0);
    no_errors(&loaded);
}

#[test]
fn completed_objective_can_insert_a_quest() {
    let mut f = fixture();
    let q = FormId(QUEST_B);
    f.data.quests.get_mut(&q).unwrap().name = Some("Another journal entry".into());
    let mut g = game(&f);
    query(&mut g, WATCH_ADDED);
    assert!(g.set_objective(q, 20, None, Some(true)));
    assert!(g.set_objective(q, 10, Some(true), None));
    assert_eq!(num(&mut g, "added.calls"), 1.0);
    assert_eq!(form(&mut g, "added.quest"), q);
    no_errors(&g);
}

#[test]
fn only_successful_player_reads_supply_the_base_book() {
    let f = fixture();
    let mut g = game(&f);
    g.world.place_as(SKILL_REF, SKILL_BOOK, None, [0.0; 3], [0.0; 3]).unwrap();
    query(&mut g, r#"SetModLocalData "reads" 0
SetEventHandler "ShowOff:OnReadBook" (Begin Function {ref rBook}
SetModLocalData "reads" ((GetModLocalData "reads") + 1)
SetModLocalData "reader" GetSelfAlt
SetModLocalData "book" rBook
End)"#);
    g.menu = Some(menus::MESSAGE);
    g.menu_under = Some(menus::INVENTORY);
    g.boxes.push(FormId(0x999));
    assert!(!g.show_book_menu(SKILL_BOOK, Some(SKILL_REF), true));
    g.boxes.clear();
    g.menu = None;
    g.menu_under = None;
    assert!(g.show_book_menu(SKILL_BOOK, Some(SKILL_REF), true));
    assert_eq!(g.close_menu(), Some(menus::BOOK));
    assert!(g.show_book_menu(SKILL_BOOK, Some(SKILL_REF), true));
    assert!(g.take_open_book().unwrap());
    let _ = g.close_menu();
    assert!(g.read_book(FormId::PLAYER_REF, LORE_BOOK).is_none());
    assert!(g.read_book(MEMBER_A, SKILL_BOOK).is_some());
    let reads = |g: &mut Game<'_>| query(g, r#"SetFunctionValue (GetModLocalData "reads")"#);
    assert_eq!(reads(&mut g), XVal::Num(0.0));
    run(&mut g, "PlayerRef.EquipItem TestSkillGuns");
    assert_eq!(reads(&mut g), XVal::Num(1.0));
    assert_eq!(form(&mut g, "reader"), FormId::PLAYER_REF);
    assert_eq!(form(&mut g, "book"), SKILL_BOOK);
    no_errors(&g);
}

#[test]
fn existing_journal_entries_do_not_replay_for_late_listeners_or_older_saves() {
    let mut f = fixture();
    let q = FormId(QUEST_A);
    f.data.quests.get_mut(&q).unwrap().name = Some("Earlier entry".into());
    let mut g = game(&f);
    assert!(g.set_objective(q, 10, Some(true), None));
    assert!(g.quests[&q].journal_added);
    // A pre-marker save has visible objectives but defaults the new field to false.
    g.quests.get_mut(&q).unwrap().journal_added = false;
    query(&mut g, WATCH_ADDED);
    assert!(g.set_objective(q, 10, Some(false), None));
    assert!(g.set_objective(q, 20, Some(true), None));
    assert_eq!(num(&mut g, "added.calls"), 0.0);
    no_errors(&g);
}
