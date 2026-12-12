//! CR 607.2c: "tokens created with [this object]" names the objects that the
//! object's linked activated or triggered ability put onto the battlefield.
//! A token's birth latches the pair of the resolving ability (its source's
//! push-time incarnation and characteristic set, CR 113.7a + CR 400.7), and
//! every token of the modified creation event is created with the source,
//! including the tokens a replacement substitutes or appends (CR 614.6). A
//! token that a replacement's own work makes, or that an entering copy's
//! as-enters work makes (Devour, CR 702.82a + CR 614.1c), is not. The link is
//! not a copiable value (CR 707.2).

use std::collections::BTreeSet;

use engine::game::game_object::LinkedAbilitySource;
use engine::game::scenario::{GameRunner, GameScenario, P0, P1};
use engine::game::scenario_db::GameScenarioDbExt;
use engine::types::ability::{CharacteristicSetRef, ChosenAttribute, ShieldKind, TargetRef};
use engine::types::actions::GameAction;
use engine::types::counter::CounterType;
use engine::types::events::GameEvent;
use engine::types::game_state::{GameState, WaitingFor};
use engine::types::identifiers::{ObjectId, ObjectIncarnationRef};
use engine::types::keywords::Keyword;
use engine::types::mana::{ManaType, ManaUnit};
use engine::types::phase::Phase;
use engine::types::player::PlayerId;
use engine::types::resolved_commands::{
    ResolvedRulesCommand, ResolvedTokenBody, ResolvedTokenCreationCommand,
};
use engine::types::zones::Zone;

use crate::support::shared_card_db;

/// Saproling Burst, verbatim Oracle text.
const SAPROLING_BURST: &str = "Fading 7 (This enchantment enters with seven fade counters on it. At the beginning of your upkeep, remove a fade counter from it. If you can't, sacrifice it.)\nRemove a fade counter from this enchantment: Create a green Saproling creature token. It has \"This token's power and toughness are each equal to the number of fade counters on Saproling Burst.\"\nWhen this enchantment leaves the battlefield, destroy all tokens created with this enchantment. They can't be regenerated.";

/// Tombstone Stairwell, verbatim Oracle text.
const TOMBSTONE_STAIRWELL: &str = "Cumulative upkeep {1}{B} (At the beginning of your upkeep, put an age counter on this permanent, then sacrifice it unless you pay its upkeep cost for each age counter on it.)\nAt the beginning of each upkeep, if this enchantment is on the battlefield, each player creates a 2/2 black Zombie creature token with haste named Tombspawn for each creature card in their graveyard.\nAt the beginning of each end step and when this enchantment leaves the battlefield, destroy all tokens created with this enchantment. They can't be regenerated.";

/// Dual Nature, verbatim Oracle text.
const DUAL_NATURE: &str = "Whenever a nontoken creature enters, its controller creates a token that's a copy of that creature.\nWhenever a nontoken creature leaves the battlefield, exile all tokens with the same name as that creature.\nWhen this enchantment leaves the battlefield, exile all tokens created with this enchantment.";

const GLORIOUS_ANTHEM: &str = "Creatures you control get +1/+1.";
const RAISE_THE_ALARM: &str = "Create two 1/1 white Soldier creature tokens.";
const MENDING_TOUCH: &str = "Regenerate target creature.";
const DISENCHANT: &str = "Destroy target artifact or enchantment.";
const PARALLEL_LIVES: &str = "If an effect would create one or more tokens under your control, it creates twice that many of those tokens instead.";
const CACKLING_COUNTERPART: &str = "Create a token that's a copy of target creature you control.\nFlashback {5}{U}{U} (You may cast this card from your graveyard for its flashback cost. Then exile it.)";
const SPIKE_FEEDER: &str = "This creature enters with two +1/+1 counters on it.\n{2}, Remove a +1/+1 counter from this creature: Put a +1/+1 counter on target creature.\nRemove a +1/+1 counter from this creature: You gain 2 life.";
const CHATTERFANG: &str = "Forestwalk (This creature can't be blocked as long as defending player controls a Forest.)\nIf one or more tokens would be created under your control, those tokens plus that many 1/1 green Squirrel creature tokens are created instead.\n{B}, Sacrifice X Squirrels: Target creature gets +X/-X until end of turn.";
const DIVINE_VISITATION: &str = "If one or more creature tokens would be created under your control, that many 4/4 white Angel creature tokens with flying and vigilance are created instead.";
const MINION_OF_THE_WASTES: &str = "Trample\nAs this creature enters, pay any amount of life.\nMinion of the Wastes's power and toughness are each equal to the life paid as it entered.";
const KALITAS: &str = "Lifelink\nIf a nontoken creature an opponent controls would die, instead exile that card and create a 2/2 black Zombie creature token.\n{2}{B}, Sacrifice another Vampire or Zombie: Put two +1/+1 counters on Kalitas.";

// Loaded from the card database (verbatim Oracle text):
// Jinnie Fay, Jetmir's Second: "If you would create one or more tokens, you
// may instead create that many 2/2 green Cat creature tokens with haste or that
// many 3/1 green Dog creature tokens with vigilance."
// Esix, Fractal Bloom: "Flying\nThe first time you would create one or more
// tokens during each of your turns, you may instead choose a creature other
// than Esix and create that many tokens that are copies of that creature."
// Gluttonous Slime: "Flash\nDevour 1 (As this creature enters, you may
// sacrifice any number of creatures. It enters with that many +1/+1 counters
// on it.)"

fn mana(pool: &[(ManaType, usize)]) -> Vec<ManaUnit> {
    pool.iter()
        .flat_map(|&(color, count)| {
            (0..count).map(move |_| ManaUnit::new(color, ObjectId(0), false, vec![]))
        })
        .collect()
}

fn add_burst(scenario: &mut GameScenario, fade: u32) -> ObjectId {
    let burst = scenario
        .add_enchantment_from_oracle(P0, "Saproling Burst", SAPROLING_BURST)
        .from_oracle_text_with_keywords(&["Fading"], SAPROLING_BURST)
        .id();
    scenario.with_counter(burst, CounterType::Fade, fade);
    burst
}

fn add_instant(
    scenario: &mut GameScenario,
    player: PlayerId,
    name: &str,
    oracle: &str,
) -> ObjectId {
    scenario
        .add_spell_to_hand_from_oracle(player, name, true, oracle)
        .id()
}

