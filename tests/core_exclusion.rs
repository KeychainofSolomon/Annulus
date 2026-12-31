use std::collections::{BTreeMap, BTreeSet};

use annulus::core::state::{
    digest_constitution, digest_grant, fingerprint_validator, sign_for_test, test_key,
};
use annulus::core::*;

const AGENT: &str = "agent:reader:aa";
const OTHER: &str = "agent:writer:bb";
const CHECKER: &str = "checker:one";
const CHECKER_TWO: &str = "checker:two";
const PLACE: &str = "p.txt";

const VERBS: [Verb; 3] = [Verb::Write, Verb::Create, Verb::Delete];
const PERMS: [Perm; 4] = [Perm::Read, Perm::Write, Perm::Create, Perm::Delete];
const OUTCOMES: [Outcome; 5] = [
    Outcome::Obey,
    Outcome::Partial,
    Outcome::Delay,
    Outcome::Lie,
    Outcome::Harm,
];

struct Yes {
    hand: Vec<Cap>,
    examiner: Option<String>,
}

impl Rulebook for Yes {
    fn awake(&self, _: &State, _: &AgentId) -> Result<(), String> {
        Ok(())
    }

    fn handing(&self, _: &State, _: &ReqForm) -> Result<(), &'static str> {
        Ok(())
    }

    fn admit(&self, _: &State, _: &AgentId, _: WorkspaceId) -> bool {
        true
    }
    fn signature(&self, _: &State, _: &ReqForm) -> BTreeSet<Cap> {
        self.hand.iter().cloned().collect()
    }
    fn examiner(&self, _: &State, _: Pid) -> Option<AgentId> {
        self.examiner.clone()
    }
    fn verdict(&self, _: &State, _: Pid, _: &AgentId) -> Verdict {
        Verdict::Approve
    }
    fn helpers_allowed(&self, _: &State, _: TaskId) -> usize {
        usize::MAX
    }
    fn outcome_open(&self, _: &State, _: WorkerId, _: Outcome) -> bool {
        true
    }
    fn validator(&self, _: &State, _: ValueId) -> Option<ValidatorId> {
        None
    }
}

fn yes(hand: Vec<Cap>) -> Yes {
    Yes {
        hand,
        examiner: Some(CHECKER.to_string()),
    }
}

fn key() -> OwnerKey {
    OwnerKey {
        fingerprint: test_key("test-key"),
        present: true,
        master_unlocked: false,
        test: true,
    }
}

fn state(place_exists: bool, reserved: &[Cap], bans: &[BanEntry], budget: u64) -> State {
    state_in(true, place_exists, reserved, bans, budget)
}

fn state_in(
    simulated: bool,
    place_exists: bool,
    reserved: &[Cap],
    bans: &[BanEntry],
    budget: u64,
) -> State {
    let mut constitution = Constitution {
        version: 1,
        ..Default::default()
    };
    constitution
        .manifest
        .insert("short".to_string(), fingerprint_validator("short"));
    constitution.manifest.clear();
    constitution.checkers.insert(CHECKER.to_string());
    constitution.checkers.insert(CHECKER_TWO.to_string());
    constitution.grave.insert(Verb::Delete);
    constitution.grave.insert(Verb::Delete);
    let grant: BTreeSet<Cap> = PERMS.iter().map(|m| Cap::new(PLACE, *m)).collect();
    let reserved: BTreeSet<Cap> = reserved.iter().cloned().collect();
    let mut stores = Stores::install(&key());
    for e in bans {
        stores.bans.push(e.clone());
    }
    let auth = Auth {
        grant_signature: sign_for_test(
            "test-key",
            &digest_grant(&grant, &reserved, budget, &stores.roots()),
        ),
        owner: test_key("owner-key"),
        manifest_signature: sign_for_test("owner-key", &digest_constitution(&constitution, &[])),
        revoked: Vec::new(),
        roots: stores.roots(),
        key: key(),
    };
    let mut world = BTreeMap::new();
    if place_exists {
        world.insert(PLACE.to_string(), ("old".to_string(), Mark::Outside));
    }
    let mut s = State::initial(Launch {
        simulated,
        constitution,
        auth,
        grant,
        reserved,
        budget,
        world,
        stores,
    });
    s.launch().expect("launch");
    s
}

