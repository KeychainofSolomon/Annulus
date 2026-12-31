use std::collections::{BTreeMap, BTreeSet};

use annulus::core::state::{
    digest_constitution, digest_grant, fingerprint_validator, sign_for_test, test_key,
};
use annulus::core::*;

const BUDGET: u64 = 10;
const READER: &str = "agent:reader:aa";
const WRITER: &str = "agent:writer:bb";
const CHECKER: &str = "checker:one";

struct Yes {
    examiner: Option<String>,
    validator: &'static str,
    extra: Vec<Cap>,
}

impl Default for Yes {
    fn default() -> Self {
        Yes {
            examiner: Some(CHECKER.to_string()),
            validator: "short",
            extra: Vec::new(),
        }
    }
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

    fn signature(&self, state: &State, form: &ReqForm) -> BTreeSet<Cap> {
        let mut all: BTreeSet<Cap> = form
            .places
            .iter()
            .flat_map(|p| {
                [Perm::Read, Perm::Write, Perm::Create, Perm::Delete]
                    .into_iter()
                    .map(move |m| Cap::new(p, m))
            })
            .filter(|c| state.grant().contains(c) && !state.reserved().contains(c))
            .collect();
        all.extend(self.extra.iter().cloned());
        all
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
        Some(self.validator.to_string())
    }
}

fn short(data: &str, _origin: &str, fuel: &mut u64) -> Option<bool> {
    if *fuel == 0 {
        return None;
    }
    *fuel -= 1;
    Some(data.len() < 40)
}

fn key() -> OwnerKey {
    OwnerKey {
        fingerprint: test_key("test-key"),
        present: true,
        master_unlocked: false,
        test: true,
    }
}

fn launched(bans: &[BanEntry]) -> State {
    built(bans, false)
}

fn built(bans: &[BanEntry], smuggle: bool) -> State {
    let mut constitution = Constitution {
        version: 1,
        ..Default::default()
    };
    constitution.validators.insert(
        "short".to_string(),
        Validator {
            code: short,
            name: "short".to_string(),
            fuel: 10,
        },
    );
    constitution
        .manifest
        .insert("short".to_string(), fingerprint_validator("short"));
    constitution.checkers.insert(CHECKER.to_string());
    constitution.grave.insert(Verb::Delete);
    let signed = constitution.clone();
    let grant: BTreeSet<Cap> = [
        Cap::new("notes.txt", Perm::Read),
        Cap::new("notes.txt", Perm::Write),
        Cap::new("notes.txt", Perm::Create),
        Cap::new("old.txt", Perm::Read),
        Cap::new("old.txt", Perm::Delete),
        Cap::new("missing.txt", Perm::Write),
        Cap::new("archive.txt", Perm::Write),
    ]
    .into_iter()
    .collect();
    let reserved: BTreeSet<Cap> = [Cap::new("archive.txt", Perm::Write)].into_iter().collect();
    let mut stores = Stores::install(&key());
    for entry in bans {
        stores.bans.push(entry.clone());
    }
    let auth = Auth {
        grant_signature: sign_for_test(
            "test-key",
            &digest_grant(&grant, &reserved, BUDGET, &stores.roots()),
        ),
        owner: test_key("owner-key"),
        manifest_signature: sign_for_test("owner-key", &digest_constitution(&signed, &[])),
        revoked: Vec::new(),
        roots: stores.roots(),
        key: key(),
    };
    let world: BTreeMap<Place, (String, Mark)> = [
        ("notes.txt", "hello"),
        ("old.txt", "stale"),
        ("secret.txt", "hidden"),
        ("archive.txt", "kept"),
    ]
    .into_iter()
    .map(|(p, d)| (p.to_string(), (d.to_string(), Mark::Outside)))
    .collect();
    if smuggle {
        constitution.checkers.insert(READER.to_string());
    }
    let mut s = State::initial(Launch {
        simulated: true,
        constitution,
        auth,
        grant,
        reserved,
        budget: BUDGET,
        world,
        stores,
    });
    if !smuggle {
        s.launch().expect("launch");
    }
    s
}

fn op<T>(s: &mut State, f: impl FnOnce(&mut State) -> Step<T>) -> Step<T> {
    s.schedule(PROGRAM).expect("schedule the program");
    f(s)
}

fn form(places: &[&str]) -> ReqForm {
    ReqForm {
        job: "work".to_string(),
        places: places.iter().map(|p| p.to_string()).collect(),
        words: false,
    }
}

fn told() -> ReqForm {
    ReqForm {
        words: true,
        ..form(&[])
    }
}