/// CR 607.2c + CR 113.7a: the pair a token created by `source`'s own
/// activated or triggered ability latches: `source` as it is now on the
/// battlefield, with its own characteristics.
fn created_with(runner: &GameRunner, source: ObjectId) -> Option<LinkedAbilitySource> {
    let incarnation = runner.state().objects[&source].incarnation;
    Some(LinkedAbilitySource {
        creator: ObjectIncarnationRef::of(source, incarnation),
        characteristic_set: CharacteristicSetRef::Own,
    })
}

fn created(events: &[GameEvent], name: &str) -> Vec<ObjectId> {
    events
        .iter()
        .filter_map(|event| match event {
            GameEvent::TokenCreated {
                object_id,
                name: created_name,
                ..
            } if created_name == name => Some(*object_id),
            _ => None,
        })
        .collect()
}

fn battlefield_tokens(runner: &GameRunner) -> BTreeSet<ObjectId> {
    let state = runner.state();
    state
        .battlefield
        .iter()
        .copied()
        .filter(|id| state.objects[id].is_token)
        .collect()
}

/// The tokens on the battlefield now that were not in `before`, by id.
fn tokens_since(runner: &GameRunner, before: &BTreeSet<ObjectId>) -> Vec<ObjectId> {
    battlefield_tokens(runner)
        .difference(before)
        .copied()
        .collect()
}

fn named(runner: &GameRunner, ids: &[ObjectId], name: &str) -> Vec<ObjectId> {
    ids.iter()
        .copied()
        .filter(|id| runner.state().objects[id].name == name)
        .collect()
}

fn latch(runner: &GameRunner, id: ObjectId) -> Option<LinkedAbilitySource> {
    runner.state().objects[&id].linked_ability_source
}

fn on_battlefield(runner: &GameRunner, id: ObjectId) -> bool {
    runner.state().battlefield.contains(&id)
}

fn power_toughness(runner: &GameRunner, id: ObjectId) -> (Option<i32>, Option<i32>) {
    let object = &runner.state().objects[&id];
    (object.power, object.toughness)
}

fn has_live_regeneration_shield(runner: &GameRunner, id: ObjectId) -> bool {
    runner.state().objects[&id]
        .replacement_definitions
        .as_slice()
        .iter()
        .any(|replacement| {
            replacement.shield_kind == ShieldKind::Regeneration && !replacement.is_consumed
        })
}

/// The object left the battlefield for `to` in `events`.
fn left_for(events: &[GameEvent], id: ObjectId, to: Zone) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            GameEvent::ZoneChanged { object_id, from: Some(Zone::Battlefield), to: moved_to, .. }
                if *object_id == id && *moved_to == to
        )
    })
}

/// A prompt `settle` answered, with the source of the stack entry that was
/// resolving when it was raised.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Prompt {
    Replacement,
    Branch,
    CopyTarget(ObjectId),
    ZoneChoice {
        carrier: Option<ObjectId>,
        selected: Vec<ObjectId>,
    },
    PayAmount {
        source: ObjectId,
        carrier: Option<ObjectId>,
        amount: u32,
    },
}

/// The answers `settle` gives: an optional replacement is accepted and the
/// first branch chosen; each `EffectZoneChoice` (Devour) and each
/// `PayAmountChoice` takes the next declared answer.
#[derive(Default)]
struct Answers {
    zone_choices: Vec<Vec<ObjectId>>,
    copy_target: Option<ObjectId>,
    pay_amounts: Vec<u32>,
    seen: Vec<Prompt>,
}

/// Answer every prompt and pass priority until the stack is empty; returns
/// the events of every action taken.
fn settle(runner: &mut GameRunner, answers: &mut Answers) -> Vec<GameEvent> {
    let mut events = Vec::new();
    for _ in 0..200 {
        let carrier = runner
            .state()
            .resolving_stack_entry
            .as_ref()
            .map(|entry| entry.source_id);
        let action = match runner.state().waiting_for.clone() {
            WaitingFor::Priority { .. } if runner.state().stack.is_empty() => return events,
            WaitingFor::Priority { .. } => GameAction::PassPriority,
            WaitingFor::ReplacementChoice { .. } => {
                answers.seen.push(Prompt::Replacement);
                GameAction::ChooseReplacement { index: 0 }
            }
            WaitingFor::ChooseOneOfBranch { .. } => {
                answers.seen.push(Prompt::Branch);
                GameAction::ChooseBranch { index: 0 }
            }
            WaitingFor::CopyTargetChoice { valid_targets, .. } => {
                let target = answers
                    .copy_target
                    .filter(|target| valid_targets.contains(target))
                    .expect("the declared copy target is offered");
                answers.seen.push(Prompt::CopyTarget(target));
                GameAction::ChooseTarget {
                    target: Some(TargetRef::Object(target)),
                }
            }
            WaitingFor::EffectZoneChoice { cards, .. } => {
                assert!(
                    !answers.zone_choices.is_empty(),
                    "an undeclared EffectZoneChoice was raised"
                );
                let selected = answers.zone_choices.remove(0);
                assert!(
                    selected.iter().all(|card| cards.contains(card)),
                    "the declared selection is offered: {selected:?} of {cards:?}"
                );
                answers.seen.push(Prompt::ZoneChoice {
                    carrier,
                    selected: selected.clone(),
                });
                GameAction::SelectCards { cards: selected }
            }
            WaitingFor::PayAmountChoice { source_id, .. } => {
                assert!(
                    !answers.pay_amounts.is_empty(),
                    "an undeclared PayAmountChoice was raised"
                );
                let amount = answers.pay_amounts.remove(0);
                answers.seen.push(Prompt::PayAmount {
                    source: source_id,
                    carrier,
                    amount,
                });
                GameAction::SubmitPayAmount { amount }
            }
            other => panic!("unexpected prompt {other:?}"),
        };
        events.extend(
            runner
                .act(action)
                .expect("the engine accepts the answer")
                .events,
        );
    }
    panic!("the game did not settle");
}

/// CR 603.10a: Disenchant destroys `source`, then its leaves trigger resolves.
/// Returns the events from the cast to the empty stack.
fn destroy_with_disenchant(
    runner: &mut GameRunner,
    disenchant: ObjectId,
    source: ObjectId,
) -> Vec<GameEvent> {
    runner.cast(disenchant).target_object(source).commit();
    let events = settle(runner, &mut Answers::default());
    assert_eq!(
        runner.state().objects[&source].zone,
        Zone::Graveyard,
        "reach: Disenchant destroyed the source"
    );
    events
}

fn token_births_since(state: &GameState, start: usize) -> Vec<ResolvedTokenCreationCommand> {
    state
        .resolved_rules_journal
        .entries()
        .iter()
        .skip(start)
        .filter_map(|entry| entry.command.clone())
        .filter_map(|command| match command {
            ResolvedRulesCommand::TokenCreation(command) => Some(*command),
            _ => None,
        })
        .collect()
}

