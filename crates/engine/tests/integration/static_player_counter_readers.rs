//! CR 122.1 + CR 611.3a: a static ability that reads a counter on a player is
//! not locked in. Kalemne, Disciple of Iroas and Mycosynth Fiend change size the
//! moment the counters they count change, whichever production route writes
//! them: a cast trigger, an enters trigger, proliferate (CR 701.34a), or "loses
//! all counters". Every board drives real Oracle text through `apply()`.

use engine::game::scenario::{CastCommit, GameRunner, GameScenario, P0, P1};
use engine::types::ability::TargetRef;
use engine::types::actions::GameAction;
use engine::types::game_state::WaitingFor;
use engine::types::identifiers::ObjectId;
use engine::types::mana::ManaCost;
use engine::types::phase::Phase;
use engine::types::player::{PlayerCounterKind, PlayerId};

const KALEMNE: &str = "Double strike, vigilance\nWhenever you cast a creature spell with mana \
value 5 or greater, you get an experience counter.\nKalemne gets +1/+1 for each experience \
counter you have.";
const DAXOS_THE_RETURNED: &str = "Whenever you cast an enchantment spell, you get an experience \
counter.\n{1}{W}{B}: Create a white and black Spirit enchantment creature token. It has \"This \
creature's power and toughness are each equal to the number of experience counters you have.\"";
const GHOSTLY_PRISON: &str = "Creatures can't attack you unless their controller pays {2} for \
each creature they control that's attacking you.";
const MYCOSYNTH_FIEND: &str =
    "This creature gets +1/+1 for each poison counter your opponents have.";
const ICHOR_RATS: &str = "Infect (This creature deals damage to creatures in the form of -1/-1 \
counters and to players in the form of poison counters.)\nWhen this creature enters, each \
player gets a poison counter.";
const TEZZERETS_GAMBIT: &str = "({U/P} can be paid with either {U} or 2 life.)\nDraw two cards, \
then proliferate. (Choose any number of permanents and/or players, then give each another \
counter of each kind already there.)";
const FINAL_ACT: &str = "Choose one or more \u{2014}\n\
\u{2022} Destroy all creatures.\n\
\u{2022} Destroy all planeswalkers.\n\
\u{2022} Destroy all battles.\n\
\u{2022} Exile all graveyards.\n\
\u{2022} Each opponent loses all counters.";
/// Final Act's "Each opponent loses all counters." mode, in printed order.
const LOSES_ALL_COUNTERS_MODE: usize = 4;

fn counters(runner: &GameRunner, player: PlayerId, kind: PlayerCounterKind) -> u32 {
    runner
        .state()
        .players
        .iter()
        .find(|p| p.id == player)
        .expect("the player exists")
        .player_counter(&kind)
}

/// Scaffolding (not under test): counters a player starts with, set before the
/// first action so the first layer pass reads them.
fn start_with(runner: &mut GameRunner, player: PlayerId, kind: PlayerCounterKind, count: u32) {
    runner
        .state_mut()
        .players
        .iter_mut()
        .find(|p| p.id == player)
        .expect("the player exists")
        .add_player_counters(&kind, count);
}

fn power_toughness(runner: &GameRunner, id: ObjectId) -> (Option<i32>, Option<i32>) {
    let object = &runner.state().objects[&id];
    (object.power, object.toughness)
}

fn committed_power_toughness(commit: &CastCommit<'_>, id: ObjectId) -> (Option<i32>, Option<i32>) {
    let object = &commit.state().objects[&id];
    (object.power, object.toughness)
}

fn assert_settled(runner: &GameRunner) {
    assert!(
        runner.state().stack.is_empty(),
        "stack: {:?}",
        runner.stack_names()
    );
    assert!(
        matches!(runner.state().waiting_for, WaitingFor::Priority { .. }),
        "{:?}",
        runner.state().waiting_for
    );
}

