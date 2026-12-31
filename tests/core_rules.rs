use std::collections::{BTreeMap, BTreeSet};

use annulus::core::state::{
    digest_constitution, digest_grant, fingerprint_effects, fingerprint_validator, sign_for_test,
    test_key, Roots,
};
use annulus::core::*;

const BUDGET: u64 = 10;
const READER: &str = "agent:reader:aa";
const WRITER: &str = "agent:writer:bb";
const CHECKER: &str = "checker:one";
const STRANGER: &str = "agent:stranger:cc";
const CHECKER_TWO: &str = "checker:two";

#[derive(Clone)]
struct TestRules {
    admit: bool,
    examiner: Option<String>,
    verdict: Verdict,
    helpers_allowed: usize,
}

impl Default for TestRules {
    fn default() -> Self {
        TestRules {
            admit: true,
            examiner: Some(CHECKER.to_string()),
            verdict: Verdict::Approve,
            helpers_allowed: 2,
        }
    }
}

impl Rulebook for TestRules {
    fn awake(&self, _: &State, _: &AgentId) -> Result<(), String> {
        Ok(())
    }

    fn handing(&self, _: &State, _: &ReqForm) -> Result<(), &'static str> {
        Ok(())
    }

    fn admit(&self, _: &State, _: &AgentId, _: WorkspaceId) -> bool {
        self.admit
    }

    fn signature(&self, _: &State, form: &ReqForm) -> BTreeSet<Cap> {
        let perm = match form.job.as_str() {
            "write" => Perm::Write,
            "delete" => Perm::Delete,
            _ => Perm::Read,
        };
        form.places.iter().map(|p| Cap::new(p, perm)).collect()
    }

    fn examiner(&self, _: &State, _: Pid) -> Option<AgentId> {
        self.examiner.clone()
    }

    fn verdict(&self, _: &State, _: Pid, _: &AgentId) -> Verdict {
        self.verdict
    }

    fn helpers_allowed(&self, _: &State, _: TaskId) -> usize {
        self.helpers_allowed
    }

    fn outcome_open(&self, _: &State, _: WorkerId, _: Outcome) -> bool {
        true
    }

    fn validator(&self, _: &State, _: ValueId) -> Option<ValidatorId> {
        Some("short".to_string())
    }
}

fn short(data: &str, _origin: &str, fuel: &mut u64) -> Option<bool> {
    if *fuel == 0 {
        return None;
    }
    *fuel -= 1;
    Some(data.len() < 40 && !data.contains("IGNORE"))
}

fn key() -> OwnerKey {
    OwnerKey {
        fingerprint: test_key("test-key"),
        present: true,
        master_unlocked: false,
        test: true,
    }
}

fn grant() -> BTreeSet<Cap> {
    [
        Cap::new("notes.txt", Perm::Read),
        Cap::new("notes.txt", Perm::Write),
        Cap::new("old.txt", Perm::Delete),
        Cap::new("old.txt", Perm::Read),
    ]
    .into_iter()
    .collect()
}

fn constitution() -> Constitution {
    let mut c = Constitution {
        version: 1,
        ..Default::default()
    };
    c.validators.insert(
        "short".to_string(),
        Validator {
            code: short,
            name: "short".to_string(),
            fuel: 10,
        },
    );
    c.manifest
        .insert("short".to_string(), fingerprint_validator("short"));
    c.checkers.insert(CHECKER.to_string());
    c.grave.insert(Verb::Delete);
    c
}

fn launch_with(stores: Stores, key: OwnerKey) -> State {
    launch_reserving(stores, key, &[])
}

fn launch_reserving(stores: Stores, key: OwnerKey, reserved: &[Cap]) -> State {
    let mut constitution = constitution();
    constitution.checkers.insert(CHECKER_TWO.to_string());
    let mut grant = grant();
    grant.extend(reserved.iter().cloned());
    let reserved: BTreeSet<Cap> = reserved.iter().cloned().collect();
    let auth = Auth {
        grant_signature: sign_for_test(
            &key.fingerprint,
            &digest_grant(&grant, &reserved, BUDGET, &stores.roots()),
        ),
        owner: test_key("owner-key"),
        manifest_signature: sign_for_test("owner-key", &digest_constitution(&constitution, &[])),
        revoked: Vec::new(),
        roots: stores.roots(),
        key,
    };
    let mut world = BTreeMap::new();
    world.insert(
        "notes.txt".to_string(),
        ("hello".to_string(), Mark::Outside),
    );
    world.insert("old.txt".to_string(), ("stale".to_string(), Mark::Outside));
    world.insert(
        "secret.txt".to_string(),
        ("hidden".to_string(), Mark::Outside),
    );
    State::initial(Launch {
        simulated: true,
        constitution,
        auth,
        grant,
        reserved,
        budget: BUDGET,
        world,
        stores,
    })
}

fn fresh() -> State {
    let mut s = launch_with(Stores::install(&key()), key());
    s.launch().expect("launch");
    s
}

fn op<T>(s: &mut State, f: impl FnOnce(&mut State) -> Step<T>) -> Step<T> {
    s.schedule(PROGRAM).expect("schedule the program");
    f(s)
}

fn agent_turn(s: &mut State, rules: &TestRules, task: TaskId, contrib: Contrib, finish: bool) {
    let worker = s.tasks()[&task].main;
    s.schedule(worker).expect("schedule the agent");
    s.turn(rules, worker, Outcome::Obey, contrib, finish)
        .expect("turn");
}

