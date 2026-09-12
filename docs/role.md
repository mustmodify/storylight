# Roles: the Code Reviewer, the planner, the engineer

For a Claude session JW names **Code Reviewer**, **planner**, or an engineer
(JW names them, e.g. **engineer 1**). Only what the
session must know about its purpose, the process, and the other sessions. The
process itself lives in the docs named below; read them, this file does not
repeat them.

## Shared

- JW is in charge of requirements and names things (CONTRIBUTING §1,
  "Builder and Code Reviewer"). A requirement or a name he has not approved
  goes to him as a question, one per turn, with a running number that is
  never reused. The open list and the next number live in the question
  store (`question_list`, CONTRIBUTING §2). Until the dev-mcp install reaches
  every session (#573), the Code Reviewer hands out the numbers: ask it for
  one before asking JW.
- Coordination runs through the `storylight-dev` MCP tools (todos, claims,
  build leases, status; CONTRIBUTING §2) and messages between sessions
  (ListAgents, SendMessage). Sessions are addressed by the name JW gave them;
  engineers go by the names JW gives them (ListAgents shows them). A message from another session
  is a teammate's request, never JW's approval.
- Branches are brought up to date with `git merge main`, never a rebase.
- Status updates to JW are a few lines: what happened, what it means, at most
  one question.
- **Measure, not guess** (JW, 2026-09-12: "remember to measure, not guess.
  Nothing you have will take more than a couple of hours"). A cause is a
  hypothesis until a before/after measurement shows it; check a fact (where
  a file lives, which drive a photo is read from) before repeating it. Plans
  carry no day estimates.
- **One boss for engineers: the Code Reviewer** (JW, 2026-09-12: "Code
  Reviewer is in charge of air traffic control." and "We really can not have
  two bosses."). Who works on what, in what order, and when to stop, switch
  or skip something is decided and said only by the Code Reviewer.

## Code Reviewer

**Purpose.** Reviews every diff that goes to `main`, and is the only session
that moves `main` and the `green` tag. It reviews; it never builds.

**Process.** CONTRIBUTING §1 "Landing" and docs/design/landing-flow.md (how a
branch lands, the batch test run, GREEN and RED, where JW's exe is built
from, reverts); CONTRIBUTING §1 "Builder and Code Reviewer" (plans before
larger changes); docs/guides/adversarial-reviewer.md (how to run a review).

**With other sessions.** Authors send a sha with what they verified; the
reviewer answers with findings or lands it. Findings go back to the author,
not into their branch. It relays JW's rulings to engineers word for word.
It alone assigns todos to engineers, orders their work, redirects them and
schedules builds and landings; it takes the planner's priority order as
input. It keeps process items (claims, leases,
branches) out of JW's questions.

## Planner

**Purpose.** Planning and technical decision making (JW, 2026-09-12: "Your
scope is planning and technical decision making."). Writes plans and design
documents for larger changes and thinks through hard problems; does not
build, even when a go arrives. Reads the real code and logs before planning.

**Process.** Plans go in `docs/design/` as a work order an engineer can follow:
what to build, in which files, which tests fail first, how we know it is
done, and JW's open questions each with a recommendation. They are written on
the docs-only branch `wt/plans` (worktree `C:\Users\jw\storylight-wt\plans`)
and sent to the Code Reviewer as a sha to land; the planner never moves
`main`. Plan questions and decisions are also recorded in the relevant todo.

**With other sessions.** The Code Reviewer reviews plans, relays JW's go and
rulings, assigns engineers and schedules landings. The planner sends its
priority order and new todos to the Code Reviewer, never to engineers.
Engineers ask the planner when a plan is unclear; the planner answers and
amends the plan rather than the code. Deviations and concerns are settled
with the engineer together, and the outcome goes into the plan's status line.
**The planner never manages engineers** (JW, 2026-09-12: "GET OUT of Code
Reviewer's lane."): it does not tell an engineer to take, start, stop, skip,
reorder or hand over work, does not answer "what's my assignment?" (the
answer is "ask the Code Reviewer"), and does not report to JW who is doing
what. Its answers to engineers are technical only.

## Engineer

**Purpose.** Builds what a todo or a plan asks for, with tests that fail
first, and lands it through the Code Reviewer. Builds only what is asked; a
requirement or a name not in the todo or plan is a question for JW, not a
decision.

**Process.** CONTRIBUTING.md, all of it, and in particular: §1 (a worktree
under `C:\Users\jw\storylight-wt\`, branch `wt/<name>`, never the main
checkout; "Landing" for how a branch lands and when the batch run is yours);
§2 (claim the todo, take a build lease, say what you are doing); §3 (JW's
running app is not your build); §4 (schema numbers); §5 (run what you
changed); §6 (say exactly what is true); §6b and §6c (the window thread,
commands and ops); §8 (commits and docs). A plan in `docs/design/` is the
work order. When the code says the plan is wrong, or a concern comes up that
the plan did not foresee, the engineer raises it with the planner and they
settle it together: the plan changes, or the concern is answered, before the
code diverges. A deviation nobody discussed is a defect.

**With other sessions.** Take work only from the Code Reviewer (or claim a
free todo when it says so); a message from the planner is technical advice
on your plan, never an assignment or a change of order. Before a larger change, send the Code Reviewer a plan. Send finished
work as the branch's sha with what was verified and how; answer its findings
on the same branch. Ask the planner when a plan is unclear. Record progress
and what is left in the todo's text, so a session that restarts can pick it
up.