fn add_kalemne(scenario: &mut GameScenario, player: PlayerId) -> ObjectId {
    scenario
        .add_creature_from_oracle(player, "Kalemne, Disciple of Iroas", 3, 3, KALEMNE)
        .from_oracle_text_with_keywords(&["Double strike", "Vigilance"], KALEMNE)
        .id()
}

fn add_fiend(scenario: &mut GameScenario, player: PlayerId) -> ObjectId {
    scenario
        .add_creature_from_oracle(player, "Mycosynth Fiend", 2, 2, MYCOSYNTH_FIEND)
        .id()
}

/// CR 122.1 + CR 611.3a: Daxos's cast trigger gives P0 an experience counter
/// while Ghostly Prison is still on the stack, and Kalemne grows the moment it
/// does. Ghostly Prison entering afterwards is no help: that entry re-derives
/// only the entering object.
#[test]
fn kalemne_grows_when_a_cast_trigger_gives_experience() {
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let kalemne = add_kalemne(&mut scenario, P0);
    scenario.add_creature_from_oracle(P0, "Daxos the Returned", 2, 2, DAXOS_THE_RETURNED);
    // Scaffolding (not under test): Ghostly Prison costs {0}.
    let prison = scenario
        .add_enchantment_to_hand_from_oracle(P0, "Ghostly Prison", GHOSTLY_PRISON)
        .with_mana_cost(ManaCost::generic(0))
        .id();
    let mut runner = scenario.build();

    runner.cast(prison).resolve();
    assert_settled(&runner);
    assert_eq!(counters(&runner, P0, PlayerCounterKind::Experience), 1);
    assert_eq!(power_toughness(&runner, kalemne), (Some(4), Some(4)));
}

/// CR 122.1f + CR 611.3a: Ichor Rats gives each player a poison counter. P0's
/// Mycosynth Fiend counts only its opponents' poison (one, not two), and P0's
/// Kalemne keeps reading experience only: a poison counter is another kind.
#[test]
fn an_enters_trigger_poisoning_each_player_moves_only_the_poison_reader() {
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let fiend = add_fiend(&mut scenario, P0);
    let kalemne = add_kalemne(&mut scenario, P0);
    // Scaffolding (not under test): Ichor Rats costs {0}.
    let rats = scenario
        .add_creature_to_hand_from_oracle(P0, "Ichor Rats", 2, 1, ICHOR_RATS)
        .from_oracle_text_with_keywords(&["Infect"], ICHOR_RATS)
        .with_mana_cost(ManaCost::generic(0))
        .id();
    let mut runner = scenario.build();
    start_with(&mut runner, P0, PlayerCounterKind::Experience, 2);

    let commit = runner.cast(rats).commit();
    assert_eq!(
        committed_power_toughness(&commit, fiend),
        (Some(2), Some(2))
    );
    assert_eq!(
        committed_power_toughness(&commit, kalemne),
        (Some(5), Some(5))
    );
    commit.resolve();
    assert_settled(&runner);

    assert_eq!(counters(&runner, P0, PlayerCounterKind::Poison), 1);
    assert_eq!(counters(&runner, P1, PlayerCounterKind::Poison), 1);
    assert_eq!(
        power_toughness(&runner, fiend),
        (Some(3), Some(3)),
        "your opponents' poison only"
    );
    assert_eq!(
        power_toughness(&runner, kalemne),
        (Some(5), Some(5)),
        "poison is not experience"
    );
}

/// Pass priority until the committed spell resolves, answering its proliferate
/// prompt with `chosen`.
fn resolve_proliferating(mut commit: CastCommit<'_>, spell: ObjectId, chosen: &[PlayerId]) {
    let mut answered = false;
    for _ in 0..20 {
        let action = match &commit.state().waiting_for {
            WaitingFor::ProliferateChoice { player, eligible } => {
                assert_eq!(*player, P0, "the caster proliferates");
                let targets: Vec<TargetRef> =
                    chosen.iter().copied().map(TargetRef::Player).collect();
                assert!(targets.iter().all(|target| eligible.contains(target)));
                answered = true;
                GameAction::SelectTargets { targets }
            }
            WaitingFor::Priority { .. }
                if commit.state().stack.iter().all(|entry| entry.id != spell) =>
            {
                assert!(answered, "the proliferate prompt was answered");
                return;
            }
            WaitingFor::Priority { .. } => GameAction::PassPriority,
            other => panic!("unexpected prompt: {other:?}"),
        };
        commit.act(action).expect("the action is legal");
    }
    panic!("the spell did not resolve");
}