fn birth_of(
    births: &[ResolvedTokenCreationCommand],
    id: ObjectId,
) -> &ResolvedTokenCreationCommand {
    let matching: Vec<_> = births
        .iter()
        .filter(|birth| birth.object.object_id == id)
        .collect();
    assert_eq!(matching.len(), 1, "exactly one journaled birth of {id:?}");
    matching[0]
}

/// Criterion 4: when Saproling Burst leaves, its trigger destroys every token
/// created with it, through a regeneration shield (CR 701.19c), and leaves
/// other tokens alone.
#[test]
fn saproling_burst_leaving_destroys_only_its_tokens_through_a_shield() {
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let burst = add_burst(&mut scenario, 7);
    scenario.add_enchantment_from_oracle(P0, "Glorious Anthem", GLORIOUS_ANTHEM);
    let alarm = add_instant(&mut scenario, P0, "Raise the Alarm", RAISE_THE_ALARM);
    let mending = add_instant(&mut scenario, P0, "Mending Touch", MENDING_TOUCH);
    let disenchant = add_instant(&mut scenario, P0, "Disenchant", DISENCHANT);
    let mut runner = scenario.build();
    let link = created_with(&runner, burst);

    let mut saprolings = created(runner.activate(burst, 0).resolve().events(), "Saproling");
    saprolings.extend(created(
        runner.activate(burst, 0).resolve().events(),
        "Saproling",
    ));
    assert_eq!(
        saprolings.len(),
        2,
        "reach: each activation created one Saproling"
    );
    let soldiers = created(runner.cast(alarm).resolve().events(), "Soldier");
    assert_eq!(
        soldiers.len(),
        2,
        "reach: Raise the Alarm created two Soldiers"
    );
    let shielded = saprolings[0];
    runner.cast(mending).target_object(shielded).resolve();

    runner.cast(disenchant).target_object(burst).commit();
    for _ in 0..16 {
        let state = runner.state();
        if state.objects[&burst].zone == Zone::Graveyard && !state.stack.is_empty() {
            break;
        }
        runner
            .act(GameAction::PassPriority)
            .expect("passing priority is accepted");
    }
    assert_eq!(
        runner.state().objects[&burst].zone,
        Zone::Graveyard,
        "reach: Disenchant destroyed the Burst"
    );
    assert_eq!(
        runner.stack_names(),
        vec!["Saproling Burst".to_string()],
        "reach: the leaves trigger waits on the stack"
    );
    for &saproling in &saprolings {
        assert!(on_battlefield(&runner, saproling));
        assert_eq!(
            power_toughness(&runner, saproling),
            (Some(1), Some(1)),
            "the Burst in the graveyard has no fade counters; the Anthem keeps the Saproling alive"
        );
        assert_eq!(
            latch(&runner, saproling),
            link,
            "CR 607.2c: the Saproling is created with the Burst"
        );
    }
    assert!(
        has_live_regeneration_shield(&runner, shielded),
        "reach: Mending Touch shields the first Saproling"
    );
    for &soldier in &soldiers {
        assert_eq!(
            latch(&runner, soldier),
            None,
            "a spell's token is created with no source"
        );
    }

    let events = settle(&mut runner, &mut Answers::default());
    for &saproling in &saprolings {
        assert!(
            !on_battlefield(&runner, saproling),
            "CR 607.2c: every Saproling created with the Burst is destroyed"
        );
        assert!(
            left_for(&events, saproling, Zone::Graveyard),
            "CR 701.8a + CR 701.19c: the Saproling is destroyed and can't be regenerated"
        );
    }
    for &soldier in &soldiers {
        assert!(
            on_battlefield(&runner, soldier),
            "the Soldiers are not created with the Burst"
        );
        assert_eq!(power_toughness(&runner, soldier), (Some(2), Some(2)));
        assert_eq!(latch(&runner, soldier), None);
    }
}

/// CR 607.1 + CR 400.7: each Burst's trigger reads only the tokens its own
/// ability created, not those of another object with the same name and
/// controller.
#[test]
fn two_saproling_bursts_each_destroy_only_their_own_tokens() {
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let first = add_burst(&mut scenario, 7);
    let second = add_burst(&mut scenario, 7);
    scenario.add_enchantment_from_oracle(P0, "Glorious Anthem", GLORIOUS_ANTHEM);
    let disenchant = add_instant(&mut scenario, P0, "Disenchant", DISENCHANT);
    let mut runner = scenario.build();
    let first_link = created_with(&runner, first);
    let second_link = created_with(&runner, second);

    let first_saprolings = created(runner.activate(first, 0).resolve().events(), "Saproling");
    let second_saprolings = created(runner.activate(second, 0).resolve().events(), "Saproling");
    assert_eq!((first_saprolings.len(), second_saprolings.len()), (1, 1));
    let (first_saproling, second_saproling) = (first_saprolings[0], second_saprolings[0]);
    assert_eq!(latch(&runner, first_saproling), first_link);
    assert_eq!(latch(&runner, second_saproling), second_link);

    destroy_with_disenchant(&mut runner, disenchant, first);

    assert!(
        !on_battlefield(&runner, first_saproling),
        "the first Burst destroys its own Saproling"
    );
    assert!(
        on_battlefield(&runner, second_saproling),
        "the second Burst's Saproling is not created with the first"
    );
    assert_eq!(
        power_toughness(&runner, second_saproling),
        (Some(7), Some(7)),
        "six fade counters on the second Burst, plus the Anthem"
    );
    assert_eq!(latch(&runner, second_saproling), second_link);
}

