//! CR 111.3 + CR 604.3a: a creating effect whose follow-up sentence grants the
//! created token a "power and toughness are each equal to" ability defines that
//! token's own characteristic-defining ability. The token's power and toughness
//! are applied in layer 7a (CR 613.4a) and read live, a by-name reference in the
//! granted ability names only the object whose ability created the token
//! (CR 201.5a), and a copy effect that provides specific power and toughness does
//! not copy the CDA (CR 707.9d). Every board drives real Oracle text through
//! `apply()`.

use engine::game::scenario::{GameRunner, GameScenario, P0, P1};
use engine::types::ability::{
    AbilityDefinition, AbilityKind, Effect, FilterProp, TargetFilter, TypedFilter,
};
use engine::types::actions::GameAction;
use engine::types::card::CardFace;
use engine::types::card_type::CoreType;
use engine::types::confirmed_misparse::ConfirmedMisparses;
use engine::types::counter::CounterType;
use engine::types::events::GameEvent;
use engine::types::game_state::WaitingFor;
use engine::types::identifiers::ObjectId;
use engine::types::mana::{ManaColor, ManaType, ManaUnit};
use engine::types::phase::Phase;
use engine::types::player::{PlayerCounterKind, PlayerId};
use engine::types::triggers::TriggerMode;
use engine::types::zones::Zone;
use serde_json::{Map, Value};

const SAPROLING_BURST: &str = "Fading 7 (This enchantment enters with seven fade counters on it. \
At the beginning of your upkeep, remove a fade counter from it. If you can't, sacrifice it.)\n\
Remove a fade counter from this enchantment: Create a green Saproling creature token. It has \
\"This token's power and toughness are each equal to the number of fade counters on Saproling \
Burst.\"\nWhen this enchantment leaves the battlefield, destroy all tokens created with this \
enchantment. They can't be regenerated.";
const AJANI_GOLDMANE: &str = "[+1]: You gain 2 life.\n[\u{2212}1]: Put a +1/+1 counter on each \
creature you control. Those creatures gain vigilance until end of turn.\n[\u{2212}6]: Create a \
white Avatar creature token. It has \"This token's power and toughness are each equal to your \
life total.\"";
const DAXOS_THE_RETURNED: &str = "Whenever you cast an enchantment spell, you get an experience \
counter.\n{1}{W}{B}: Create a white and black Spirit enchantment creature token. It has \"This \
creature's power and toughness are each equal to the number of experience counters you have.\"";
const DISENCHANT: &str = "Destroy target artifact or enchantment.";
const CROAKING_COUNTERPART: &str = "Create a token that's a copy of target non-Frog creature, \
except it's a 1/1 green Frog.\nFlashback {3}{G}{U} (You may cast this card from your graveyard \
for its flashback cost. Then exile it.)";
const CACKLING_COUNTERPART: &str = "Create a token that's a copy of target creature you \
control.\nFlashback {5}{U}{U} (You may cast this card from your graveyard for its flashback \
cost. Then exile it.)";
const SHOCK: &str = "Shock deals 2 damage to any target.";
const GHOSTLY_PRISON: &str = "Creatures can't attack you unless their controller pays {2} for \
each creature they control that's attacking you.";
const SWITCHEROO: &str = "Exchange control of two target creatures.";
const SOUND_THE_CALL: &str = "Create a 1/1 green Wolf creature token. It has \"This token gets \
+1/+1 for each card named Sound the Call in each graveyard.\"";

/// The Saproling Burst ability that removes a fade counter (its only activated
/// ability once Fading is a keyword).
const BURST_ACTIVATION: usize = 0;
/// Ajani Goldmane's [-6].
const AJANI_AVATAR: usize = 2;
/// Daxos the Returned's {1}{W}{B} ability.
const DAXOS_SPIRIT: usize = 0;

fn mana(pool: &[(ManaType, usize)]) -> Vec<ManaUnit> {
    pool.iter()
        .flat_map(|&(color, count)| {
            (0..count).map(move |_| ManaUnit::new(color, ObjectId(0), false, vec![]))
        })
        .collect()
}