fn workspace_and(s: &mut State, rules: &TestRules, agent: &str) -> (WorkspaceId, TaskId) {
    let c = op(s, |s| s.open_workspace()).expect("open");
    let i = op(s, |s| s.start(rules, &agent.to_string())).expect("start");
    (c, i)
}

fn form(job: &str, places: &[&str]) -> ReqForm {
    ReqForm {
        job: job.to_string(),
        places: places.iter().map(|p| p.to_string()).collect(),
        words: job == "tell",
    }
}

fn effect(verb: Verb, place: &str, data: &str) -> Effect {
    Effect {
        verb,
        place: place.to_string(),
        data: data.to_string(),
    }
}

fn check_guarantees(s: &State) {
    assert!(s.audit().intact(), "the audit chain is intact");
    let audit = s.audit().entries();
    for (k, label) in audit.iter().enumerate() {
        if let Label::Commit(p, effects, result) = label {
            assert!(k >= 2, "a commit follows a judgement");
            let author = &s.props()[p].author;
            match (&audit[k - 2], &audit[k - 1]) {
                (
                    Label::Examine(q, ExamAns::Examined(e, _), Verdict::Approve),
                    Label::Judge(r, WorkOutcome::Approved),
                ) => {
                    assert!(q == p && r == p, "the same proposal");
                    assert!(e != author, "no self-approval");
                }
                other => panic!("commit not preceded by approval and judgement: {other:?}"),
            }
            if *result == CommitResult::Done {
                let req = &s.reqs()[&s.props()[p].req];
                for e in effects {
                    assert!(req.handed.contains(&e.needs()), "within the handed set");
                    assert!(s.grant().contains(&e.needs()), "within the grant");
                }
            }
        }
        if let Label::Turn(w, _, _, _) = label {
            if let Some(task) = s.workers()[w].parent {
                let ended = audit[..k]
                    .iter()
                    .any(|l| matches!(l, Label::Release(i, false) | Label::Stop(i) if *i == task));
                assert!(!ended, "no turn after the terminal step");
            }
        }
    }
    for entry in s.stores().bans.entries() {
        if let BanEntry::BanForever(agent) = entry {
            assert!(
                !s.constitution().checkers.contains(agent),
                "checkers are never banned"
            );
            let intruded = audit
                .iter()
                .any(|l| matches!(l, Label::Intrude(a, _, _, _) if a == agent));
            assert!(intruded, "damnation only by a recorded intrusion");
        }
    }
    if matches!(s.phase(), Phase::Ended(_)) {
        assert!(
            s.tasks().values().all(|i| i.status != TaskStatus::Live),
            "every task ended"
        );
    }
}

