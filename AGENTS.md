# xiv-on-anything — agent rules

Code standards are in [docs/style.md](docs/style.md). Read it before
writing code. The rules below are the ones agents most often break.

## Writing

All text, not only comments: docs, READMEs, commit messages, help text,
error messages. Details in [docs/style.md](docs/style.md#writing).

- Plain English for people: short sentences, everyday words.
- Don't over-explain. Say it once, then stop.
- No walls of text: paragraphs of about three sentences, lists for
  several points.

## Comments

- Comment only what the code cannot say: why it exists, a non-obvious
  contract, or how a subsystem fits into the rest. Self-explanatory code
  gets no comment.
- Plain English, short sentences, simple words. No jargon chains, no
  colon-and-semicolon run-ons.
- Never narrate the change ("now", "fixed", "was", "updated to",
  "as requested"). That goes in the commit message.
- No hedging ("probably", "just in case"), no restating the code, no
  commented-out code.
- When you change code, fix or delete any comment it made untrue.

## Style

- C: Linux kernel style (tabs, 80 columns, K&R braces, `/* */` comments).
- Python: Google style (4 spaces, 80 columns, module docstrings).
- Do not reformat code you are not otherwise changing. Reformatting goes
  in its own commit.

## Before committing

```bash
python3 tools/lint.py
```

It must pass. Run `python3 tools/lint.py --setup` once first. It checks
the lines you changed:

- C, C++, Objective-C: clang-format with the kernel layout (`--fix`
  rewrites the lines for you).
- C: the kernel's `checkpatch.pl`, plus `/* */` comments and 80 columns.
- Python: pylint with Google's rules.

## Pull requests

Use [.github/pull_request_template.md](.github/pull_request_template.md)
for the description, including when you open a PR with `gh pr create`.

- Same rules as comments: plain English, short, no filler.
- Explain why and the approach. Do not walk through the diff.
- Report only tests you ran and what they showed. Say what you did not
  test.
- About 300 words at most, unless the change needs more.