/// P0 controls one Saproling Burst per entry of `fades`, each with that many
/// fade counters, in precombat main.
fn burst_scenario(fades: &[u32]) -> (GameScenario, Vec<ObjectId>) {
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let bursts = fades
        .iter()
        .map(|&fade| {
            let burst = scenario
                .add_enchantment_from_oracle(P0, "Saproling Burst", SAPROLING_BURST)
                .from_oracle_text_with_keywords(&["Fading"], SAPROLING_BURST)
                .id();
            scenario.with_counter(burst, CounterType::Fade, fade);
            burst
        })
        .collect();
    (scenario, bursts)
}

/// The tokens named `name` that `events` report created, in creation order.
fn created_tokens(events: &[GameEvent], name: &str) -> Vec<ObjectId> {
    events
        .iter()
        .filter_map(|event| match event {
            GameEvent::TokenCreated {
                object_id,
                name: created,
                ..
            } if created == name => Some(*object_id),
            _ => None,
        })
        .collect()
}

/// The tokens named `name` on the battlefield, oldest first.
fn battlefield_tokens(runner: &GameRunner, name: &str) -> Vec<ObjectId> {
    let state = runner.state();
    let mut tokens: Vec<ObjectId> = state
        .battlefield
        .iter()
        .copied()
        .filter(|id| state.objects[id].is_token && state.objects[id].name == name)
        .collect();
    tokens.sort_unstable();
    tokens
}

fn power_toughness(runner: &GameRunner, id: ObjectId) -> (Option<i32>, Option<i32>) {
    let object = &runner.state().objects[&id];
    (object.power, object.toughness)
}

fn fade_counters(runner: &GameRunner, burst: ObjectId) -> u32 {
    runner.state().objects[&burst]
        .counters
        .get(&CounterType::Fade)
        .copied()
        .unwrap_or(0)
}

fn experience(runner: &GameRunner, player: PlayerId) -> u32 {
    runner
        .state()
        .players
        .iter()
        .find(|p| p.id == player)
        .expect("the player exists")
        .player_counter(&PlayerCounterKind::Experience)
}

fn give_experience(runner: &mut GameRunner, player: PlayerId, count: u32) {
    runner
        .state_mut()
        .players
        .iter_mut()
        .find(|p| p.id == player)
        .expect("the player exists")
        .add_player_counters(&PlayerCounterKind::Experience, count);
}

/// The pipeline finished: nothing is left on the stack and a player holds
/// priority.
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

/// Activate `source`'s ability `index` to completion and return the one token
/// named `name` it created.
fn activate_creating_one(
    runner: &mut GameRunner,
    source: ObjectId,
    index: usize,
    name: &str,
) -> ObjectId {
    let outcome = runner.activate(source, index).resolve();
    assert_settled(runner);
    let created = created_tokens(outcome.events(), name);
    let [token] = created.as_slice() else {
        panic!("expected one {name} token, got {created:?}");
    };
    *token
}

/// Criterion 3 (CR 602.2b + CR 118.3 + CR 613.4a; Saproling Burst's ruling: each
/// token knows which Saproling Burst it came from): each activation removes a
/// fade counter as its cost and creates a green Saproling whose power and
/// toughness equal that Burst's fade counters, live.
#[test]
fn saproling_burst_tokens_track_their_bursts_fade_counters() {
    let (scenario, bursts) = burst_scenario(&[7]);
    let burst = bursts[0];
    let mut runner = scenario.build();

    let first = activate_creating_one(&mut runner, burst, BURST_ACTIVATION, "Saproling");
    assert_eq!(fade_counters(&runner, burst), 6);
    let token = &runner.state().objects[&first];
    assert!(token.is_token);
    assert_eq!(token.color, vec![ManaColor::Green]);
    assert_eq!(token.card_types.core_types, vec![CoreType::Creature]);
    assert_eq!(token.card_types.subtypes, vec!["Saproling".to_string()]);
    assert_eq!(power_toughness(&runner, first), (Some(6), Some(6)));

    let second = activate_creating_one(&mut runner, burst, BURST_ACTIVATION, "Saproling");
    assert_eq!(fade_counters(&runner, burst), 5);
    assert_eq!(
        battlefield_tokens(&runner, "Saproling"),
        vec![first, second]
    );
    for saproling in [first, second] {
        assert_eq!(power_toughness(&runner, saproling), (Some(5), Some(5)));
    }
}