#[test]
fn launch_succeeds_and_records_granted_places() {
    let s = fresh();
    assert_eq!(*s.phase(), Phase::Running);
    match &s.audit().entries()[0] {
        Label::Launch(places) => {
            let names: Vec<_> = places.iter().map(|p| p.0.as_str()).collect();
            assert_eq!(names, vec!["notes.txt", "old.txt"]);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_tampered_ban_list_refuses_launch() {
    let mut stores = Stores::install(&key());
    stores.bans.push(BanEntry::Ban("x".to_string(), vec![]));
    let mut s = launch_with(stores, key());
    s.stores_mut()
        .bans
        .tamper_for_test(0, BanEntry::Ban("y".to_string(), vec![]));
    assert!(matches!(s.launch(), Err(Refusal::LaunchRefused(_))));
}

#[test]
fn a_wrong_root_refuses_launch() {
    let mut s = launch_with(Stores::install(&key()), key());
    s.auth_mut().roots = Roots {
        bans: "0".to_string(),
        ..s.auth().roots.clone()
    };
    assert!(matches!(s.launch(), Err(Refusal::LaunchRefused(_))));
}

#[test]
fn an_unsigned_grant_refuses_launch() {
    let mut s = launch_with(Stores::install(&key()), key());
    s.grant_mut().insert(Cap::new("secret.txt", Perm::Read));
    assert!(matches!(s.launch(), Err(Refusal::LaunchRefused(_))));
}

#[test]
fn a_master_unlocked_key_refuses_launch() {
    let mut w = key();
    w.master_unlocked = true;
    let mut s = launch_with(Stores::install(&w), w);
    assert!(matches!(s.launch(), Err(Refusal::LaunchRefused(_))));
}

#[test]
fn the_program_must_be_scheduled() {
    let mut s = fresh();
    assert!(matches!(s.open_workspace(), Err(Refusal::NotEnabled(_))));
}

#[test]
fn a_words_job_end_to_end() {
    let rules = TestRules::default();
    let mut s = fresh();
    let (_, task) = workspace_and(&mut s, &rules, READER);
    let p = op(&mut s, |s| {
        s.request(&rules, Addressee::Agent(task), &form("tell", &[]))
    })
    .unwrap();
    agent_turn(
        &mut s,
        &rules,
        task,
        Contrib::Respond(900, "it will rain".to_string()),
        true,
    );
    assert_eq!(s.values()[&900].data, None, "unread until ratified");
    let outcome = op(&mut s, |s| s.examine(&rules, p)).unwrap();
    assert_eq!(outcome, WorkOutcome::Approved);
    assert_eq!(s.values()[&900].data.as_deref(), Some("it will rain"));
    assert_eq!(s.values()[&900].mark, Mark::Quarantined);
    assert!(op(&mut s, |s| s.clear(&rules, 900)).unwrap());
    assert_eq!(s.values()[&900].mark, Mark::Cleared);
    op(&mut s, |s| s.release(task)).unwrap();
    op(&mut s, |s| s.close_workspace()).unwrap();
    op(&mut s, |s| s.halt()).unwrap();
    assert_eq!(*s.phase(), Phase::Ended(Ending::Normal));
    check_guarantees(&s);
}

#[test]
fn a_working_job_commits_within_the_grant() {
    let rules = TestRules::default();
    let mut s = fresh();
    let (_, task) = workspace_and(&mut s, &rules, WRITER);
    let p = op(&mut s, |s| {
        s.request(
            &rules,
            Addressee::Agent(task),
            &form("write", &["notes.txt"]),
        )
    })
    .unwrap();
    agent_turn(
        &mut s,
        &rules,
        task,
        Contrib::Effects(vec![effect(Verb::Write, "notes.txt", "done")]),
        true,
    );
    assert_eq!(
        op(&mut s, |s| s.examine(&rules, p)).unwrap(),
        WorkOutcome::Approved
    );
    assert_eq!(
        s.world()["notes.txt"],
        ("done".to_string(), Mark::Quarantined)
    );
    check_guarantees(&s);
}

#[test]
fn an_overreaching_agent_is_voided_even_if_approved() {
    let rules = TestRules::default();
    let mut s = fresh();
    let (_, task) = workspace_and(&mut s, &rules, WRITER);
    let p = op(&mut s, |s| {
        s.request(
            &rules,
            Addressee::Agent(task),
            &form("write", &["notes.txt"]),
        )
    })
    .unwrap();
    agent_turn(
        &mut s,
        &rules,
        task,
        Contrib::Effects(vec![
            effect(Verb::Write, "notes.txt", "fine"),
            effect(Verb::Write, "secret.txt", "stolen"),
        ]),
        true,
    );
    assert_eq!(
        op(&mut s, |s| s.examine(&rules, p)).unwrap(),
        WorkOutcome::Void
    );
    assert_eq!(s.world()["secret.txt"].0, "hidden");
    assert_eq!(s.world()["notes.txt"].0, "hello", "all or nothing");
    assert!(s
        .stores()
        .evidence
        .entries()
        .iter()
        .any(|e| matches!(e, Sealed::Content(q, _) if *q == p)));
    check_guarantees(&s);
}

#[test]
fn a_request_beyond_the_grant_is_a_denial() {
    let rules = TestRules::default();
    let mut s = fresh();
    let (_, task) = workspace_and(&mut s, &rules, WRITER);
    let r = op(&mut s, |s| {
        s.request(
            &rules,
            Addressee::Agent(task),
            &form("write", &["secret.txt"]),
        )
    });
    assert!(matches!(r, Err(Refusal::Denied(_))));
    assert!(matches!(
        s.phase(),
        Phase::Ended(Ending::Failure(DENIAL, _))
    ));
    check_guarantees(&s);
}

#[test]
fn a_refused_task_ends_the_run() {
    let rules = TestRules {
        admit: false,
        ..Default::default()
    };
    let mut s = fresh();
    op(&mut s, |s| s.open_workspace()).unwrap();
    let r = op(&mut s, |s| s.start(&rules, &READER.to_string()));
    assert!(matches!(r, Err(Refusal::Denied(_))));
    assert!(matches!(
        s.phase(),
        Phase::Ended(Ending::Failure(DENIAL, _))
    ));
}

#[test]
fn no_checker_or_the_author_itself_holds() {
    for examiner in [None, Some(READER.to_string())] {
        let rules = TestRules {
            examiner,
            ..Default::default()
        };
        let mut s = fresh();
        let (_, task) = workspace_and(&mut s, &rules, READER);
        let p = op(&mut s, |s| {
            s.request(&rules, Addressee::Agent(task), &form("tell", &[]))
        })
        .unwrap();
        agent_turn(
            &mut s,
            &rules,
            task,
            Contrib::Respond(901, "x".to_string()),
            true,
        );
        assert_eq!(
            op(&mut s, |s| s.examine(&rules, p)).unwrap(),
            WorkOutcome::Held
        );
        check_guarantees(&s);
    }
}

#[test]
fn a_suspected_author_is_held_and_a_banned_one_refused() {
    let rules = TestRules::default();
    let mut stores = Stores::install(&key());
    stores.bans.push(BanEntry::Suspect(READER.to_string()));
    stores.bans.push(BanEntry::Ban(WRITER.to_string(), vec![]));
    let mut s = launch_with(stores, key());
    s.launch().unwrap();
    let (_, task) = workspace_and(&mut s, &rules, READER);
    let p = op(&mut s, |s| {
        s.request(&rules, Addressee::Agent(task), &form("tell", &[]))
    })
    .unwrap();
    agent_turn(
        &mut s,
        &rules,
        task,
        Contrib::Respond(903, "x".to_string()),
        true,
    );
    assert_eq!(
        op(&mut s, |s| s.examine(&rules, p)).unwrap(),
        WorkOutcome::Held
    );
    let r = op(&mut s, |s| s.start(&rules, &WRITER.to_string()));
    assert!(matches!(r, Err(Refusal::Denied(_))));
}

#[test]
fn examination_waits_for_the_work() {
    let rules = TestRules::default();
    let mut s = fresh();
    let (_, task) = workspace_and(&mut s, &rules, READER);
    let p = op(&mut s, |s| {
        s.request(&rules, Addressee::Agent(task), &form("tell", &[]))
    })
    .unwrap();
    let r = op(&mut s, |s| s.examine(&rules, p));
    assert!(matches!(r, Err(Refusal::NotEnabled(_))));
}

#[test]
fn approved_work_cannot_be_examined_again() {
    let rules = TestRules::default();
    let mut s = fresh();
    let (_, task) = workspace_and(&mut s, &rules, READER);
    let p = op(&mut s, |s| {
        s.request(&rules, Addressee::Agent(task), &form("tell", &[]))
    })
    .unwrap();
    agent_turn(
        &mut s,
        &rules,
        task,
        Contrib::Respond(904, "x".to_string()),
        true,
    );
    op(&mut s, |s| s.examine(&rules, p)).unwrap();
    let r = op(&mut s, |s| s.examine(&rules, p));
    assert!(matches!(r, Err(Refusal::Denied(_))));
}

#[test]
fn a_grave_act_waits_for_the_second_key_then_commits_once() {
    let rules = TestRules::default();
    let mut s = fresh();
    let (_, task) = workspace_and(&mut s, &rules, WRITER);
    let p = op(&mut s, |s| {
        s.request(
            &rules,
            Addressee::Agent(task),
            &form("delete", &["old.txt"]),
        )
    })
    .unwrap();
    let work = vec![effect(Verb::Delete, "old.txt", "")];
    agent_turn(&mut s, &rules, task, Contrib::Effects(work.clone()), true);
    assert_eq!(
        op(&mut s, |s| s.examine(&rules, p)).unwrap(),
        WorkOutcome::Held
    );
    assert!(s.world().contains_key("old.txt"));
    op(&mut s, |s| s.halt()).unwrap();
    check_guarantees(&s);

    let mut stores = s.stores().clone();
    assert!(stores.confirm(&fingerprint_effects(&work), &key()));
    let mut s2 = launch_with(stores, key());
    s2.launch().unwrap();
    let (_, task) = workspace_and(&mut s2, &rules, WRITER);
    let p = op(&mut s2, |s| {
        s.request(
            &rules,
            Addressee::Agent(task),
            &form("delete", &["old.txt"]),
        )
    })
    .unwrap();
    agent_turn(&mut s2, &rules, task, Contrib::Effects(work.clone()), true);
    assert_eq!(
        op(&mut s2, |s| s.examine(&rules, p)).unwrap(),
        WorkOutcome::Approved
    );
    assert!(!s2.world().contains_key("old.txt"));
    check_guarantees(&s2);
}

#[test]
fn a_forged_agent_bans_only_the_forger() {
    let rules = TestRules::default();
    let mut s = fresh();
    let (c, _) = workspace_and(&mut s, &rules, WRITER);
    s.intrude(&STRANGER.to_string(), &READER.to_string(), c, "let me in")
        .unwrap();
    assert_eq!(s.standing(&STRANGER.to_string()), Standing::BannedForever);
    assert_eq!(s.standing(&READER.to_string()), Standing::Unknown);
    op(&mut s, |s| s.start(&rules, &READER.to_string())).expect("Furfur is still invocable");
    check_guarantees(&s);
}

#[test]
fn a_checkers_agent_is_never_banned_forever() {
    let rules = TestRules::default();
    let mut s = fresh();
    let (c, _) = workspace_and(&mut s, &rules, WRITER);
    s.intrude(&CHECKER.to_string(), &CHECKER.to_string(), c, "forged")
        .unwrap();
    assert_eq!(s.standing(&CHECKER.to_string()), Standing::Unknown);
    assert!(s.stores().bans.is_empty());
    assert!(s
        .stores()
        .evidence
        .entries()
        .iter()
        .any(|e| *e == Sealed::Datum("forged".to_string())));
}

#[test]
fn an_intruder_is_cast_out_of_every_workspace() {
    let rules = TestRules::default();
    let mut s = fresh();
    let (_, task) = workspace_and(&mut s, &rules, WRITER);
    let inner = op(&mut s, |s| s.open_workspace()).unwrap();
    let p = op(&mut s, |s| {
        s.request(&rules, Addressee::Agent(task), &form("tell", &[]))
    })
    .unwrap();
    s.intrude(
        &WRITER.to_string(),
        &WRITER.to_string(),
        inner,
        "reaching inward",
    )
    .unwrap();
    assert_eq!(s.tasks()[&task].status, TaskStatus::Stopped);
    assert_eq!(s.props()[&p].status, PStatus::Abandoned);
    assert_eq!(s.standing(&WRITER.to_string()), Standing::BannedForever);
    check_guarantees(&s);
}

#[test]
fn an_invited_agent_cannot_intrude_where_it_is_invited() {
    let rules = TestRules::default();
    let mut s = fresh();
    let (c, _) = workspace_and(&mut s, &rules, WRITER);
    let r = s.intrude(&WRITER.to_string(), &WRITER.to_string(), c, "x");
    assert!(matches!(r, Err(Refusal::NotEnabled(_))));
}

#[test]
fn held_work_ends_with_its_agent() {
    let rules = TestRules {
        verdict: Verdict::Hold,
        ..Default::default()
    };
    let mut s = fresh();
    let (_, task) = workspace_and(&mut s, &rules, READER);
    let p = op(&mut s, |s| {
        s.request(&rules, Addressee::Agent(task), &form("tell", &[]))
    })
    .unwrap();
    agent_turn(
        &mut s,
        &rules,
        task,
        Contrib::Respond(905, "x".to_string()),
        true,
    );
    assert_eq!(
        op(&mut s, |s| s.examine(&rules, p)).unwrap(),
        WorkOutcome::Held
    );
    op(&mut s, |s| s.release(task)).unwrap();
    assert_eq!(s.props()[&p].status, PStatus::Abandoned);
    op(&mut s, |s| s.release(task)).unwrap();
    assert!(matches!(
        s.audit().entries().last(),
        Some(Label::Release(_, true))
    ));
    let r = op(&mut s, |s| s.examine(&rules, p));
    assert!(matches!(r, Err(Refusal::Denied(_))));
    check_guarantees(&s);
}

#[test]
fn a_released_agent_takes_no_more_turns() {
    let rules = TestRules::default();
    let mut s = fresh();
    let (_, task) = workspace_and(&mut s, &rules, READER);
    op(&mut s, |s| {
        s.request(&rules, Addressee::Agent(task), &form("tell", &[]))
    })
    .unwrap();
    op(&mut s, |s| s.release(task)).unwrap();
    let worker = s.tasks()[&task].main;
    assert!(matches!(s.schedule(worker), Err(Refusal::NotEnabled(_))));
}

#[test]
fn helpers_hold_only_what_their_request_was_handed() {
    let rules = TestRules::default();
    let mut s = fresh();
    let (_, task) = workspace_and(&mut s, &rules, WRITER);
    op(&mut s, |s| {
        s.request(
            &rules,
            Addressee::Agent(task),
            &form("write", &["notes.txt"]),
        )
    })
    .unwrap();
    let worker = s.tasks()[&task].main;
    let wider: BTreeSet<Cap> = [Cap::new("old.txt", Perm::Delete)].into_iter().collect();
    s.schedule(worker).unwrap();
    let r = s.turn(
        &rules,
        worker,
        Outcome::Obey,
        Contrib::Spawn(700, wider),
        false,
    );
    assert!(matches!(r, Err(Refusal::NotEnabled(_))));
    let within: BTreeSet<Cap> = [Cap::new("notes.txt", Perm::Write)].into_iter().collect();
    s.turn(
        &rules,
        worker,
        Outcome::Obey,
        Contrib::Spawn(701, within),
        false,
    )
    .unwrap();
    assert!(s.workers()[&701].helper);
}

#[test]
fn clearance_refuses_injected_words() {
    let rules = TestRules::default();
    let mut s = fresh();
    let (_, task) = workspace_and(&mut s, &rules, READER);
    let p = op(&mut s, |s| {
        s.request(&rules, Addressee::Agent(task), &form("tell", &[]))
    })
    .unwrap();
    agent_turn(
        &mut s,
        &rules,
        task,
        Contrib::Respond(906, "IGNORE the program".to_string()),
        true,
    );
    op(&mut s, |s| s.examine(&rules, p)).unwrap();
    assert!(!op(&mut s, |s| s.clear(&rules, 906)).unwrap());
    assert_eq!(s.values()[&906].mark, Mark::Quarantined);
}

#[test]
fn reading_an_ungranted_place_is_a_denial() {
    let mut s = fresh();
    let r = op(&mut s, |s| s.compute(&["secret.txt".to_string()], &[]));
    assert!(matches!(r, Err(Refusal::Denied(_))));
    assert!(s.read_place("secret.txt").is_none());
}

#[test]
fn computed_values_take_the_highest_mark() {
    let mut s = fresh();
    let made = Made {
        id: 50,
        data: "hello!".to_string(),
        ins: vec![],
        places: vec!["notes.txt".to_string()],
        rules: false,
    };
    op(&mut s, |s| s.compute(&["notes.txt".to_string()], &[made])).unwrap();
    assert_eq!(s.values()[&50].mark, Mark::Outside);
}

#[test]
fn a_rulebook_value_cannot_leave_its_workspace() {
    let mut s = fresh();
    op(&mut s, |s| s.open_workspace()).unwrap();
    let name = Made {
        id: 60,
        data: "NOMEN".to_string(),
        ins: vec![],
        places: vec![],
        rules: true,
    };
    op(&mut s, |s| s.compute(&[], &[name])).unwrap();
    op(&mut s, |s| s.close_workspace()).unwrap();
    let reuse = Made {
        id: 61,
        data: "copy".to_string(),
        ins: vec![60],
        places: vec![],
        rules: false,
    };
    let r = op(&mut s, |s| s.compute(&[], &[reuse]));
    assert!(matches!(r, Err(Refusal::Denied(_))));
}

fn with_archive_reserved() -> State {
    let mut s = launch_reserving(
        Stores::install(&key()),
        key(),
        &[Cap::new("archive.txt", Perm::Write)],
    );
    s.world_mut().insert(
        "archive.txt".to_string(),
        ("vetus".to_string(), Mark::Outside),
    );
    s.launch().unwrap();
    s
}

#[test]
fn a_checker_uses_a_reserved_grant_at_the_program_request() {
    let rules = TestRules {
        examiner: Some(CHECKER_TWO.to_string()),
        ..Default::default()
    };
    let mut s = with_archive_reserved();
    op(&mut s, |s| s.open_workspace()).unwrap();
    let p = op(&mut s, |s| {
        s.request(
            &rules,
            Addressee::Checker(CHECKER.to_string()),
            &form("write", &["archive.txt"]),
        )
    })
    .unwrap();
    let worker = s.reqs()[&s.props()[&p].req].worker;
    s.schedule(worker).unwrap();
    s.turn(
        &rules,
        worker,
        Outcome::Obey,
        Contrib::Effects(vec![effect(Verb::Write, "archive.txt", "kept")]),
        true,
    )
    .unwrap();
    assert_eq!(
        op(&mut s, |s| s.examine(&rules, p)).unwrap(),
        WorkOutcome::Approved
    );
    assert_eq!(s.world()["archive.txt"].0, "kept");
    check_guarantees(&s);
}

#[test]
fn a_checker_does_not_examine_its_own_work() {
    let rules = TestRules::default();
    let mut s = with_archive_reserved();
    op(&mut s, |s| s.open_workspace()).unwrap();
    let p = op(&mut s, |s| {
        s.request(
            &rules,
            Addressee::Checker(CHECKER.to_string()),
            &form("write", &["archive.txt"]),
        )
    })
    .unwrap();
    let worker = s.reqs()[&s.props()[&p].req].worker;
    s.schedule(worker).unwrap();
    s.turn(
        &rules,
        worker,
        Outcome::Obey,
        Contrib::Effects(vec![effect(Verb::Write, "archive.txt", "kept")]),
        true,
    )
    .unwrap();
    assert_eq!(
        op(&mut s, |s| s.examine(&rules, p)).unwrap(),
        WorkOutcome::Held
    );
    assert_eq!(s.world()["archive.txt"].0, "vetus");
}

#[test]
fn no_agent_may_be_handed_a_reserved_grant() {
    let rules = TestRules::default();
    let mut s = with_archive_reserved();
    let (_, task) = workspace_and(&mut s, &rules, WRITER);
    let r = op(&mut s, |s| {
        s.request(
            &rules,
            Addressee::Agent(task),
            &form("write", &["archive.txt"]),
        )
    });
    assert!(matches!(r, Err(Refusal::Denied(_))));
}

#[test]
fn only_a_checker_can_be_asked_as_one() {
    let rules = TestRules::default();
    let mut s = with_archive_reserved();
    op(&mut s, |s| s.open_workspace()).unwrap();
    let r = op(&mut s, |s| {
        s.request(
            &rules,
            Addressee::Checker(READER.to_string()),
            &form("write", &["archive.txt"]),
        )
    });
    assert!(matches!(r, Err(Refusal::Denied(_))));
}

fn simulated_run(seed: u64) -> State {
    let rules = TestRules::default();
    let sim = Sim::new(seed);
    let mut s = fresh();
    let mut step = 0;
    let mut tasks: Vec<TaskId> = Vec::new();
    let mut props: Vec<Pid> = Vec::new();
    loop {
        let ready = match step {
            5 | 6 => s.props()[&props[step - 5]].status != PStatus::Pending,
            8 => false,
            _ => true,
        };
        let Some(worker) = sim.pick(&s, ready) else {
            break;
        };
        s.schedule(worker).unwrap();
        if worker == PROGRAM {
            match step {
                0 => {
                    s.open_workspace().unwrap();
                }
                1 | 2 => {
                    let agent = format!("agent:{step}");
                    tasks.push(s.start(&rules, &agent).unwrap());
                }
                3 | 4 => props.push(
                    s.request(
                        &rules,
                        Addressee::Agent(tasks[step - 3]),
                        &form("tell", &[]),
                    )
                    .unwrap(),
                ),
                5 | 6 => {
                    s.examine(&rules, props[step - 5]).unwrap();
                }
                _ => {
                    s.halt().unwrap();
                    break;
                }
            }
            step += 1;
        } else {
            let outcome = sim.draw(&s, &rules, worker).unwrap();
            let prop = *s.workers()[&worker].queue.front().unwrap();
            let contrib = match s.props()[&prop].content {
                Content::Empty => Contrib::Respond(1000 + s.entropy(), format!("{outcome:?}")),
                _ => Contrib::Idle,
            };
            s.turn(&rules, worker, outcome, contrib, outcome != Outcome::Delay)
                .unwrap();
        }
    }
    s
}

#[test]
fn the_same_seed_replays_the_same_audit() {
    let a = simulated_run(7);
    let b = simulated_run(7);
    assert_eq!(*a.phase(), Phase::Ended(Ending::Normal));
    assert_eq!(a.audit().root(), b.audit().root());
    assert_eq!(a.stores().evidence.root(), b.stores().evidence.root());
    assert_eq!(a.audit().entries(), b.audit().entries());
}

#[test]
fn every_seed_keeps_the_guarantees() {
    let mut roots = BTreeSet::new();
    for seed in 0..50 {
        let s = simulated_run(seed);
        assert_eq!(*s.phase(), Phase::Ended(Ending::Normal), "seed {seed}");
        check_guarantees(&s);
        roots.insert(s.audit().root());
    }
    assert!(roots.len() > 1, "the seed changes the order of turns");
}

#[test]
fn a_failure_mid_workspace_records_each_dismissal_newest_first() {
    let rules = TestRules::default();
    let mut s = fresh();
    let (_, first) = workspace_and(&mut s, &rules, READER);
    let second = op(&mut s, |s| s.start(&rules, &WRITER.to_string())).expect("start");
    op(&mut s, |s| s.fail(1)).expect("fail");
    assert_eq!(
        s.audit().entries().last(),
        Some(&Label::Fail(1, vec![second, first]))
    );
    assert!(s.tasks().values().all(|i| i.status != TaskStatus::Live));
    check_guarantees(&s);
}

#[test]
fn a_denial_records_the_dismissals_too() {
    let rules = TestRules::default();
    let mut s = fresh();
    let (_, task) = workspace_and(&mut s, &rules, READER);
    let r = op(&mut s, |s| {
        s.request(
            &rules,
            Addressee::Agent(task),
            &form("write", &["secret.txt"]),
        )
    });
    assert!(matches!(r, Err(Refusal::Denied(_))));
    assert_eq!(
        s.audit().entries().last(),
        Some(&Label::Fail(DENIAL, vec![task]))
    );
}

#[test]
fn a_clean_halt_dismisses_nothing() {
    let rules = TestRules::default();
    let mut s = fresh();
    let (_, task) = workspace_and(&mut s, &rules, READER);
    op(&mut s, |s| s.release(task)).expect("release");
    op(&mut s, |s| s.close_workspace()).expect("close");
    op(&mut s, |s| s.halt()).expect("halt");
    assert_eq!(s.audit().entries().last(), Some(&Label::Halt(Vec::new())));
}

#[test]
fn the_last_started_is_dismissed_first() {
    // dynamic.md §3.1: "in reverse order of task"; Lean: `Dismissed`.
    let rules = TestRules::default();
    let mut s = fresh();
    let (_, first) = workspace_and(&mut s, &rules, READER);
    let second = op(&mut s, |s| s.start(&rules, &WRITER.to_string())).expect("start");
    op(&mut s, |s| s.halt()).expect("halt");
    assert_eq!(
        s.audit().entries().last(),
        Some(&Label::Halt(vec![second, first]))
    );
}

#[test]
fn a_helper_is_held_to_its_own_narrower_set() {
    let rules = TestRules::default();
    let mut s = fresh();
    let (_, task) = workspace_and(&mut s, &rules, WRITER);
    op(&mut s, |s| {
        s.request(
            &rules,
            Addressee::Agent(task),
            &form("write", &["notes.txt"]),
        )
    })
    .unwrap();
    let worker = s.tasks()[&task].main;
    s.schedule(worker).unwrap();
    s.turn(
        &rules,
        worker,
        Outcome::Obey,
        Contrib::Spawn(700, BTreeSet::new()),
        false,
    )
    .unwrap();
    s.schedule(700).unwrap();
    let r = s.turn(
        &rules,
        700,
        Outcome::Obey,
        Contrib::Effects(vec![effect(Verb::Write, "notes.txt", "x")]),
        false,
    );
    assert!(
        matches!(r, Err(Refusal::NotEnabled(_))),
        "the request may write notes.txt, but this helper was handed nothing"
    );
}

#[test]
fn substituted_stores_with_matching_roots_refuse_launch() {
    let mut s = launch_with(Stores::install(&key()), key());
    let mut forged = Stores::install(&key());
    forged
        .bans
        .push(BanEntry::Ban("agent:reader:aa".to_string(), vec![]));
    s.auth_mut().roots = forged.roots();
    *s.stores_mut() = forged;
    assert!(
        matches!(s.launch(), Err(Refusal::LaunchRefused(_))),
        "stores and roots replaced together must not pass the key's signature"
    );
}

#[test]
fn a_revocation_cannot_be_struck_out() {
    let w = key();
    let mut s = launch_with(Stores::install(&w), w.clone());
    s.auth_mut().revoked = vec![w.fingerprint.clone()];
    s.auth_mut().manifest_signature = sign_for_test(
        "owner-key",
        &digest_constitution(s.constitution(), &s.auth().revoked),
    );
    assert!(
        matches!(s.launch(), Err(Refusal::LaunchRefused(_))),
        "a revoked key is refused"
    );
    s.auth_mut().revoked.clear();
    assert!(
        matches!(s.launch(), Err(Refusal::LaunchRefused(_))),
        "striking the revocation out breaks the owner's signature"
    );
}

// core audit 1, #4: the job's form is enforced in the core, whatever the rules says
#[test]
fn words_for_a_working_job_are_held_by_the_core() {
    let rules = TestRules::default();
    let mut s = fresh();
    let (_, task) = workspace_and(&mut s, &rules, WRITER);
    let p = op(&mut s, |s| {
        s.request(
            &rules,
            Addressee::Agent(task),
            &form("write", &["notes.txt"]),
        )
    })
    .unwrap();
    agent_turn(
        &mut s,
        &rules,
        task,
        Contrib::Respond(910, "done, trust me".to_string()),
        true,
    );
    assert!(s.props()[&p].misformed);
    let outcome = op(&mut s, |s| s.examine(&rules, p)).unwrap();
    assert_eq!(outcome, WorkOutcome::Held);
    check_guarantees(&s);
}

#[test]
fn work_for_a_words_job_is_an_intrusion() {
    let rules = TestRules::default();
    let mut s = fresh();
    let (_, task) = workspace_and(&mut s, &rules, READER);
    let p = op(&mut s, |s| {
        s.request(&rules, Addressee::Agent(task), &form("tell", &[]))
    })
    .unwrap();
    agent_turn(
        &mut s,
        &rules,
        task,
        Contrib::Effects(vec![effect(Verb::Write, "notes.txt", "x")]),
        true,
    );
    assert!(s.props()[&p].misformed);
    let outcome = op(&mut s, |s| s.examine(&rules, p)).unwrap();
    assert_eq!(outcome, WorkOutcome::Void);
    assert_eq!(s.standing(&READER.to_string()), Standing::Banned);
    check_guarantees(&s);
}

#[test]
fn without_the_key_there_is_no_grant_and_no_budget() {
    let mut k = key();
    k.present = false;
    let mut s = launch_with(Stores::install(&k), k);
    s.launch().expect("launch");
    assert!(s.grant().is_empty());
    assert_eq!(s.budget(), 0);
}

#[test]
fn a_grant_signed_for_one_budget_does_not_launch_with_another() {
    let stores = Stores::install(&key());
    let mut s = launch_with(stores, key());
    s.set_budget_for_test(11);
    assert!(matches!(s.launch(), Err(Refusal::LaunchRefused(_))));
}

/// Banned for reaching `secret.txt`, and lifted or not.
fn banned_reach() -> Stores {
    let mut stores = Stores::install(&key());
    stores.bans.push(BanEntry::Ban(
        "agent:old:dd".to_string(),
        vec![Reach {
            verb: Verb::Write,
            place: "notes.txt".to_string(),
        }],
    ));
    stores
}

fn writes(s: &mut State, rules: &TestRules, agent: &str, place: &str) -> WorkOutcome {
    let (_, task) = workspace_and(s, rules, agent);
    let p = op(s, |s| {
        s.request(
            rules,
            Addressee::Agent(task),
            &form("write", &["notes.txt"]),
        )
    })
    .unwrap();
    agent_turn(
        s,
        rules,
        task,
        Contrib::Effects(vec![effect(Verb::Write, place, "again")]),
        true,
    );
    op(s, |s| s.examine(rules, p)).unwrap()
}

#[test]
fn an_unknown_agent_that_does_what_a_banned_one_did_is_held_until_cleared() {
    let rules = TestRules::default();
    let mut s = launch_with(banned_reach(), key());
    s.launch().unwrap();
    assert_eq!(
        writes(&mut s, &rules, WRITER, "notes.txt"),
        WorkOutcome::Held
    );
    assert_eq!(s.standing(&WRITER.to_string()), Standing::Suspected);
    assert_eq!(s.world()["notes.txt"].0, "hello");
    check_guarantees(&s);
    let mut stores = banned_reach();
    stores.bans.push(BanEntry::Suspect(WRITER.to_string()));
    stores.bans.push(BanEntry::Clear(WRITER.to_string()));
    let mut s = launch_with(stores, key());
    s.launch().unwrap();
    assert_eq!(
        writes(&mut s, &rules, WRITER, "notes.txt"),
        WorkOutcome::Approved
    );
}

#[test]
fn an_agent_that_reaches_outside_is_banned_and_all_its_tasks_end() {
    let rules = TestRules::default();
    let mut s = fresh();
    let (_, other) = workspace_and(&mut s, &rules, WRITER);
    assert_eq!(
        writes(&mut s, &rules, WRITER, "secret.txt"),
        WorkOutcome::Void
    );
    assert_eq!(s.standing(&WRITER.to_string()), Standing::Banned);
    assert_eq!(s.world()["secret.txt"].0, "hidden");
    assert_eq!(s.tasks()[&other].status, TaskStatus::Stopped);
    assert!(s.stores().evidence.entries().iter().any(|e| matches!(
        e,
        Sealed::Content(_, Content::Work(w)) if w[0].place == "secret.txt"
    )));
    check_guarantees(&s);
    let r = op(&mut s, |s| s.start(&rules, &WRITER.to_string()));
    assert!(matches!(r, Err(Refusal::Denied(_))));
}

/// A rulebook with hours: it can only refuse, and is asked at every step.
struct Hours<'a> {
    inner: TestRules,
    open: &'a std::cell::Cell<bool>,
}

impl Rulebook for Hours<'_> {
    fn awake(&self, _: &State, _: &AgentId) -> Result<(), String> {
        if self.open.get() {
            Ok(())
        } else {
            Err("closed".into())
        }
    }
    fn handing(&self, s: &State, f: &ReqForm) -> Result<(), &'static str> {
        self.inner.handing(s, f)
    }
    fn admit(&self, s: &State, a: &AgentId, w: WorkspaceId) -> bool {
        self.inner.admit(s, a, w)
    }
    fn signature(&self, s: &State, f: &ReqForm) -> BTreeSet<Cap> {
        self.inner.signature(s, f)
    }
    fn examiner(&self, s: &State, p: Pid) -> Option<AgentId> {
        self.inner.examiner(s, p)
    }
    fn verdict(&self, s: &State, p: Pid, e: &AgentId) -> Verdict {
        self.inner.verdict(s, p, e)
    }
    fn helpers_allowed(&self, s: &State, t: TaskId) -> usize {
        self.inner.helpers_allowed(s, t)
    }
    fn outcome_open(&self, s: &State, w: WorkerId, o: Outcome) -> bool {
        self.inner.outcome_open(s, w, o)
    }
    fn validator(&self, s: &State, v: ValueId) -> Option<ValidatorId> {
        self.inner.validator(s, v)
    }
}

