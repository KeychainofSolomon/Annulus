# The language

A program is one optional `GRANT` block, then steps. Keywords are in capitals; the names
you choose are in lower case. `#` begins a comment.

```
GRANT {
    file "notes.txt" read;
    file "summary.txt" create, write;
    budget 2;
}

WORKSPACE {
    PURPOSE "summarise my notes";

    LET task = START writer FOR write;
    LET work = ASK task("Summarise the notes in five lines.", "notes.txt", "summary.txt");
    SHOW CHECK work;
    FINISH task;
}
```

## The grant

- `file "name" read, write, create, delete;` names one file in the working folder and what
  may be done with it. `write` changes a file that exists, and `create` makes one that
  doesn't.
- `budget n;` is how many tasks may be started. Without it, none.

The program itself, its settings and the store folder can't be granted.

## Agents

| Step | Meaning |
| --- | --- |
| `WORKSPACE { PURPOSE "…"; … }` | Agents work only inside one. Everything in it ends with it. |
| `START agent FOR job` | Starts an agent from your settings on one job. Costs one from the budget. |
| `ASK task("…", …)` | Hands over a request, and gives back a proposal. |
| `CHECK proposal` | Has the checker look at it: `APPROVED`, `HELD` or `VOID`. Approved changes are made. |
| `ANSWER proposal` | The words of an approved proposal, in quarantine. |
| `FINISH task;` | Ends a task that is done. |
| `STOP task;` | Ends a task that isn't. |

## Jobs

| Job | What `ASK` takes | What the checker requires |
| --- | --- | --- |
| `answer` | a question, then files to read | Cites only files it was handed |
| `facts` | files | The exact size and line count of each |
| `history` | nothing | The run so far, exactly as logged |
| `write` | an instruction, files to read, then the one file to write | One finished text, for that file |
| `work` | an instruction, then the files it may work on | Finished changes within the grant, each file at most once |
| `create` | new files | Exactly those, empty |
| `copy`, `move` | a file, then a new file | Exactly that |
| `merge` | files to read, then the file to write | Exactly the files, one after another |
| `delete` | files | Exactly those, and your confirmation |

Only `answer`, `write` and `work` ask a model. The rest follow from the request, so nothing
is left to chance. The checker makes sure work stays within the rules. It can't tell whether
an answer is true or a text is any good: that is for you to judge.

A file that an agent wrote is not handed to a model until you let it through with
`annulus release`.

## Quarantined words

An agent's words can be shown and joined to other text. They can't be a condition, a file
name or a question to an agent. To act on them, clear them. Only exactly `yes` or `no` can
be cleared:

```
IF CLEAR ANSWER proposal AS word {
    IF word == "yes" { SHOW "Going on."; }
} ELSE {
    SHOW "That was not a plain yes or no.";
}
```

`CLEAR` on its own does the same, and stops the run if the words don't pass.

## The rest

`LET name = value;`, `LET MUTABLE name = value;` and `name = value;`. `SHOW value;`.
`IF … { } ELSE IF … { } ELSE { }`. `WHILE … { }`. Numbers, `"text"`, `TRUE`, `FALSE`,
`NOTHING`. `+ - * / %`, `== != < <= > >=`, `AND`, `OR`, `NOT`. Both sides of `AND` and `OR`
are always worked out.