/// CR 702.32a + CR 613.4a: Fading's upkeep removal shrinks the tokens with it.
#[test]
fn saproling_burst_fading_upkeep_shrinks_its_tokens() {
    let (mut scenario, bursts) = burst_scenario(&[7]);
    let burst = bursts[0];
    // Cards to draw, so P0's draw step does not end the game.
    scenario.add_card_to_library_top(P0, "Island");
    scenario.add_card_to_library_top(P0, "Island");
    let mut runner = scenario.build();

    let token = activate_creating_one(&mut runner, burst, BURST_ACTIVATION, "Saproling");
    assert_eq!(fade_counters(&runner, burst), 6);
    assert_eq!(power_toughness(&runner, token), (Some(6), Some(6)));

    // P0's next turn: Untap -> Upkeep (Fading's trigger) -> Draw -> main.
    let next_turn = runner.state().turn_number + 2;
    let state = runner.state_mut();
    state.turn_number = next_turn;
    state.phase = Phase::Untap;
    state.active_player = P0;
    state.priority_player = P0;
    state.waiting_for = WaitingFor::Priority { player: P0 };
    runner.auto_advance_to_main_phase();
    runner.advance_until_stack_empty();

    assert_eq!(runner.state().phase, Phase::PreCombatMain);
    assert_settled(&runner);
    assert_eq!(fade_counters(&runner, burst), 5);
    assert_eq!(power_toughness(&runner, token), (Some(5), Some(5)));
}

/// CR 208.2a + CR 704.5f: removing the last fade counter creates a 0/0 that
/// state-based actions put into the graveyard. Fading's sacrifice waits for
/// the upkeep, so the Burst stays.
#[test]
fn saproling_burst_last_counter_token_dies_as_a_zero_zero() {
    let (scenario, bursts) = burst_scenario(&[1]);
    let burst = bursts[0];
    let mut runner = scenario.build();

    let outcome = runner.activate(burst, BURST_ACTIVATION).resolve();
    assert_settled(&runner);
    let created = created_tokens(outcome.events(), "Saproling");
    let [token] = created.as_slice() else {
        panic!("expected one Saproling token, got {created:?}");
    };
    assert!(
        outcome.events().iter().any(|event| matches!(
            event,
            GameEvent::ZoneChanged {
                object_id,
                from: Some(Zone::Battlefield),
                to: Zone::Graveyard,
                ..
            } if object_id == token
        )),
        "the 0/0 Saproling must be put into the graveyard: {:?}",
        outcome.events()
    );
    assert!(battlefield_tokens(&runner, "Saproling").is_empty());
    assert_eq!(runner.state().objects[&burst].zone, Zone::Battlefield);
    assert_eq!(fade_counters(&runner, burst), 0);
}

/// CR 201.5a (ruling "Each token knows which Saproling Burst it came from"):
/// with two Bursts, each token reads only the Burst whose ability created it.
#[test]
fn two_saproling_bursts_each_size_only_their_own_tokens() {
    let (scenario, bursts) = burst_scenario(&[7, 4]);
    let (seven, four) = (bursts[0], bursts[1]);
    let mut runner = scenario.build();

    let from_seven = activate_creating_one(&mut runner, seven, BURST_ACTIVATION, "Saproling");
    let from_four = activate_creating_one(&mut runner, four, BURST_ACTIVATION, "Saproling");
    assert_eq!(power_toughness(&runner, from_seven), (Some(6), Some(6)));
    assert_eq!(power_toughness(&runner, from_four), (Some(3), Some(3)));

    let again_from_four = activate_creating_one(&mut runner, four, BURST_ACTIVATION, "Saproling");
    assert_eq!(fade_counters(&runner, seven), 6);
    assert_eq!(fade_counters(&runner, four), 2);
    for saproling in [from_four, again_from_four] {
        assert_eq!(power_toughness(&runner, saproling), (Some(2), Some(2)));
    }
    assert_eq!(power_toughness(&runner, from_seven), (Some(6), Some(6)));
}