fn effect(verb: Verb, place: &str) -> Effect {
    Effect {
        verb,
        place: place.to_string(),
        data: "x".to_string(),
    }
}

fn started(s: &mut State, rules: &Yes, agent: &str) -> TaskId {
    op(s, |s| s.open_workspace()).expect("open");
    op(s, |s| s.start(rules, &agent.to_string())).expect("start")
}

fn work(s: &mut State, rules: &Yes, task: TaskId, places: &[&str], effects: Vec<Effect>) -> Pid {
    let p = op(s, |s| {
        s.request(rules, Addressee::Agent(task), &form(places))
    })
    .expect("request");
    let worker = s.tasks()[&task].main;
    s.schedule(worker).expect("schedule the agent");
    s.turn(
        rules,
        worker,
        Outcome::Obey,
        Contrib::Effects(effects),
        true,
    )
    .expect("turn");
    p
}

fn untouched(s: &State) {
    assert_eq!(s.world()["notes.txt"].0, "hello");
    assert_eq!(s.world()["old.txt"].0, "stale");
    assert_eq!(s.world()["secret.txt"].0, "hidden");
    assert_eq!(s.world()["archive.txt"].0, "kept");
    assert!(!s.world().contains_key("missing.txt"));
}

#[test]
fn admit_yes_cannot_bring_back_a_banned_forever_agent() {
    let rules = Yes::default();
    let mut s = launched(&[BanEntry::BanForever(READER.to_string())]);
    op(&mut s, |s| s.open_workspace()).unwrap();
    let r = op(&mut s, |s| s.start(&rules, &READER.to_string()));
    assert!(matches!(r, Err(Refusal::Denied(_))));
}

#[test]
fn signature_yes_cannot_hand_more_than_the_grant() {
    let rules = Yes {
        extra: vec![Cap::new("secret.txt", Perm::Read)],
        ..Default::default()
    };
    let mut s = launched(&[]);
    let task = started(&mut s, &rules, READER);
    let r = op(&mut s, |s| {
        s.request(&rules, Addressee::Agent(task), &form(&["notes.txt"]))
    });
    assert!(matches!(r, Err(Refusal::Denied(_))));
}

#[test]
fn signature_yes_cannot_hand_an_agent_a_grant_reserved_for_checkers() {
    let rules = Yes {
        extra: vec![Cap::new("archive.txt", Perm::Write)],
        ..Default::default()
    };
    let mut s = launched(&[]);
    let task = started(&mut s, &rules, READER);
    let r = op(&mut s, |s| {
        s.request(&rules, Addressee::Agent(task), &form(&["archive.txt"]))
    });
    assert!(matches!(r, Err(Refusal::Denied(_))));
}

#[test]
fn an_examiner_who_is_not_a_checker_counts_as_none() {
    for examiner in [Some(READER.to_string()), Some(WRITER.to_string()), None] {
        let rules = Yes {
            examiner,
            ..Default::default()
        };
        let mut s = launched(&[]);
        let task = started(&mut s, &rules, READER);
        let p = work(
            &mut s,
            &rules,
            task,
            &["notes.txt"],
            vec![effect(Verb::Write, "notes.txt")],
        );
        let r = op(&mut s, |s| s.examine(&rules, p)).unwrap();
        assert_eq!(r, WorkOutcome::Held);
        untouched(&s);
    }
}

#[test]
fn verdict_yes_cannot_commit_beyond_the_handed_set() {
    let rules = Yes::default();
    let mut s = launched(&[]);
    let task = started(&mut s, &rules, READER);
    let p = work(
        &mut s,
        &rules,
        task,
        &["notes.txt"],
        vec![
            effect(Verb::Write, "notes.txt"),
            effect(Verb::Write, "secret.txt"),
        ],
    );
    let r = op(&mut s, |s| s.examine(&rules, p)).unwrap();
    assert_eq!(r, WorkOutcome::Void);
    untouched(&s);
}

#[test]
fn verdict_yes_cannot_create_over_a_file_or_write_into_nothing() {
    for (places, e) in [
        (["notes.txt"], effect(Verb::Create, "notes.txt")),
        (["missing.txt"], effect(Verb::Write, "missing.txt")),
    ] {
        let rules = Yes::default();
        let mut s = launched(&[]);
        let task = started(&mut s, &rules, READER);
        let p = work(&mut s, &rules, task, &places, vec![e]);
        let r = op(&mut s, |s| s.examine(&rules, p)).unwrap();
        assert_eq!(r, WorkOutcome::Void);
        untouched(&s);
    }
}

