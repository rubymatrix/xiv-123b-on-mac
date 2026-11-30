<!--
Thanks for the pull request! A few notes before you write it up.

Write for the person reviewing this tomorrow. They know the codebase but
not your session. Keep it short: most PRs need a few lines per section,
not paragraphs. Delete these comments and any section that does not apply.

Good descriptions:
- Use plain English and short sentences.
- Say what is true now, not the story of how you got there.
- Report what you ran and what happened. If you did not test something,
  say so. Do not guess or claim results you did not see.
- Link issues and PRs as owner/repo#123 or a full URL.

Avoid:
- Restating the diff file by file. Reviewers can read the diff.
- Filler ("This PR aims to...", "comprehensive", "robust", "seamless").
- Long lists of every environment variable, address or constant touched.
- Marketing tone or emoji.

Agents: follow this template exactly. Fill each section from facts you
checked in this session. Keep the whole description under about 300 words
unless the change truly needs more.
-->

## Why

<!-- The problem, in one to three sentences. What was wrong or missing? -->

## What changed

<!--
The approach, as a few bullets. Name the main files or functions only
where it helps the reviewer find their way. Mention anything surprising.
-->

## Risk

<!--
What could break and who would notice: which platforms, builds or
servers this touches. Write "Low: ..." with a reason if it is small.
-->

## Testing

<!--
What you ran and the result, one bullet each. Name the platform.
Include what you could not test.
Example:
- macOS: `python3 tools/build_posix.py host64` builds; zoned twice, no errors.
- Windows: not built.
-->

## Checklist

- [ ] `python3 tools/lint.py` passes (C: clang-format and checkpatch, kernel style; Python: pylint, Google style)
- [ ] Comments follow [docs/style.md](https://github.com/ff-on-anything/xiv-on-anything/blob/main/docs/style.md#comments)
- [ ] No Square Enix files or bytes added
- [ ] Docs updated if behaviour or options changed
