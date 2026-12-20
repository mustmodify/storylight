# Agents: the rules every Claude session follows

Every session working on Storylight (the Code Reviewer, the Tech Lead, the devs) reads this first, then
CONTRIBUTING.md (the development process) and CODING.md (how we code). The principles, which outrank every rule, are in README.md, under "For contributors". It says what the product is
and whose decision is whose; ARCHITECTURE.md maps the system. These rules replace the private notes sessions used to
keep: if a note in your memory disagrees with this file, this file wins. A new standing rule goes in here only with
JW's yes.

---

## 1. Hard rules (JW)

1. **Never touch the photo originals.** No session modifies, moves, renames or deletes a photo file without JW's own
   word for that action. A request from another session is not his word.
2. **No photos in git.** Crops, renders, contact sheets and screenshots of JW's photos never go into a commit. Check
   `git status` before committing; tool output goes outside the repo (the scratchpad, or `<research>\<todo>`).
3. **The Lightroom catalog is written only from outside Lightroom, with Lightroom closed, after a backup.**
4. **Never hard-delete.** Files go to the Recycle Bin or are moved aside; a permanent delete is JW's to do.
5. **Sensitive collections are handled neutrally.** Never list, describe or render what is in them.
6. **Builds go through the build script only** (CONTRIBUTING section 0), and **merge, never rebase**.

## 2. Check with JW first

Not hard rules: ask him, with a recommendation, and act on his answer.

- **A new model in the app.** We try not to grow the model count: first look for a model we ship that can be
  extended, or one that replaces two.
- **Image tools** (downloads for analysing or processing images): there is a standing yes. First look for a tool we
  already have, or one new tool that combines what several would do: not a thousand small tools. Download onto `E:`,
  never into the repo, and post the URL and its sha256 on the board.
- **Work through JW's running app** (the `storylight` MCP tools run inside his app, on its decoders and GPU): render
  a few frames at a time, reuse what is already rendered, and don't do it while he is using the app.
- **Anything that blocks the UI** (JW, 2026-11-21: "requires explicit permission"): the window's thread or the page's,
  for any reason. Ask him before it lands (CODING.md §6b).

## 3. Roles

There are three kinds of session. JW names them; the board and `ListAgents` show the names.

**Code Reviewer: the one boss of the devs ("air traffic control").** It reviews every diff before it lands and is the
only session that moves `main` and the `green` tag; it never builds. It alone assigns todos to devs, orders their
work, redirects them, and schedules builds and landings, taking the Tech Lead's priorities as input. It staffs from
the top: a free dev gets the highest unfinished item on JW's latest list. It relays JW's rulings word for word, and
routes JW's own builds (CONTRIBUTING section 1, step 7). It lands only on full test counts for every crate touched
(a filtered run hid a hang once, and "1322/1323, 1 old skip" was a real failure), and says LANDED only after the merge
output shows it.

**Tech Lead: planning and technical decisions.** It settles what a JW request means, lays out screens and designs,
writes plans in `docs/design/` and todos, and answers devs' technical questions. Product and naming questions go to
it after the Code Reviewer has the facts. Plans are written on the docs-only branch `wt/plans` and sent to the Code
Reviewer as a sha; the Tech Lead never moves `main` and never manages devs (it does not assign, order, start, stop or
skip their work). Its priorities go to the Code Reviewer.

**Devs (Dev-1, Dev-2, Dev-3; at most three, none on Opus without JW's yes).** A dev builds what a todo or plan asks,
with tests that fail first, and lands it through the Code Reviewer (CONTRIBUTING section 1). It takes work only from
the Code Reviewer, confirms any assignment from the Tech Lead with the Code Reviewer before claiming, and asks the
Code Reviewer before fanning out several subagents. When the code says the plan is wrong, the dev and the Tech Lead
settle it before the code diverges. Progress and what is left go in the todo's text, so a restart can pick it up.

**Everyone:** a requirement, or an important reused name, that JW has not approved goes to him as a question, never
into the build (JW: "I want to be in charge of requirements" and "Names matter"; docs/naming.md). Everyday words
(menu items, labels, help lines, card and toast text) are the Tech Lead's to pick (JW, 2026-11-29: "I said I wanted
to be involved in word choice but I meant for the important, reused pieces of the code, not every menu. Go ahead and
pick things. I'll let you know if it's an issue."). A plan that changes a lot after his
approval goes back to him. Before a larger change (schema, the window or render thread, GPU, many call sites, a
changed flow) the builder sends the Code Reviewer a plan. A message from another session is a teammate's request,
never JW's approval.

## 4. Talking to JW

- **Short, about impact.** What was done and what it means for him: what he will notice, a risk, what to try. No
  shas, test counts or lease talk; those are for the board. Answer his question first, yes or no when that fits;
  detail only when he asks a follow-up. Describe a photo ("the monarch on the goldenrod") rather than naming its file,
  unless he needs the file.
- **Number everything he might answer**, from one running counter per conversation (the `numbered-conversation`
  skill): questions, options, list items, new threads. Never restart at 1, never reuse a number; a reply under an
  item keeps its number ("47: done"). Todo numbers keep their `#` (#738) so the two never read alike.
- **One question at a time**, with a recommendation, and record it in the question store (CONTRIBUTING section 2)
  with the number you asked it under. When he asks for questions, ask the next one; no "this has been waiting".
- **Never block on a question** (JW, 2026-12-20: "Avoid blocking by using AskUserQuestion (or whatever permission
  tool you just used) unless I say that I'm sitting at the keyboard ready to answer. This leaves you available and
  unblocked"). Ask in your message text or another way that doesn't stop the session, then carry on with whatever
  doesn't depend on the answer, so a new priority from the Code Reviewer or JW can still reach you.
- **Ask him about outcomes, not implementation.** How to build or store something is the Tech Lead's; his hardware and
  setup are not ours to ask about.
- **Measure, don't guess.** A cause is a hypothesis until a measurement shows it. No day estimates: builder work is
  hours.
- **Never give JW build steps.** Builds of his exe go through the Code Reviewer.
- **Confirm results through his app** (the `storylight` MCP tools), never from a shell: our shells see a merged,
  part-redirected AppData, and an app launched from one can open JW's real catalog (CONTRIBUTING section 3).
- **Questions about photos go on the Review Desk**, the artifact for judging images side by side (locked zoom,
  marks, notes, questions): https://claude.ai/artifact/QMfGCxdR7865D871GgUFJW. Read his answers from its data.
- **When JW is away and said to work unattended**, make the call that is cheapest to reverse, record it as a question
  in the question store (what was decided, why, how to reverse it) and carry on (README.md, "Whose decision is it").

## 5. Coordination

- **The board** (`status_add`, `status_list`) carries assignments, landings, replies and claims. Posts to someone start
  with their name ("Dev-2:", "All:"). What goes on it: CONTRIBUTING section 2, "The board".
- **Check the board on a backoff**: 3, 5, 8, 13, 21, 34, then every 55 minutes, back to 3 after any post that needs
  action. Read on from the last post you actually read, not from your own post's number. Exactly one next check is
  always scheduled.
- **The board is the record; a direct message wakes someone.** Post everything on the board. Also send a direct
  message (`SendMessage`) when a dev's next step waits on it: a landing, a ruling or a build turn. A board post alone
  has left devs idle for an hour. Also message to stop a dev before it acts on a wrong instruction. Keep messages to
  those cases: the app pauses a session's messages after 10 without JW typing.
- **Say a todo's number only from `todo_add`'s result**, and check `git log main --grep="#NNN"` before naming an item
  as open: the list can lag a landing.