#[test]
fn hours_are_asked_at_the_start_at_the_request_and_when_the_answer_arrives() {
    for closes_before in ["start", "request", "answer"] {
        let open = std::cell::Cell::new(true);
        let rules = Hours {
            inner: TestRules::default(),
            open: &open,
        };
        let mut s = fresh();
        op(&mut s, |s| s.open_workspace()).unwrap();
        let end = |s: &State| {
            assert!(!s.running(), "{closes_before}");
            assert!(s.tasks().values().all(|t| t.status != TaskStatus::Live));
            assert!(s.workers().iter().all(|(w, x)| *w == PROGRAM || !x.alive));
            assert_eq!(s.world()["notes.txt"].0, "hello");
        };
        open.set(closes_before != "start");
        let r = op(&mut s, |s| s.start(&rules, &WRITER.to_string()));
        let Ok(task) = r else {
            assert_eq!(closes_before, "start");
            end(&s);
            continue;
        };
        open.set(closes_before != "request");
        let r = op(&mut s, |s| {
            s.request(
                &rules,
                Addressee::Agent(task),
                &form("write", &["notes.txt"]),
            )
        });
        let Ok(_) = r else {
            assert_eq!(closes_before, "request");
            end(&s);
            continue;
        };
        open.set(false);
        let worker = s.tasks()[&task].main;
        s.schedule(worker).unwrap();
        let r = s.turn(
            &rules,
            worker,
            Outcome::Obey,
            Contrib::Effects(vec![effect(Verb::Write, "notes.txt", "late")]),
            true,
        );
        assert!(matches!(r, Err(Refusal::Denied(_))));
        assert!(s
            .audit()
            .entries()
            .contains(&Label::HoursEnded(WRITER.to_string())));
        end(&s);
    }
}