/// CR 614.1a + CR 111.1: both tokens of the one doubled creation event are
/// created with the Burst. CR 707.2: a copy of such a token is not.
#[test]
fn parallel_lives_doubles_are_linked_and_a_cackling_copy_is_not() {
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let burst = add_burst(&mut scenario, 7);
    scenario.add_enchantment_from_oracle(P0, "Glorious Anthem", GLORIOUS_ANTHEM);
    scenario.add_enchantment_from_oracle(P0, "Parallel Lives", PARALLEL_LIVES);
    let cackling = scenario
        .add_spell_to_hand_from_oracle(P0, "Cackling Counterpart", false, CACKLING_COUNTERPART)
        .id();
    let disenchant = add_instant(&mut scenario, P0, "Disenchant", DISENCHANT);
    let mut runner = scenario.build();
    let link = created_with(&runner, burst);

    let originals = created(runner.activate(burst, 0).resolve().events(), "Saproling");
    assert_eq!(
        originals.len(),
        2,
        "reach: Parallel Lives doubles the activation's one creation event"
    );
    for &original in &originals {
        assert_eq!(latch(&runner, original), link);
    }
    let copies = created(
        runner
            .cast(cackling)
            .target_object(originals[0])
            .resolve()
            .events(),
        "Saproling",
    );
    assert_eq!(
        copies.len(),
        2,
        "reach: Parallel Lives doubles the copy too"
    );
    for &copy in &copies {
        assert_eq!(
            latch(&runner, copy),
            None,
            "CR 707.2: the creation link is not a copiable value"
        );
    }

    destroy_with_disenchant(&mut runner, disenchant, burst);

    for &original in &originals {
        assert!(
            !on_battlefield(&runner, original),
            "both tokens of the doubled event are destroyed"
        );
    }
    for &copy in &copies {
        assert!(
            on_battlefield(&runner, copy),
            "the copy is not created with the Burst"
        );
        assert_eq!(
            power_toughness(&runner, copy),
            (Some(1), Some(1)),
            "its characteristic-defining ability reads the Burst's zero counters, plus the Anthem"
        );
    }
}

/// Tombstone Stairwell on P0's battlefield after P1's upkeep, where its line 2
/// created one Tombspawn for each player (CR 702.24a: cumulative upkeep
/// triggers only in its controller's upkeep, so on P1's turn it does not).
struct StairwellBoard {
    runner: GameRunner,
    stairwell: ObjectId,
    tombspawn: [ObjectId; 2],
    alarm: ObjectId,
    mending: ObjectId,
    disenchant: ObjectId,
}

fn stairwell_board_after_p1_upkeep() -> StairwellBoard {
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::Untap);
    let stairwell = scenario
        .add_enchantment_from_oracle(P0, "Tombstone Stairwell", TOMBSTONE_STAIRWELL)
        .from_oracle_text_with_keywords(&["Cumulative upkeep"], TOMBSTONE_STAIRWELL)
        .id();
    scenario.add_creature_to_graveyard(P0, "Grizzly Bears", 2, 2);
    scenario.add_creature_to_graveyard(P1, "Goblin Piker", 2, 1);
    scenario.with_library_top(P0, &["Plains", "Plains", "Plains"]);
    scenario.with_library_top(P1, &["Swamp", "Swamp", "Swamp"]);
    let alarm = add_instant(&mut scenario, P1, "Raise the Alarm", RAISE_THE_ALARM);
    let mending = add_instant(&mut scenario, P1, "Mending Touch", MENDING_TOUCH);
    let disenchant = add_instant(&mut scenario, P1, "Disenchant", DISENCHANT);
    let mut runner = scenario.build();
    runner.state_mut().active_player = P1;
    runner.state_mut().priority_player = P1;
    runner.state_mut().waiting_for = WaitingFor::Priority { player: P1 };
    let link = created_with(&runner, stairwell);

    runner.auto_advance_to_main_phase();
    runner.advance_until_stack_empty();
    assert_eq!(
        (runner.state().active_player, runner.state().phase),
        (P1, Phase::PreCombatMain),
        "reach: P1's main phase"
    );
    let tombspawn = [P0, P1].map(|player| {
        let state = runner.state();
        let controlled: Vec<ObjectId> = state
            .battlefield
            .iter()
            .copied()
            .filter(|id| {
                let object = &state.objects[id];
                object.is_token && object.name == "Tombspawn" && object.controller == player
            })
            .collect();
        assert_eq!(
            controlled.len(),
            1,
            "reach: {player:?} controls exactly one Tombspawn"
        );
        controlled[0]
    });
    for id in tombspawn {
        assert_eq!(
            latch(&runner, id),
            link,
            "CR 607.2c: each player's Tombspawn is created with the Stairwell"
        );
    }
    StairwellBoard {
        runner,
        stairwell,
        tombspawn,
        alarm,
        mending,
        disenchant,
    }
}

/// CR 607.2c + CR 701.19c: the end-step trigger destroys every player's
/// Tombspawn created with the Stairwell, whoever controls it, and no shield
/// saves one.
#[test]
fn tombstone_stairwell_end_step_destroys_each_players_linked_tokens() {
    let StairwellBoard {
        mut runner,
        stairwell,
        tombspawn,
        alarm,
        mending,
        ..
    } = stairwell_board_after_p1_upkeep();
    let p1_tombspawn = tombspawn[1];
    runner.cast(mending).target_object(p1_tombspawn).resolve();
    assert!(
        has_live_regeneration_shield(&runner, p1_tombspawn),
        "reach: Mending Touch shields P1's Tombspawn"
    );
    let soldiers = created(runner.cast(alarm).resolve().events(), "Soldier");
    assert_eq!(soldiers.len(), 2);

    for _ in 0..6 {
        runner.advance_to_end_step();
        if matches!(
            runner.state().waiting_for,
            WaitingFor::DeclareAttackers { .. }
        ) {
            runner
                .declare_attackers(&[])
                .expect("declaring no attackers is accepted");
            continue;
        }
        if runner.state().phase == Phase::End {
            break;
        }
    }
    assert_eq!(runner.state().phase, Phase::End, "reach: P1's end step");
    assert_eq!(
        runner.stack_names(),
        vec!["Tombstone Stairwell".to_string()],
        "reach: the end-step trigger waits on the stack"
    );
    assert_eq!(runner.state().objects[&stairwell].zone, Zone::Battlefield);

    let events = settle(&mut runner, &mut Answers::default());
    for id in tombspawn {
        assert!(
            !on_battlefield(&runner, id),
            "every linked Tombspawn is destroyed"
        );
        assert!(
            left_for(&events, id, Zone::Graveyard),
            "CR 701.19c: the Tombspawn can't be regenerated"
        );
    }
    for &soldier in &soldiers {
        assert!(
            on_battlefield(&runner, soldier),
            "P1's Soldiers are not created with the Stairwell"
        );
    }
}

/// CR 603.10a: the leaves trigger destroys the same set.
#[test]
fn tombstone_stairwell_leaving_destroys_each_players_linked_tokens() {
    let StairwellBoard {
        mut runner,
        stairwell,
        tombspawn,
        alarm,
        disenchant,
        ..
    } = stairwell_board_after_p1_upkeep();
    let soldiers = created(runner.cast(alarm).resolve().events(), "Soldier");
    assert_eq!(soldiers.len(), 2);

    let events = destroy_with_disenchant(&mut runner, disenchant, stairwell);

    for id in tombspawn {
        assert!(
            !on_battlefield(&runner, id),
            "every linked Tombspawn is destroyed"
        );
        assert!(left_for(&events, id, Zone::Graveyard));
    }
    for &soldier in &soldiers {
        assert!(
            on_battlefield(&runner, soldier),
            "P1's Soldiers are not created with the Stairwell"
        );
        assert_eq!(latch(&runner, soldier), None);
    }
}

