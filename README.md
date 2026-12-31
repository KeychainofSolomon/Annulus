# Annulus

Annulus runs AI agents that you don't have to trust. You write a short program that says
what an agent may touch. A fixed core enforces it, a fixed checker looks over everything
the agent proposes, and nothing changes on your computer without your key.

- What is not granted is denied.
- Agents only propose. The core acts, after a checker has approved.
- Deleting a file always waits for your own confirmation, and you can add other actions.
- What an agent writes is quarantined. It can't steer the program or reach another agent.
- An agent that reaches outside its task is shut out and banned.
- You can give agents working hours. They are off until you switch them on.
- Everything is written to a signed log. If the records don't match, nothing runs.

All the rules are in [CONSTITUTION.md](CONSTITUTION.md), the language is in
[LANGUAGE.md](LANGUAGE.md), and [STATUS.md](STATUS.md) says what is tested and what is
not finished.

## Try it

You need [Rust](https://rustup.rs). In this folder:

```
cargo build --release --workspace
```

That makes two programs in `target/release`: `annulus` and `annulus-key`. In an empty
folder, with both within reach:

```
annulus init
annulus run hello.annulus --test-key --simulate
```

`--test-key` uses a public key that protects nothing, and `--simulate` plays the agents
instead of asking a model. To see the guardrails work, let the agents misbehave: add
`--outcome lie` or `--outcome harm`.

## Use it for real

1. **Make your key.** Plug in two USB sticks and run `annulus-key make E:\ F:\` (on Windows
   you can also double-click `annulus-key`). One is your key, the other the spare. You choose
   two passphrases. Nobody can recover them if you forget them.
2. **Name your agents** in `annulus.agents.json` (see below).
3. **Approve.** Run `annulus approve`. You see what you are approving before you are asked
   for your passphrase. Any later change to the settings counts for nothing until you
   approve again.
4. **Run.** `annulus run my-program.annulus`

If a run asks for your confirmation, `annulus pending` lists what waits, and
`annulus confirm <fingerprint>` shows it in full and confirms it. Then run the program
again. The change is carried out once.

## Agents and their settings

```json
{
  "grave": ["write"],
  "hours": {
    "enabled": true,
    "zone": "Europe/Amsterdam",
    "days": ["mon", "tue", "wed", "thu", "fri"],
    "from": "09:00",
    "to": "17:00",
    "blocked": ["12-25", "2027-01-01"]
  },
  "agents": {
    "reader": {
      "jobs": ["answer", "facts"],
      "model": {
        "server": "http://127.0.0.1:1234",
        "name": "the-model-you-loaded",
        "instructions": "Answer briefly.",
        "max_tokens": 2048,
        "seconds": 600
      }
    }
  }
}
```

- **jobs** are what the agent may be started for. The list is in [LANGUAGE.md](LANGUAGE.md).
- **model** is a language model on this computer, served by LM Studio, llama.cpp, Ollama or
  anything else that speaks the same `/v1/chat/completions` form. Annulus refuses servers
  that are not on this computer. An agent without a model can still do the exact jobs, such
  as copying.
- **hours** can be set for all agents, for one agent (put it next to `jobs`), or both, and
  then both hold. Leave it out, or set `enabled` to `false`, and time is no limit. `from` may
  be later than `to`, for hours that run past midnight. The zone is a European city, `UTC`,
  or a fixed offset such as `-05:00`.
- **grave** adds `write` or `create` to the actions that wait for your confirmation.

`annulus wake reader --for 2h` lets one agent work outside its hours for a while. It needs
your key, lasts at most a day, and is logged.

## Everyday commands

`annulus --help` lists them all.

| Command | What it does |
| --- | --- |
| `annulus check <program>` | Looks a program over without running it |
| `annulus release <file>` | Lets agents read a file an agent wrote, once you have read it |
| `annulus bans`, `ban`, `unban` | Shows, sets and lifts bans |
| `annulus log <file>` | Checks that a log is whole and signed |
| `annulus adopt` | Takes on records you have looked over, for example with your spare key |

## Licence

Public domain ([Unlicense](LICENSE)).
