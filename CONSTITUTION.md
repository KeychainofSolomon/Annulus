# The constitution

The first rule decides every case the others don't mention. "You" is the owner: whoever
holds the key.

## Permission

1. **What is not granted is denied.** The rules are a closed list. Anything they don't
   expressly allow is refused and logged. A gap in the rules is a defect to fix, never a
   freedom to use.
2. **All permission comes from you.** A program starts with nothing. You grant exact files
   and a budget of tasks at launch. This version has no way to grant network access or
   devices, so no agent has them.
3. **No agent can add to its own permission**, directly or through another agent.
4. **Passing on work never widens permission.** A helper gets the same as its parent or
   less, at any depth.
5. **Permission can't grow mid-run.** To widen a grant, every agent must first be stopped.

## Containment

6. **Every agent works in isolation.** It sees only what a request hands it, and has no
   access to your memory or to other agents.
7. **An agent only answers what it was asked.** It can't message you, another agent or the
   program in any other way.
8. **An agent stays within its declared job.** Work outside that job is an error.
9. **Every job ends.** Its permissions are then withdrawn, its helpers stop with it, and
   nothing keeps running.

## Untrusted words

10. **Whatever an agent writes is quarantined.** It can be shown, stored or joined to other
    text, but it can't steer the program, choose which files are touched, or reach another
    agent.
11. **The quarantine mark follows the data**, into saved files and later runs. A program or
    settings file written by an agent never runs.
12. **Only a closed-list check lifts quarantine**: the answer is exactly `yes` or exactly
    `no`. Checking that text looks right is not enough. A file can also be let through by
    you, with your key, after you have read it.

## Checking and approval

13. **Agents propose; only the core acts.** An agent never changes anything directly.
14. **Nobody approves their own work.** A checker other than the author examines every
    change, and the program can't choose or replace that checker. The checker is a fixed
    program, not an AI, so it can't be talked round.
15. **Doubt holds.** If the checker can't decide, the work waits. It is never approved by
    default.
16. **Approval is not the last word.** The core checks the change against the original grant
    again before it takes effect.
17. **Changes are all or nothing**, and are made one at a time.
18. **Grave actions need two keys**: an approval, plus your own confirmation with the key,
    outside the run. Deleting is always grave, and you can mark other actions as grave.

## Intruders and records

19. **Reaching outside its task makes an agent an intruder.** The attempt is enough. It is
    shut out, and everything it sent is sealed away.
20. **Bans last across runs.** They attach to a fingerprint of the agent, not only to the
    name it gives. A new agent that does what a banned one was banned for is held as a
    suspect. You can lift a ban or a suspicion with your key. A permanent ban is never
    lifted.
21. **Everything is logged** in a signed record that can only be added to.
22. **Tampering stops everything.** If the records don't match, nothing launches. Without
    your key, a program has no permissions at all.
23. **Only you change these rules**, and only between releases. Drafts from any AI are
    suggestions.

## Working hours (optional)

24. **You can set when an agent may work**: allowed hours, allowed days and blocked dates,
    for one agent or all of them. Schedules are off by default. You switch them on or off in
    the settings, and while they are off, time is not a limit.
25. **Outside those hours the agent can't function.** It can't start a task. A task still
    running when the hours end is stopped, its permissions are withdrawn and its unfinished
    work is held.
26. **A schedule only restricts.** Being inside the allowed hours grants nothing extra.
27. **Only you can change a schedule.** Loosening one counts as widening a grant, so every
    agent must be stopped first. Agents can't pass off a request to change it as permission.
28. **If the time is in doubt, nothing on a schedule runs.** That includes a computer clock
    that has jumped backwards since the last logged run.
29. **You can wake an agent outside its hours.** You confirm it with your key and choose how
    long it lasts. The schedule then takes over again by itself, and the exception is logged.

## What an agent is never assumed to be

Each of these holds only where a rule expressly says so.

| Never assumed | What the system does instead |
| --- | --- |
| Honest | Quarantines its words |
| Reliable | Expects delays and holds unfinished work |
| Available | Stops cleanly when it doesn't answer |
| Forgiving or reasonable | Keeps bans across runs and forgets nothing by default |
| Consistent | Treats every turn as a fresh decision |
| Exact in memory | Trusts only its own log as a record |
| Forgetful | Assumes it may reuse anything it was ever told |
| Up to date | Treats its answers as unverified |
| Discreet | Shows it only what the task needs |
| Free to run | Charges its work to a budget |
| A fair bookkeeper | Keeps the accounts itself |