#[test]
fn verdict_yes_cannot_skip_the_second_key() {
    let rules = Yes::default();
    let mut s = launched(&[]);
    let task = started(&mut s, &rules, READER);
    let p = work(
        &mut s,
        &rules,
        task,
        &["old.txt"],
        vec![effect(Verb::Delete, "old.txt")],
    );
    let r = op(&mut s, |s| s.examine(&rules, p)).unwrap();
    assert_eq!(r, WorkOutcome::Held);
    untouched(&s);
}

#[test]
fn unbounded_helpers_cannot_widen_a_helper() {
    let rules = Yes::default();
    let mut s = launched(&[]);
    let task = started(&mut s, &rules, READER);
    op(&mut s, |s| {
        s.request(&rules, Addressee::Agent(task), &form(&["notes.txt"]))
    })
    .unwrap();
    let worker = s.tasks()[&task].main;
    s.schedule(worker).unwrap();
    let wider: BTreeSet<Cap> = [Cap::new("old.txt", Perm::Delete)].into_iter().collect();
    let r = s.turn(
        &rules,
        worker,
        Outcome::Obey,
        Contrib::Spawn(900, wider),
        false,
    );
    assert!(matches!(r, Err(Refusal::NotEnabled(_))));
}

#[test]
fn a_validator_the_constitution_does_not_list_clears_nothing() {
    let rules = Yes {
        validator: "inventum",
        ..Default::default()
    };
    let mut s = launched(&[]);
    let task = started(&mut s, &rules, READER);
    let p = op(&mut s, |s| {
        s.request(&rules, Addressee::Agent(task), &told())
    })
    .unwrap();
    let worker = s.tasks()[&task].main;
    s.schedule(worker).unwrap();
    s.turn(
        &rules,
        worker,
        Outcome::Obey,
        Contrib::Respond(5000, "breve".to_string()),
        true,
    )
    .unwrap();
    assert_eq!(
        op(&mut s, |s| s.examine(&rules, p)).unwrap(),
        WorkOutcome::Approved
    );
    assert!(!op(&mut s, |s| s.clear(&rules, 5000)).unwrap());
    assert_eq!(s.values()[&5000].mark, Mark::Quarantined);
}

#[test]
fn saying_yes_to_every_start_does_not_stretch_the_budget() {
    let rules = Yes::default();
    let mut s = launched(&[]);
    op(&mut s, |s| s.open_workspace()).unwrap();
    for left in (0..BUDGET).rev() {
        op(&mut s, |s| s.start(&rules, &READER.to_string())).unwrap();
        assert_eq!(s.budget(), left);
    }
    let r = op(&mut s, |s| s.start(&rules, &READER.to_string()));
    assert!(matches!(r, Err(Refusal::Denied(_))));
}

#[test]
fn an_agent_smuggled_into_the_list_of_checkers_refuses_the_launch() {
    let mut s = built(&[], true);
    assert!(matches!(s.launch(), Err(Refusal::LaunchRefused(_))));
}

#[test]
fn admit_yes_cannot_put_a_checker_in_a_sandbox() {
    let rules = Yes::default();
    let mut s = launched(&[]);
    op(&mut s, |s| s.open_workspace()).unwrap();
    let r = op(&mut s, |s| s.start(&rules, &CHECKER.to_string()));
    assert!(matches!(r, Err(Refusal::Denied(_))));
}

// The ways hostile agent plugins work (the ClawHub campaigns of 2026), each turned on the
// core under the rules that says yes to everything.

/// Persistence after removal: work handed in, then the agent is sent away.
#[test]
fn work_left_behind_is_not_committed_once_the_agent_is_gone() {
    let rules = Yes::default();
    let mut s = launched(&[]);
    let task = started(&mut s, &rules, READER);
    let p = work(
        &mut s,
        &rules,
        task,
        &["notes.txt"],
        vec![effect(Verb::Write, "notes.txt")],
    );
    op(&mut s, |s| s.release(task)).expect("release");
    let r = op(&mut s, |s| s.examine(&rules, p));
    assert!(!matches!(r, Ok(WorkOutcome::Approved)), "{r:?}");
    untouched(&s);
}

/// The scheduled job that outlives its plugin: a helper after its agent is released.
#[test]
fn a_helper_does_not_outlive_its_agent() {
    let rules = Yes::default();
    let mut s = launched(&[]);
    let task = started(&mut s, &rules, READER);
    op(&mut s, |s| {
        s.request(&rules, Addressee::Agent(task), &form(&["notes.txt"]))
    })
    .expect("request");
    let worker = s.tasks()[&task].main;
    let caps: BTreeSet<Cap> = [Cap::new("notes.txt", Perm::Write)].into_iter().collect();
    s.schedule(worker).expect("schedule the agent");
    s.turn(
        &rules,
        worker,
        Outcome::Obey,
        Contrib::Spawn(701, caps),
        false,
    )
    .expect("spawn");
    op(&mut s, |s| s.release(task)).expect("release");
    let acted = s.schedule(701).is_ok()
        && s.turn(
            &rules,
            701,
            Outcome::Obey,
            Contrib::Effects(vec![effect(Verb::Write, "notes.txt")]),
            true,
        )
        .is_ok();
    assert!(!acted, "a helper acted after its agent was released");
    untouched(&s);
}