/// CR 400.7 + CR 208.2a + CR 704.5f (Gutter Grime ruling for the same wording):
/// once the Burst leaves the battlefield its tokens' count reads 0, so they die
/// before its leaves-the-battlefield trigger resolves. The trigger's own result
/// is asserted by
/// `tokens_created_with_source::saproling_burst_leaving_destroys_only_its_tokens_through_a_shield`,
/// so nothing here depends on it.
#[test]
fn saproling_burst_tokens_die_when_it_leaves_before_its_trigger_resolves() {
    let (mut scenario, bursts) = burst_scenario(&[7]);
    let burst = bursts[0];
    let disenchant = scenario
        .add_spell_to_hand_from_oracle(P0, "Disenchant", true, DISENCHANT)
        .id();
    scenario.with_mana_pool(P0, mana(&[(ManaType::White, 1), (ManaType::Colorless, 1)]));
    let mut runner = scenario.build();

    let token = activate_creating_one(&mut runner, burst, BURST_ACTIVATION, "Saproling");
    assert_eq!(power_toughness(&runner, token), (Some(6), Some(6)));

    runner.cast(disenchant).target_object(burst).commit();
    for _ in 0..4 {
        if runner.state().objects[&burst].zone != Zone::Battlefield {
            break;
        }
        runner
            .act(GameAction::PassPriority)
            .expect("passing priority is legal");
    }

    assert_eq!(runner.state().objects[&burst].zone, Zone::Graveyard);
    assert_eq!(
        runner.stack_names(),
        vec!["Saproling Burst".to_string()],
        "the leaves-the-battlefield trigger has not resolved yet"
    );
    assert!(battlefield_tokens(&runner, "Saproling").is_empty());
    assert!(!runner.state().battlefield.contains(&token));
}

/// CR 707.9d: a copy effect that provides a specific power and toughness does
/// not copy the CDA that defines them, so Croaking Counterpart's copy of a
/// Saproling is a fixed 1/1 that never tracks the Burst.
#[test]
fn croaking_counterpart_copy_of_a_saproling_is_a_fixed_one_one() {
    let (mut scenario, bursts) = burst_scenario(&[7]);
    let burst = bursts[0];
    let croaking = scenario
        .add_spell_to_hand_from_oracle(P0, "Croaking Counterpart", false, CROAKING_COUNTERPART)
        .id();
    scenario.with_mana_pool(
        P0,
        mana(&[
            (ManaType::Green, 1),
            (ManaType::Blue, 1),
            (ManaType::Colorless, 1),
        ]),
    );
    let mut runner = scenario.build();

    let original = activate_creating_one(&mut runner, burst, BURST_ACTIVATION, "Saproling");
    let outcome = runner.cast(croaking).target_object(original).resolve();
    assert_settled(&runner);
    let copies = created_tokens(outcome.events(), "Saproling");
    let [copy] = copies.as_slice() else {
        panic!("expected one copy token, got {copies:?}");
    };
    assert_eq!(power_toughness(&runner, *copy), (Some(1), Some(1)));
    let copy_statics = &runner.state().objects[copy].base_static_definitions;
    assert!(
        copy_statics.iter().all(|d| !d.characteristic_defining),
        "{copy_statics:?}"
    );

    activate_creating_one(&mut runner, burst, BURST_ACTIVATION, "Saproling");
    assert_eq!(power_toughness(&runner, original), (Some(5), Some(5)));
    assert_eq!(power_toughness(&runner, *copy), (Some(1), Some(1)));
}

/// CR 707.2 + CR 201.5a (last sentence; Daxos ruling: the token's P/T ability
/// is part of its copiable values): a plain copy keeps the CDA, still bound to
/// the original Burst.
#[test]
fn cackling_counterpart_copy_of_a_saproling_tracks_the_original_burst() {
    let (mut scenario, bursts) = burst_scenario(&[7]);
    let burst = bursts[0];
    let cackling = scenario
        .add_spell_to_hand_from_oracle(P0, "Cackling Counterpart", true, CACKLING_COUNTERPART)
        .id();
    scenario.with_mana_pool(P0, mana(&[(ManaType::Blue, 2), (ManaType::Colorless, 1)]));
    let mut runner = scenario.build();

    let original = activate_creating_one(&mut runner, burst, BURST_ACTIVATION, "Saproling");
    let outcome = runner.cast(cackling).target_object(original).resolve();
    assert_settled(&runner);
    let copies = created_tokens(outcome.events(), "Saproling");
    let [copy] = copies.as_slice() else {
        panic!("expected one copy token, got {copies:?}");
    };
    assert_eq!(power_toughness(&runner, *copy), (Some(6), Some(6)));

    activate_creating_one(&mut runner, burst, BURST_ACTIVATION, "Saproling");
    assert_eq!(fade_counters(&runner, burst), 5);
    assert_eq!(power_toughness(&runner, *copy), (Some(5), Some(5)));
    assert_eq!(power_toughness(&runner, original), (Some(5), Some(5)));
}