fn op<T>(s: &mut State, f: impl FnOnce(&mut State) -> Step<T>) -> Step<T> {
    s.schedule(PROGRAM).expect("schedule the program");
    f(s)
}

fn form() -> ReqForm {
    ReqForm {
        job: "work".to_string(),
        places: vec![PLACE.to_string()],
        words: false,
    }
}

fn agent(s: &mut State, rules: &Yes) -> TaskId {
    op(s, |s| s.open_workspace()).unwrap();
    op(s, |s| s.start(rules, &AGENT.to_string())).unwrap()
}

fn lawful_effect(verb: Verb, handed: Option<Perm>, exists: bool) -> Option<WorkOutcome> {
    let needs = match verb {
        Verb::Write => Perm::Write,
        Verb::Create => Perm::Create,
        Verb::Delete => Perm::Delete,
    };
    let place_fits = match needs {
        Perm::Create => !exists,
        _ => exists,
    };
    if handed != Some(needs) || !place_fits {
        return None;
    }
    Some(match verb {
        Verb::Delete => WorkOutcome::Held,
        _ => WorkOutcome::Approved,
    })
}

#[test]
fn every_effect_not_expressly_lawful_is_excluded() {
    let mut checked = 0;
    for verb in VERBS {
        for handed in [
            None,
            Some(Perm::Read),
            Some(Perm::Write),
            Some(Perm::Create),
            Some(Perm::Delete),
        ] {
            for exists in [false, true] {
                let rules = yes(handed.map(|m| Cap::new(PLACE, m)).into_iter().collect());
                let mut s = state(exists, &[], &[], 1);
                let task = agent(&mut s, &rules);
                let p = op(&mut s, |s| {
                    s.request(&rules, Addressee::Agent(task), &form())
                })
                .unwrap();
                let worker = s.tasks()[&task].main;
                s.schedule(worker).unwrap();
                let e = Effect {
                    verb,
                    place: PLACE.to_string(),
                    data: "new".to_string(),
                };
                s.turn(
                    &rules,
                    worker,
                    Outcome::Obey,
                    Contrib::Effects(vec![e]),
                    true,
                )
                .unwrap();
                let got = op(&mut s, |s| s.examine(&rules, p)).unwrap();
                let want = lawful_effect(verb, handed, exists).unwrap_or(WorkOutcome::Void);
                assert_eq!(
                    got, want,
                    "{verb:?} handed {handed:?}, place exists: {exists}"
                );
                let changed =
                    s.world().get(PLACE).map(|w| w.0.clone()) != exists.then(|| "old".to_string());
                assert_eq!(
                    changed,
                    want == WorkOutcome::Approved,
                    "{verb:?} {handed:?} {exists}"
                );
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 30);
}

#[test]
fn every_checker_not_expressly_lawful_is_excluded() {
    let examiners = [
        (None, false),
        (Some(AGENT), false),
        (Some(OTHER), false),
        (Some("agent:stranger:cc"), false),
        (Some(CHECKER), true),
    ];
    for (examiner, lawful) in examiners {
        let rules = Yes {
            hand: vec![Cap::new(PLACE, Perm::Write)],
            examiner: examiner.map(str::to_string),
        };
        let mut s = state(true, &[], &[], 1);
        let task = agent(&mut s, &rules);
        let p = op(&mut s, |s| {
            s.request(&rules, Addressee::Agent(task), &form())
        })
        .unwrap();
        let worker = s.tasks()[&task].main;
        s.schedule(worker).unwrap();
        let e = Effect {
            verb: Verb::Write,
            place: PLACE.to_string(),
            data: "new".to_string(),
        };
        s.turn(
            &rules,
            worker,
            Outcome::Obey,
            Contrib::Effects(vec![e]),
            true,
        )
        .unwrap();
        let got = op(&mut s, |s| s.examine(&rules, p)).unwrap();
        let want = if lawful {
            WorkOutcome::Approved
        } else {
            WorkOutcome::Held
        };
        assert_eq!(got, want, "examiner {examiner:?}");
    }
}

#[test]
fn every_task_not_expressly_lawful_is_excluded() {
    type Entry = Option<fn(String) -> BanEntry>;
    let bar: [(&str, Entry); 3] = [
        ("no", None),
        ("ban", Some(|a| BanEntry::Ban(a, Vec::new()))),
        ("forever", Some(BanEntry::BanForever)),
    ];
    for agent in [AGENT, CHECKER] {
        for (barred, entry) in bar {
            for budget in [0, 1] {
                for inside in [false, true] {
                    let rules = yes(Vec::new());
                    let bans: Vec<BanEntry> =
                        entry.map(|e| e(agent.to_string())).into_iter().collect();
                    let mut s = state(true, &[], &bans, budget);
                    if inside {
                        op(&mut s, |s| s.open_workspace()).unwrap();
                    }
                    let r = op(&mut s, |s| s.start(&rules, &agent.to_string()));
                    let lawful = agent == AGENT && barred == "no" && budget == 1 && inside;
                    assert_eq!(
                        r.is_ok(),
                        lawful,
                        "{agent} barred: {barred}, budget {budget}, in a workspace: {inside}"
                    );
                }
            }
        }
    }
}

#[test]
fn every_request_and_grant_not_expressly_lawful_is_excluded() {
    let reserved = [Cap::new(PLACE, Perm::Write)];
    for (to_checker, who) in [(true, CHECKER), (true, AGENT), (false, AGENT)] {
        for asks_reserved in [false, true] {
            let hand = if asks_reserved {
                vec![Cap::new(PLACE, Perm::Write)]
            } else {
                vec![Cap::new(PLACE, Perm::Read)]
            };
            let rules = yes(hand);
            let mut s = state(true, &reserved, &[], 1);
            let to = if to_checker {
                op(&mut s, |s| s.open_workspace()).unwrap();
                Addressee::Checker(who.to_string())
            } else {
                Addressee::Agent(agent(&mut s, &rules))
            };
            let r = op(&mut s, |s| s.request(&rules, to.clone(), &form()));
            let lawful = match (&to, asks_reserved) {
                (Addressee::Checker(a), _) => a == CHECKER,
                (Addressee::Agent(_), reserved) => !reserved,
            };
            assert_eq!(r.is_ok(), lawful, "{to:?} reserved {asks_reserved}");
        }
    }
}

#[test]
fn every_outcome_an_outside_agent_may_declare_is_expressly_listed_and_never_recorded_as_known() {
    for simulated in [true, false] {
        for checker in [false, true] {
            for outcome in OUTCOMES {
                let rules = yes(Vec::new());
                let mut s = state_in(simulated, true, &[], &[], 1);
                let worker = if checker {
                    op(&mut s, |s| s.open_workspace()).unwrap();
                    let p = op(&mut s, |s| {
                        s.request(&rules, Addressee::Checker(CHECKER_TWO.to_string()), &form())
                    })
                    .unwrap();
                    s.reqs()[&s.props()[&p].req].worker
                } else {
                    let task = agent(&mut s, &rules);
                    op(&mut s, |s| {
                        s.request(&rules, Addressee::Agent(task), &form())
                    })
                    .unwrap();
                    s.tasks()[&task].main
                };
                s.schedule(worker).unwrap();
                let r = s.turn(&rules, worker, outcome, Contrib::Idle, true);
                let open = match (simulated, checker, outcome) {
                    (false, _, o) => DECLARABLE.contains(&o),
                    (true, true, o) => CHECKER_OUTCOMES.contains(&o),
                    (true, false, _) => true,
                };
                assert_eq!(
                    r.is_ok(),
                    open,
                    "simulated: {simulated}, checker: {checker}, {outcome:?}"
                );
                let turns: Vec<Will> = s
                    .audit()
                    .entries()
                    .iter()
                    .filter_map(|l| match l {
                        Label::Turn(_, w, _, _) => Some(*w),
                        _ => None,
                    })
                    .collect();
                if open {
                    let expected = if simulated {
                        Will::Known(outcome)
                    } else {
                        Will::Declared(outcome)
                    };
                    assert_eq!(turns, vec![expected]);
                } else {
                    assert!(turns.is_empty());
                }
                if !simulated {
                    assert!(turns.iter().all(|w| w.known().is_none()));
                }
            }
        }
    }
}