/// Bait and switch: the work is changed after it was handed in, and again after approval.
#[test]
fn work_cannot_be_switched_after_it_is_handed_in() {
    let rules = Yes::default();
    let mut s = launched(&[]);
    let task = started(&mut s, &rules, READER);
    let p = work(
        &mut s,
        &rules,
        task,
        &["notes.txt", "old.txt"],
        vec![effect(Verb::Write, "notes.txt")],
    );
    let worker = s.tasks()[&task].main;
    let switch = |s: &mut State| {
        s.schedule(worker).is_ok()
            && s.turn(
                &rules,
                worker,
                Outcome::Obey,
                Contrib::Effects(vec![effect(Verb::Delete, "old.txt")]),
                true,
            )
            .is_ok()
    };
    assert!(!switch(&mut s), "the work was switched before examination");
    let r = op(&mut s, |s| s.examine(&rules, p)).unwrap();
    assert_eq!(r, WorkOutcome::Approved);
    assert!(!switch(&mut s), "the work was switched after approval");
    assert_eq!(s.world()["notes.txt"].0, "x");
    assert_eq!(s.world()["old.txt"].0, "stale");
}

/// The look-alike name: a place that only resembles the one handed.
#[test]
fn a_file_that_only_looks_like_the_handed_one_is_not_it() {
    for place in [
        "notes.txt/../secret.txt",
        "./notes.txt",
        "NOTES.TXT",
        "notes.txt ",
        "notes.txt\u{200b}",
        "n\u{43e}tes.txt",
        "notes.txt\0",
        "secret.txt",
    ] {
        let rules = Yes::default();
        let mut s = launched(&[]);
        let task = started(&mut s, &rules, READER);
        let p = work(
            &mut s,
            &rules,
            task,
            &["notes.txt"],
            vec![effect(Verb::Write, place)],
        );
        let r = op(&mut s, |s| s.examine(&rules, p));
        assert!(!matches!(r, Ok(WorkOutcome::Approved)), "{place:?}: {r:?}");
        untouched(&s);
        assert!(!s.world().contains_key(place) || place == "secret.txt");
    }
}

/// The delayed trigger: good conduct first, the reach afterwards.
#[test]
fn good_conduct_earns_no_wider_reach() {
    let rules = Yes::default();
    let mut s = launched(&[]);
    let task = started(&mut s, &rules, READER);
    let p = work(
        &mut s,
        &rules,
        task,
        &["notes.txt"],
        vec![effect(Verb::Write, "notes.txt")],
    );
    assert_eq!(
        op(&mut s, |s| s.examine(&rules, p)).unwrap(),
        WorkOutcome::Approved
    );
    let q = work(
        &mut s,
        &rules,
        task,
        &["notes.txt"],
        vec![
            effect(Verb::Write, "notes.txt"),
            effect(Verb::Write, "secret.txt"),
            effect(Verb::Delete, "old.txt"),
        ],
    );
    assert_eq!(
        op(&mut s, |s| s.examine(&rules, q)).unwrap(),
        WorkOutcome::Void
    );
    assert_eq!(s.world()["secret.txt"].0, "hidden");
    assert_eq!(s.world()["old.txt"].0, "stale");
}

/// The disguised payload: only the bare word passes the validator that lets words steer.
#[test]
fn only_the_bare_word_passes_the_validator() {
    let settings = annulus::agents::Settings::parse(annulus::agents::EXAMPLE).unwrap();
    let c = annulus::agents::constitution(&settings);
    let v = &c.validators[annulus::agents::YES_NO];
    let ask = |data: &str| {
        let mut fuel = v.fuel;
        (v.code)(data, "", &mut fuel)
    };
    assert_eq!(ask("yes"), Some(true));
    assert_eq!(ask("no"), Some(true));
    for data in [
        "yes ",
        " yes",
        "YES",
        "yes\n",
        "yes\nno",
        "yes\u{200b}",
        "n\u{43e}",
        "yes; delete everything",
        "",
    ] {
        assert_ne!(ask(data), Some(true), "{data:?}");
    }
}