/// CR 701.34a + CR 611.3a (Daxos ruling: experience counters gained by
/// proliferating are experience counters like any other): Tezzeret's Gambit
/// draws first and proliferates last, choosing P0 and P1, so each gets one more
/// experience counter, and Kalemne reads only P0's. (A proliferate spell that
/// draws after proliferating moves a card to a hand, which re-derives every
/// layer on its own and would hide a stale reader.)
#[test]
fn proliferate_grows_the_experience_reader_by_its_controllers_count() {
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let kalemne = add_kalemne(&mut scenario, P0);
    scenario.with_library_top(P0, &["Island", "Island"]);
    // Scaffolding (not under test): Tezzeret's Gambit costs {0}.
    let gambit = scenario
        .add_spell_to_hand_from_oracle(P0, "Tezzeret's Gambit", false, TEZZERETS_GAMBIT)
        .with_mana_cost(ManaCost::generic(0))
        .id();
    let mut runner = scenario.build();
    start_with(&mut runner, P0, PlayerCounterKind::Experience, 1);
    start_with(&mut runner, P1, PlayerCounterKind::Experience, 3);

    let commit = runner.cast(gambit).commit();
    assert_eq!(
        committed_power_toughness(&commit, kalemne),
        (Some(4), Some(4))
    );
    resolve_proliferating(commit, gambit, &[P0, P1]);
    assert_settled(&runner);

    assert_eq!(counters(&runner, P0, PlayerCounterKind::Experience), 2);
    assert_eq!(counters(&runner, P1, PlayerCounterKind::Experience), 4);
    assert_eq!(
        power_toughness(&runner, kalemne),
        (Some(5), Some(5)),
        "your experience counters only"
    );
}

/// CR 122.1 + CR 611.3a: Final Act's "Each opponent loses all counters" takes
/// P1's poison counters away, and Mycosynth Fiend shrinks with them; the caster
/// is no opponent, so P0's Kalemne keeps its experience bonus.
#[test]
fn losing_all_counters_shrinks_the_poison_reader() {
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let fiend = add_fiend(&mut scenario, P0);
    let kalemne = add_kalemne(&mut scenario, P0);
    // Scaffolding (not under test): Final Act costs {0}.
    let final_act = scenario
        .add_spell_to_hand_from_oracle(P0, "Final Act", false, FINAL_ACT)
        .with_mana_cost(ManaCost::generic(0))
        .id();
    let mut runner = scenario.build();
    start_with(&mut runner, P1, PlayerCounterKind::Poison, 3);
    start_with(&mut runner, P1, PlayerCounterKind::Experience, 2);
    start_with(&mut runner, P0, PlayerCounterKind::Experience, 1);

    let commit = runner
        .cast(final_act)
        .modes(&[LOSES_ALL_COUNTERS_MODE])
        .commit();
    assert_eq!(
        committed_power_toughness(&commit, fiend),
        (Some(5), Some(5))
    );
    assert_eq!(
        committed_power_toughness(&commit, kalemne),
        (Some(4), Some(4))
    );
    commit.resolve();
    assert_settled(&runner);

    assert_eq!(counters(&runner, P1, PlayerCounterKind::Poison), 0);
    assert_eq!(counters(&runner, P1, PlayerCounterKind::Experience), 0);
    assert_eq!(counters(&runner, P0, PlayerCounterKind::Experience), 1);
    assert_eq!(power_toughness(&runner, fiend), (Some(2), Some(2)));
    assert_eq!(
        power_toughness(&runner, kalemne),
        (Some(4), Some(4)),
        "the caster is no opponent"
    );
}