/// CR 607.2c + CR 707.2: Dual Nature's leaves trigger exiles exactly the
/// copies its trigger created, whether the copy was built directly (Spike
/// Feeder's "enters with" counters) or through the liminal entry (Grizzly
/// Bears), and each birth journals its link.
#[test]
fn dual_nature_leaving_exiles_only_the_copies_it_created() {
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let dual = scenario
        .add_enchantment_from_oracle(P0, "Dual Nature", DUAL_NATURE)
        .id();
    let feeder = scenario
        .add_creature_to_hand_from_oracle(P0, "Spike Feeder", 0, 0, SPIKE_FEEDER)
        .id();
    let bears = scenario
        .add_creature_to_hand(P0, "Grizzly Bears", 2, 2)
        .id();
    let alarm = add_instant(&mut scenario, P0, "Raise the Alarm", RAISE_THE_ALARM);
    let disenchant = add_instant(&mut scenario, P0, "Disenchant", DISENCHANT);
    let mut runner = scenario.build();
    let link = created_with(&runner, dual);
    let journal_start = runner.state().resolved_rules_journal.entries().len();

    let before = battlefield_tokens(&runner);
    runner.cast(feeder).resolve();
    settle(&mut runner, &mut Answers::default());
    runner.cast(bears).resolve();
    settle(&mut runner, &mut Answers::default());
    let copies = tokens_since(&runner, &before);
    let feeder_copies = named(&runner, &copies, "Spike Feeder");
    let bears_copies = named(&runner, &copies, "Grizzly Bears");
    assert_eq!(
        (copies.len(), feeder_copies.len(), bears_copies.len()),
        (2, 1, 1),
        "reach: Dual Nature copied each nontoken creature once"
    );
    let feeder_copy = feeder_copies[0];
    assert_eq!(power_toughness(&runner, feeder_copy), (Some(2), Some(2)));
    assert_eq!(
        runner.state().objects[&feeder_copy]
            .counters
            .get(&CounterType::Plus1Plus1),
        Some(&2),
        "reach: the copy entered with Spike Feeder's two +1/+1 counters"
    );
    let soldiers = created(runner.cast(alarm).resolve().events(), "Soldier");
    assert_eq!(soldiers.len(), 2);

    let births = token_births_since(runner.state(), journal_start);
    for &copy in &copies {
        assert_eq!(
            latch(&runner, copy),
            link,
            "CR 607.2c: the copy is created with Dual Nature"
        );
        let birth = birth_of(&births, copy);
        assert!(
            matches!(birth.body, ResolvedTokenBody::Copy { .. }),
            "reach: a copy birth"
        );
        assert_eq!(
            birth.linked_ability_source,
            latch(&runner, copy),
            "the copy's birth journals its link"
        );
    }
    for &soldier in &soldiers {
        assert_eq!(latch(&runner, soldier), None);
    }

    let events = destroy_with_disenchant(&mut runner, disenchant, dual);

    for &copy in &copies {
        assert!(!on_battlefield(&runner, copy));
        assert!(
            left_for(&events, copy, Zone::Exile),
            "CR 607.2c: the copy created with Dual Nature is exiled"
        );
    }
    for id in soldiers.iter().copied().chain([feeder, bears]) {
        assert!(
            on_battlefield(&runner, id),
            "{id:?} is not created with Dual Nature"
        );
    }
}

/// CR 607.2c + CR 614.6: the Squirrel Chatterfang appends to the activation's
/// creation event is created with the Burst; the Squirrels it appends to a
/// spell's event are not.
#[test]
fn chatterfang_squirrel_of_an_activation_is_linked_and_a_spells_are_not() {
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let burst = add_burst(&mut scenario, 7);
    scenario.add_enchantment_from_oracle(P0, "Glorious Anthem", GLORIOUS_ANTHEM);
    scenario.add_creature_from_oracle(P0, "Chatterfang, Squirrel General", 3, 3, CHATTERFANG);
    let alarm = add_instant(&mut scenario, P0, "Raise the Alarm", RAISE_THE_ALARM);
    let disenchant = add_instant(&mut scenario, P0, "Disenchant", DISENCHANT);
    let mut runner = scenario.build();
    let link = created_with(&runner, burst);

    let before = battlefield_tokens(&runner);
    runner.activate(burst, 0).resolve();
    settle(&mut runner, &mut Answers::default());
    let activation = tokens_since(&runner, &before);
    let saprolings = named(&runner, &activation, "Saproling");
    let squirrels = named(&runner, &activation, "Squirrel");
    assert_eq!(
        (activation.len(), saprolings.len(), squirrels.len()),
        (2, 1, 1),
        "reach: the activation created a Saproling and an appended Squirrel"
    );
    assert_eq!(power_toughness(&runner, saprolings[0]), (Some(7), Some(7)));
    assert_eq!(power_toughness(&runner, squirrels[0]), (Some(2), Some(2)));
    for &token in &activation {
        assert_eq!(
            latch(&runner, token),
            link,
            "CR 614.6: every token of the modified event is created with the Burst"
        );
    }

    let before = battlefield_tokens(&runner);
    runner.cast(alarm).resolve();
    settle(&mut runner, &mut Answers::default());
    let spell = tokens_since(&runner, &before);
    assert_eq!(
        (
            spell.len(),
            named(&runner, &spell, "Soldier").len(),
            named(&runner, &spell, "Squirrel").len()
        ),
        (4, 2, 2),
        "hostile reach: Raise the Alarm created two Soldiers and two Squirrels"
    );
    for &token in &spell {
        assert_eq!(latch(&runner, token), None);
    }

    let events = destroy_with_disenchant(&mut runner, disenchant, burst);

    for &token in &activation {
        assert!(!on_battlefield(&runner, token));
        assert!(left_for(&events, token, Zone::Graveyard));
    }
    for &token in &spell {
        assert!(
            on_battlefield(&runner, token),
            "a spell's token is not created with the Burst"
        );
        assert_eq!(power_toughness(&runner, token), (Some(2), Some(2)));
        assert_eq!(latch(&runner, token), None);
    }
}

