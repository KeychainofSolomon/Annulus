# Status

Version 0.1.0. It works and is tested, but it is young, and nobody outside the project has
reviewed it. Try it on files you have a copy of.

## Tested

194 tests cover the core, the checker, the records, the key, the language, the working hours
and the commands. They include attacks: agents that lie, reach outside, cite files they
weren't given or imitate the program's own output; tampered, rolled-back and deleted
records; forged and revoked keys; a clock that jumps backwards; and runs cut off after every
step of saving. Models are tested against a small stand-in server.

## Not proven

No mathematical proof is claimed for this version. The project it grew out of has proofs
about a model of its core, but this core has been changed since, and nobody has shown that
either program matches that model.

## Known gaps

- **A folder swapped at the last moment.** Annulus refuses paths that go through links. If
  another program on your computer swaps a folder for a link between that check and the
  write, the write could land elsewhere. An agent can't do this, but malware could.
- **Isolation is by what an agent is told, not by locking it in.** A model is asked over a
  local connection and gets no tools from Annulus. What the model's own server can do on
  your computer is outside Annulus's reach, so don't give that server tools or plugins.
- **The checker checks conduct, not quality.** An approved answer can be wrong.
- **An open computer.** Someone who controls your computer while your key is in use can
  misuse it. The key protects against changes made while it is away.
- **Permanent bans are set by you.** Reaching outside earns a ban that you can lift. The
  core can also ban a proven intruder for good, but in this version agents have no channel
  through which such an intrusion could arrive.
- **Helpers.** The core has rules for agents that start helpers, but no agent can start one
  yet.