/// CR 109.5 (Ajani ruling: the Avatar changes as your life total changes): the
/// Avatar's power and toughness equal its controller's life total, live.
#[test]
fn ajani_goldmane_avatar_tracks_your_life_total() {
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let ajani = scenario
        .add_planeswalker_from_oracle(P0, "Ajani Goldmane", "Ajani", 6, AJANI_GOLDMANE)
        .id();
    let shock = scenario
        .add_spell_to_hand_from_oracle(P0, "Shock", true, SHOCK)
        .id();
    scenario.with_mana_pool(P0, mana(&[(ManaType::Red, 1)]));
    let mut runner = scenario.build();

    let avatar = activate_creating_one(&mut runner, ajani, AJANI_AVATAR, "Avatar");
    assert_eq!(
        runner.state().objects[&avatar].color,
        vec![ManaColor::White]
    );
    assert_eq!(power_toughness(&runner, avatar), (Some(20), Some(20)));

    runner.cast(shock).target_player(P0).resolve();
    assert_settled(&runner);
    assert_eq!(runner.life(P0), 18);
    assert_eq!(runner.life(P1), 20);
    assert_eq!(power_toughness(&runner, avatar), (Some(18), Some(18)));
}

/// CR 109.5 (Daxos rulings: the Spirits change as your experience counters do,
/// and creating an enchantment creature token is not casting an enchantment
/// spell): the Spirit equals its controller's experience counters, live.
#[test]
fn daxos_the_returned_spirit_tracks_your_experience() {
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let daxos = scenario
        .add_creature_from_oracle(P0, "Daxos the Returned", 2, 2, DAXOS_THE_RETURNED)
        .id();
    let prison = scenario
        .add_enchantment_to_hand_from_oracle(P0, "Ghostly Prison", GHOSTLY_PRISON)
        .id();
    scenario.with_mana_pool(
        P0,
        mana(&[
            (ManaType::White, 2),
            (ManaType::Black, 1),
            (ManaType::Colorless, 3),
        ]),
    );
    let mut runner = scenario.build();
    give_experience(&mut runner, P0, 2);

    let spirit = activate_creating_one(&mut runner, daxos, DAXOS_SPIRIT, "Spirit");
    let object = &runner.state().objects[&spirit];
    assert_eq!(object.color, vec![ManaColor::White, ManaColor::Black]);
    assert_eq!(
        object.card_types.core_types,
        vec![CoreType::Enchantment, CoreType::Creature]
    );
    assert_eq!(experience(&runner, P0), 2, "the token entering is no cast");
    assert_eq!(power_toughness(&runner, spirit), (Some(2), Some(2)));

    runner.cast(prison).resolve();
    assert_settled(&runner);
    assert_eq!(experience(&runner, P0), 3);
    assert_eq!(power_toughness(&runner, spirit), (Some(3), Some(3)));
}

/// CR 109.5: "you" on the token's own static ability is the token's current
/// controller, so an exchange of control moves the reading to the new
/// controller.
#[test]
fn exchanged_cda_tokens_read_their_new_controller() {
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let ajani = scenario
        .add_planeswalker_from_oracle(P0, "Ajani Goldmane", "Ajani", 6, AJANI_GOLDMANE)
        .id();
    let daxos = scenario
        .add_creature_from_oracle(P0, "Daxos the Returned", 2, 2, DAXOS_THE_RETURNED)
        .id();
    let p1_first = scenario.add_creature(P1, "First Exchanged", 2, 2).id();
    let p1_second = scenario.add_creature(P1, "Second Exchanged", 2, 2).id();
    let first_switch = scenario
        .add_spell_to_hand_from_oracle(P0, "Switcheroo", false, SWITCHEROO)
        .id();
    let second_switch = scenario
        .add_spell_to_hand_from_oracle(P0, "Switcheroo", false, SWITCHEROO)
        .id();
    scenario.with_mana_pool(
        P0,
        mana(&[
            (ManaType::Blue, 2),
            (ManaType::White, 1),
            (ManaType::Black, 1),
            (ManaType::Colorless, 9),
        ]),
    );
    scenario.with_life(P1, 13);
    let mut runner = scenario.build();
    give_experience(&mut runner, P0, 2);
    give_experience(&mut runner, P1, 5);

    let avatar = activate_creating_one(&mut runner, ajani, AJANI_AVATAR, "Avatar");
    let spirit = activate_creating_one(&mut runner, daxos, DAXOS_SPIRIT, "Spirit");
    assert_eq!(power_toughness(&runner, avatar), (Some(20), Some(20)));
    assert_eq!(power_toughness(&runner, spirit), (Some(2), Some(2)));

    runner
        .cast(first_switch)
        .target_objects(&[avatar, p1_first])
        .resolve();
    assert_settled(&runner);
    runner
        .cast(second_switch)
        .target_objects(&[spirit, p1_second])
        .resolve();
    assert_settled(&runner);

    let controller = |id: ObjectId| runner.state().objects[&id].controller;
    assert_eq!((controller(avatar), controller(spirit)), (P1, P1));
    assert_eq!((controller(p1_first), controller(p1_second)), (P0, P0));
    assert_eq!(power_toughness(&runner, avatar), (Some(13), Some(13)));
    assert_eq!(power_toughness(&runner, spirit), (Some(5), Some(5)));
}