/// CR 607.2c + CR 614.6: the Angel Divine Visitation substitutes for the
/// activation's Saproling is created with the Burst; a spell's Angels are not.
#[test]
fn divine_visitation_angel_of_an_activation_is_linked_and_a_spells_are_not() {
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let burst = add_burst(&mut scenario, 7);
    scenario.add_enchantment_from_oracle(P0, "Divine Visitation", DIVINE_VISITATION);
    let alarm = add_instant(&mut scenario, P0, "Raise the Alarm", RAISE_THE_ALARM);
    let disenchant = add_instant(&mut scenario, P0, "Disenchant", DISENCHANT);
    let mut runner = scenario.build();
    let link = created_with(&runner, burst);

    let before = battlefield_tokens(&runner);
    runner.activate(burst, 0).resolve();
    settle(&mut runner, &mut Answers::default());
    let activation = tokens_since(&runner, &before);
    assert_eq!(
        named(&runner, &activation, "Angel").len(),
        1,
        "reach: the activation created one Angel"
    );
    assert_eq!(activation.len(), 1, "reach: and no Saproling");
    let angel = activation[0];
    assert_eq!(power_toughness(&runner, angel), (Some(4), Some(4)));
    assert_eq!(
        latch(&runner, angel),
        link,
        "CR 614.6: the substituted Angel is created with the Burst"
    );

    let before = battlefield_tokens(&runner);
    runner.cast(alarm).resolve();
    settle(&mut runner, &mut Answers::default());
    let spell = tokens_since(&runner, &before);
    assert_eq!(named(&runner, &spell, "Angel").len(), 2);
    assert_eq!(spell.len(), 2);
    for &token in &spell {
        assert_eq!(latch(&runner, token), None);
    }

    let events = destroy_with_disenchant(&mut runner, disenchant, burst);

    assert!(!on_battlefield(&runner, angel));
    assert!(left_for(&events, angel, Zone::Graveyard));
    for &token in &spell {
        assert!(
            on_battlefield(&runner, token),
            "a spell's Angel is not created with the Burst"
        );
        assert_eq!(latch(&runner, token), None);
    }
}

/// CR 607.2c + CR 614.6 + CR 707.2: Chatterfang's Squirrel appended to Dual
/// Nature's copy creation event is created with Dual Nature.
#[test]
fn dual_nature_leaving_exiles_the_squirrel_appended_to_its_copy() {
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let dual = scenario
        .add_enchantment_from_oracle(P0, "Dual Nature", DUAL_NATURE)
        .id();
    let chatterfang = scenario
        .add_creature_from_oracle(P0, "Chatterfang, Squirrel General", 3, 3, CHATTERFANG)
        .id();
    let bears = scenario
        .add_creature_to_hand(P0, "Grizzly Bears", 2, 2)
        .id();
    let disenchant = add_instant(&mut scenario, P0, "Disenchant", DISENCHANT);
    let mut runner = scenario.build();
    let link = created_with(&runner, dual);

    let before = battlefield_tokens(&runner);
    runner.cast(bears).resolve();
    settle(&mut runner, &mut Answers::default());
    let made = tokens_since(&runner, &before);
    let bears_copies = named(&runner, &made, "Grizzly Bears");
    let squirrels = named(&runner, &made, "Squirrel");
    assert_eq!(
        (made.len(), bears_copies.len(), squirrels.len()),
        (2, 1, 1),
        "reach: Dual Nature's trigger created a Bears copy and an appended Squirrel"
    );
    assert_eq!(
        power_toughness(&runner, bears_copies[0]),
        (Some(2), Some(2))
    );
    assert_eq!(power_toughness(&runner, squirrels[0]), (Some(1), Some(1)));
    for &token in &made {
        assert_eq!(latch(&runner, token), link);
    }

    let events = destroy_with_disenchant(&mut runner, disenchant, dual);

    for &token in &made {
        assert!(!on_battlefield(&runner, token));
        assert!(
            left_for(&events, token, Zone::Exile),
            "CR 614.6: the appended Squirrel is created with Dual Nature"
        );
    }
    assert!(on_battlefield(&runner, chatterfang));
    assert!(on_battlefield(&runner, bears));
}

/// CR 607.2c + CR 614.6 + CR 608.2c: the Cat Jinnie Fay substitutes for the
/// activation's Saproling after a paused replacement choice is created with
/// the Burst; a spell's Cats are not.
#[test]
fn jinnie_fay_cat_chosen_for_an_activation_is_linked_and_a_spells_are_not() {
    let db = shared_card_db().expect("the card database");
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let burst = add_burst(&mut scenario, 7);
    scenario.add_real_card(P0, "Jinnie Fay, Jetmir's Second", Zone::Battlefield, db);
    let alarm = add_instant(&mut scenario, P0, "Raise the Alarm", RAISE_THE_ALARM);
    let disenchant = add_instant(&mut scenario, P0, "Disenchant", DISENCHANT);
    let mut runner = scenario.build();
    let link = created_with(&runner, burst);

    let before = battlefield_tokens(&runner);
    runner.activate(burst, 0).stop_at_optional().resolve();
    let mut answers = Answers::default();
    settle(&mut runner, &mut answers);
    assert_eq!(
        answers.seen,
        vec![Prompt::Replacement, Prompt::Branch],
        "reach: the activation paused for Jinnie Fay's choice and its branch"
    );
    let activation = tokens_since(&runner, &before);
    assert_eq!(
        activation.len(),
        1,
        "reach: the activation created one token"
    );
    let cat = activation[0];
    assert_eq!(
        runner.state().objects[&cat].name,
        "Cat",
        "reach: no Saproling"
    );
    assert_eq!(power_toughness(&runner, cat), (Some(2), Some(2)));
    assert!(runner.state().objects[&cat].has_keyword(&Keyword::Haste));
    assert_eq!(
        latch(&runner, cat),
        link,
        "CR 614.6: the Cat born after the paused choice is created with the Burst"
    );

    let before = battlefield_tokens(&runner);
    runner.cast(alarm).commit().stop_at_optional().resolve();
    settle(&mut runner, &mut Answers::default());
    let spell = tokens_since(&runner, &before);
    assert_eq!(named(&runner, &spell, "Cat").len(), 2);
    assert_eq!(spell.len(), 2);
    for &token in &spell {
        assert_eq!(latch(&runner, token), None);
    }

    let events = destroy_with_disenchant(&mut runner, disenchant, burst);

    assert!(!on_battlefield(&runner, cat));
    assert!(left_for(&events, cat, Zone::Graveyard));
    for &token in &spell {
        assert!(
            on_battlefield(&runner, token),
            "a spell's Cat is not created with the Burst"
        );
    }
}

/// CR 607.2c + CR 614.1c + CR 119.4: a Dual Nature copy whose entry pauses for
/// its copied as-enters life payment is still created with Dual Nature, and
/// the continuation journals the link.
#[test]
fn dual_nature_leaving_exiles_minion_copies_born_after_their_entry_payment() {
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let dual = scenario
        .add_enchantment_from_oracle(P0, "Dual Nature", DUAL_NATURE)
        .id();
    scenario.add_enchantment_from_oracle(P0, "Parallel Lives", PARALLEL_LIVES);
    let minion = scenario
        .add_creature_to_hand_from_oracle(P0, "Minion of the Wastes", 0, 0, MINION_OF_THE_WASTES)
        .id();
    let alarm = add_instant(&mut scenario, P0, "Raise the Alarm", RAISE_THE_ALARM);
    let disenchant = add_instant(&mut scenario, P0, "Disenchant", DISENCHANT);
    let mut runner = scenario.build();
    let link = created_with(&runner, dual);
    let journal_start = runner.state().resolved_rules_journal.entries().len();

    let before = battlefield_tokens(&runner);
    runner.cast(minion).resolve();
    let mut answers = Answers {
        pay_amounts: vec![5, 2, 3],
        ..Answers::default()
    };
    settle(&mut runner, &mut answers);
    let copies = tokens_since(&runner, &before);
    assert_eq!(
        named(&runner, &copies, "Minion of the Wastes").len(),
        2,
        "reach: Parallel Lives doubled Dual Nature's copy"
    );
    assert_eq!(copies.len(), 2);
    assert_eq!(
        answers.seen[0],
        Prompt::PayAmount {
            source: minion,
            carrier: Some(minion),
            amount: 5
        },
        "reach: Minion of the Wastes paid 5 life as it entered"
    );
    let payments: Vec<(ObjectId, u32)> = answers.seen[1..]
        .iter()
        .map(|prompt| match prompt {
            Prompt::PayAmount {
                source,
                carrier,
                amount,
            } => {
                assert_eq!(
                    *carrier,
                    Some(dual),
                    "reach: the copy's payment is raised while Dual Nature's trigger resolves"
                );
                (*source, *amount)
            }
            other => panic!("unexpected prompt {other:?}"),
        })
        .collect();
    assert_eq!(
        payments
            .iter()
            .map(|(source, _)| *source)
            .collect::<BTreeSet<_>>(),
        copies.iter().copied().collect::<BTreeSet<_>>(),
        "reach: each copy paused for its own payment"
    );
    assert_eq!(
        payments
            .iter()
            .map(|(_, amount)| *amount)
            .collect::<Vec<_>>(),
        vec![2, 3]
    );
    assert_eq!(runner.life(P0), 10);

    let soldiers = {
        let before = battlefield_tokens(&runner);
        runner.cast(alarm).resolve();
        settle(&mut runner, &mut Answers::default());
        tokens_since(&runner, &before)
    };
    assert_eq!(named(&runner, &soldiers, "Soldier").len(), 4);
    assert_eq!(soldiers.len(), 4);

    let births = token_births_since(runner.state(), journal_start);
    for &(copy, amount) in &payments {
        let life = i32::try_from(amount).expect("a small payment");
        assert_eq!(power_toughness(&runner, copy), (Some(life), Some(life)));
        assert_eq!(
            latch(&runner, copy),
            link,
            "CR 607.2c: the copy born after its payment is created with Dual Nature"
        );
        let birth = birth_of(&births, copy);
        assert!(matches!(birth.body, ResolvedTokenBody::Copy { .. }));
        assert_eq!(birth.entry_choices, vec![ChosenAttribute::Number(amount)]);
        assert_eq!(
            birth.linked_ability_source,
            latch(&runner, copy),
            "the continuation journals the copy's link"
        );
    }
    for &soldier in &soldiers {
        assert_eq!(latch(&runner, soldier), None);
    }

    let events = destroy_with_disenchant(&mut runner, disenchant, dual);

    for &(copy, _) in &payments {
        assert!(!on_battlefield(&runner, copy));
        assert!(left_for(&events, copy, Zone::Exile));
    }
    for &soldier in &soldiers {
        assert!(on_battlefield(&runner, soldier));
    }
    assert!(on_battlefield(&runner, minion));
}

/// CR 607.2c + CR 702.82a + CR 614.1c + CR 614.6: Kalitas's Zombie, made when
/// Dual Nature's copy of Gluttonous Slime devours a creature, is the modified
/// event of that creature's death, not a result of Dual Nature's instruction.
#[test]
fn dual_nature_copy_devour_kalitas_zombie_is_not_created_with_dual_nature() {
    let db = shared_card_db().expect("the card database");
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let dual = scenario
        .add_enchantment_from_oracle(P0, "Dual Nature", DUAL_NATURE)
        .id();
    let bears = scenario.add_creature(P0, "Grizzly Bears", 2, 2).id();
    let slime = scenario.add_real_card(P0, "Gluttonous Slime", Zone::Hand, db);
    scenario.add_creature_from_oracle(P1, "Kalitas, Traitor of Ghet", 3, 4, KALITAS);
    let disenchant = add_instant(&mut scenario, P0, "Disenchant", DISENCHANT);
    scenario.with_mana_pool(P0, mana(&[(ManaType::Green, 1), (ManaType::Colorless, 2)]));
    let mut runner = scenario.build();
    let link = created_with(&runner, dual);

    let before = battlefield_tokens(&runner);
    runner.cast(slime).commit();
    let mut answers = Answers {
        zone_choices: vec![vec![], vec![bears]],
        ..Answers::default()
    };
    settle(&mut runner, &mut answers);
    assert_eq!(
        answers.seen,
        vec![
            Prompt::ZoneChoice {
                carrier: Some(slime),
                selected: vec![]
            },
            Prompt::ZoneChoice {
                carrier: Some(dual),
                selected: vec![bears]
            },
        ],
        "reach: the Slime devoured nothing; the copy devoured the Bears while Dual Nature's trigger resolved"
    );
    let made = tokens_since(&runner, &before);
    let copies = named(&runner, &made, "Gluttonous Slime");
    let zombies = named(&runner, &made, "Zombie");
    assert_eq!((made.len(), copies.len(), zombies.len()), (2, 1, 1));
    let (copy, zombie) = (copies[0], zombies[0]);
    assert_eq!(
        latch(&runner, copy),
        link,
        "the Slime copy is created with Dual Nature"
    );
    assert_eq!(runner.state().objects[&zombie].controller, P1);
    assert_eq!(
        runner.state().objects[&bears].zone,
        Zone::Exile,
        "reach: Kalitas exiled the devoured Bears"
    );
    assert_eq!(
        latch(&runner, zombie),
        None,
        "CR 614.6: the Zombie is not created with Dual Nature"
    );

    let events = destroy_with_disenchant(&mut runner, disenchant, dual);

    assert!(!on_battlefield(&runner, copy));
    assert!(left_for(&events, copy, Zone::Exile));
    assert!(on_battlefield(&runner, zombie), "Kalitas's Zombie stays");
    assert_eq!(latch(&runner, zombie), None);
    assert!(on_battlefield(&runner, slime));
}