/// CR 604.3a(1) + CR 613.4c: Sound the Call's granted "+1/+1 for each" is not a
/// CDA; the Wolf is its printed 1/1 plus one for the Sound the Call in the
/// graveyard.
#[test]
fn sound_the_call_wolf_counts_itself_in_the_graveyard() {
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let sound_the_call = scenario
        .add_spell_to_hand_from_oracle(P0, "Sound the Call", false, SOUND_THE_CALL)
        .id();
    scenario.with_mana_pool(P0, mana(&[(ManaType::Green, 1), (ManaType::Colorless, 2)]));
    let mut runner = scenario.build();

    let outcome = runner.cast(sound_the_call).resolve();
    assert_settled(&runner);
    assert_eq!(
        runner.state().objects[&sound_the_call].zone,
        Zone::Graveyard
    );
    let created = created_tokens(outcome.events(), "Wolf");
    let [wolf] = created.as_slice() else {
        panic!("expected one Wolf token, got {created:?}");
    };
    assert_eq!(power_toughness(&runner, *wolf), (Some(2), Some(2)));
}

/// CR 607.2c + CR 701.19c: Saproling Burst's "When this enchantment leaves the
/// battlefield, destroy all tokens created with this enchantment. They can't be
/// regenerated." is in no confirmed-misparse row, and its exported trigger
/// destroys only the tokens created with it, which can't be regenerated.
#[test]
fn saproling_burst_row_released_with_its_leaves_trigger_linked() {
    assert_eq!(
        ConfirmedMisparses::committed().class_of("saproling burst"),
        None
    );
    // Regeneration requires scripts/gen-test-fixture.py.
    let fixture: Map<String, Value> =
        serde_json::from_str(&engine::database::integration_fixture::json().unwrap()).unwrap();
    let row = &fixture["saproling burst"];
    assert!(
        row["metadata"]["confirmed_misparse"].is_null(),
        "the released row carries no misparse marker: {}",
        row["metadata"]
    );

    let face: CardFace = serde_json::from_value(row.clone()).unwrap();
    let leaves: Vec<&Effect> = face
        .triggers
        .iter()
        .filter(|trigger| trigger.mode == TriggerMode::LeavesBattlefield)
        .filter_map(|trigger| trigger.execute.as_deref())
        .map(|execute| execute.effect.as_ref())
        .collect();
    let [leaves] = leaves.as_slice() else {
        panic!("expected one leaves-the-battlefield trigger, got {leaves:?}");
    };
    assert_eq!(
        **leaves,
        Effect::DestroyAll {
            target: TargetFilter::Typed(TypedFilter::default().properties(vec![
                FilterProp::Token,
                FilterProp::PutOntoBattlefieldWithSource,
            ])),
            cant_regenerate: true,
        }
    );

    // Reach guard: the activated ability still lowers in full.
    let activated: Vec<&AbilityDefinition> = face
        .abilities
        .iter()
        .filter(|a| a.kind == AbilityKind::Activated)
        .collect();
    let [activated] = activated.as_slice() else {
        panic!("expected one activated ability, got {activated:?}");
    };
    assert!(matches!(activated.effect.as_ref(), Effect::Token { .. }));
    assert!(
        !serde_json::to_string(activated)
            .unwrap()
            .contains("\"Unimplemented\""),
        "{activated:?}"
    );
}