/// CR 607.2c + CR 702.82a + CR 614.6 + CR 707.2: the Esix copy the
/// activation's creation event became is created with the Burst; the Zombie
/// Kalitas makes when that copy devours a creature is not.
#[test]
fn saproling_burst_esix_copy_devour_kalitas_zombie_is_not_created_with_the_burst() {
    let db = shared_card_db().expect("the card database");
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let burst = add_burst(&mut scenario, 7);
    scenario.add_real_card(P0, "Esix, Fractal Bloom", Zone::Battlefield, db);
    let bears = scenario.add_creature(P0, "Grizzly Bears", 2, 2).id();
    let slime = scenario.add_real_card(P0, "Gluttonous Slime", Zone::Hand, db);
    scenario.add_creature_from_oracle(P1, "Kalitas, Traitor of Ghet", 3, 4, KALITAS);
    let disenchant = add_instant(&mut scenario, P0, "Disenchant", DISENCHANT);
    scenario.with_mana_pool(P0, mana(&[(ManaType::Green, 1), (ManaType::Colorless, 2)]));
    let mut runner = scenario.build();
    let link = created_with(&runner, burst);

    runner.cast(slime).commit();
    let mut answers = Answers {
        zone_choices: vec![vec![]],
        ..Answers::default()
    };
    settle(&mut runner, &mut answers);
    assert_eq!(
        runner.state().objects[&slime].zone,
        Zone::Battlefield,
        "reach: the Slime entered and devoured nothing"
    );

    let before = battlefield_tokens(&runner);
    runner.activate(burst, 0).stop_at_optional().resolve();
    let mut answers = Answers {
        zone_choices: vec![vec![bears]],
        copy_target: Some(slime),
        ..Answers::default()
    };
    settle(&mut runner, &mut answers);
    assert_eq!(
        answers.seen,
        vec![
            Prompt::Replacement,
            Prompt::CopyTarget(slime),
            Prompt::ZoneChoice {
                carrier: Some(burst),
                selected: vec![bears]
            },
        ],
        "reach: Esix's replacement, its copy choice, then the copy's Devour"
    );
    let made = tokens_since(&runner, &before);
    let copies = named(&runner, &made, "Gluttonous Slime");
    let zombies = named(&runner, &made, "Zombie");
    assert!(
        named(&runner, &made, "Saproling").is_empty(),
        "reach: Esix replaced the Saproling"
    );
    assert_eq!((made.len(), copies.len(), zombies.len()), (2, 1, 1));
    let (copy, zombie) = (copies[0], zombies[0]);
    assert_eq!(
        latch(&runner, copy),
        link,
        "CR 614.6: the Esix copy is created with the Burst"
    );
    assert_eq!(runner.state().objects[&zombie].controller, P1);
    assert_eq!(runner.state().objects[&bears].zone, Zone::Exile);
    assert_eq!(
        latch(&runner, zombie),
        None,
        "CR 614.6: the Zombie is not created with the Burst"
    );

    let events = destroy_with_disenchant(&mut runner, disenchant, burst);

    assert!(!on_battlefield(&runner, copy));
    assert!(
        left_for(&events, copy, Zone::Graveyard),
        "CR 701.8a: the Slime copy is destroyed"
    );
    assert!(on_battlefield(&runner, zombie), "Kalitas's Zombie survives");
    assert_eq!(latch(&runner, zombie), None);
    assert!(on_battlefield(&runner, slime));
}

/// CR 607.2c: the birth journals its link and replays it exactly; an older
/// journal without the field decodes with no link, and a birth with no link
/// keeps the field off the wire.
#[test]
fn saproling_burst_birth_journals_and_replays_the_link() {
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let burst = add_burst(&mut scenario, 7);
    let alarm = add_instant(&mut scenario, P0, "Raise the Alarm", RAISE_THE_ALARM);
    let mut runner = scenario.build();
    let link = created_with(&runner, burst);
    let pre_state = runner.state().clone();
    let journal_start = pre_state.resolved_rules_journal.entries().len();

    let saprolings = created(runner.activate(burst, 0).resolve().events(), "Saproling");
    assert_eq!(saprolings.len(), 1);
    let saproling = saprolings[0];
    assert_eq!(latch(&runner, saproling), link);
    let births = token_births_since(runner.state(), journal_start);
    let birth = birth_of(&births, saproling);
    assert!(
        matches!(birth.body, ResolvedTokenBody::Spec { .. }),
        "reach: an ordinary token birth"
    );
    assert_eq!(
        birth.linked_ability_source, link,
        "the birth journals its link"
    );

    let mut replay = pre_state;
    engine::game::effects::token::apply_resolved_token_creation(&mut replay, birth)
        .expect("the recorded birth replays against its predecessor");
    assert_eq!(
        replay.objects[&saproling].linked_ability_source, link,
        "replay installs the recorded link"
    );

    let json = serde_json::to_value(birth).expect("the command serializes");
    assert!(json.get("linked_ability_source").is_some());
    let mut legacy = json;
    legacy
        .as_object_mut()
        .expect("the command is a JSON object")
        .remove("linked_ability_source");
    let decoded: ResolvedTokenCreationCommand =
        serde_json::from_value(legacy).expect("an older journal decodes");
    assert_eq!(decoded.linked_ability_source, None);

    let journal_start = runner.state().resolved_rules_journal.entries().len();
    let soldiers = created(runner.cast(alarm).resolve().events(), "Soldier");
    assert_eq!(soldiers.len(), 2);
    let births = token_births_since(runner.state(), journal_start);
    for &soldier in &soldiers {
        let birth = birth_of(&births, soldier);
        assert_eq!(birth.linked_ability_source, None);
        let json = serde_json::to_value(birth).expect("the command serializes");
        assert!(
            json.get("linked_ability_source").is_none(),
            "a birth with no link keeps the field off the wire"
        );
    }
}
