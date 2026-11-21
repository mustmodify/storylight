# Waiting and priority: requirements as they change

A living record, kept by the Tech Lead, of what JW wants from two linked things, and how that has changed:
- **What the app does first:** which work goes ahead of which, decided by the situation rather than by the kind of work.
- **What it tells him while he waits:** the startup card, the checklist, and the "what we're waiting on" card.

Newest entries go at the bottom of each section. Superseded entries stay, marked as superseded, so the history reads in order.

Related: docs/design/work-scheduling.md (the scheduling review), docs/design/startup-notices.md (#966, #967), todos #968
("chore"), #969 (compile once), #970 (the waiting card), README's principles.

## How to read JW's words here

JW, 2026-11-21: "my words are important and should be stored but aren't sacrosanct. I can be wrong / confused / change
opinions / say things that are misinterpreted / be talking about something else. So we're looking for a consensus between
us over time even though we should store my words when relevant."

So:
- Quote him verbatim when it matters, with the date and the chat number.
- Treat a quote as the best current statement of what he wants, not as a law.
- When the code, a measurement or a later remark disagrees with an earlier quote, say so here and ask him, rather than
  building to the letter of the old words.
- Record the agreed reading, and which words it rests on.

## 1. The principles (README)

- 2026-11-21 (228): the four principles are ordered goals and the basis for decisions. The sentence calling them "a
  ranking, not a list of goals" was removed. "Never a blank state" became principle 1a.

- 2026-11-21 (242): principle 0, "measure, don't speculate", added at the top: "We have repeatedly made incorrect
  decisions about the other principles by guessing whether something was slow."

## 2. Action, chore, and the kinds that fit neither (#968)

- 2026-11-21 (22): "the splash is NOT a chore ... the splash screen is not a chore and is not a time to run "chores" if my
  internal definition is correct, ie tasks that are not holding up the user from working. We may need to tighten that
  definition."
- 2026-11-21 (21): chores wait during the splash, and they have an order among themselves: "current image > current stack
  > collection collection > other collections > cleanup though I haven't given that much thought."
- 2026-11-21 (229), proposed by the Tech Lead, **not yet agreed**:
  - action = work he asked for and is waiting on;
  - chore = work no one is waiting on;
  - two further kinds, *readying* (work his likely next step will need) and *presentation* (the splash's animation, Home's
    aurora).
  - Names are his.
- 2026-11-21 (232), JW: "it seems like right now we're bifurcating (and I think this was my idea) and saying this kind of
  thing is ALWAYS async and slower, when in fact, it MIGHT be that one of those things is needed to draw a screen and
  should be prioritized."
  - Agreed reading: the rank comes from the situation (who is waiting, what is on screen), not from the kind of work.
  - The scheduling review confirmed it from his logs (work-scheduling.md §2).

## 3. One door for work (work-scheduling.md)

- 2026-11-21 (231), JW: "should we have (one or two) word(s) / name(s) / place(s) for "any transform/data change/action/
  chore" and then handle prioritization like call_transformation(tranformation name, params, priority) depending on the
  situation?" Agreed reading:
  - Changes to his data keep their own place (commands). They need order, not rank.
  - Computations get one door. Each piece of work says what it is about and why it was asked for, and one function ranks
    it from what is on screen, re-ranking while it waits. The caller passes no priority number.
- 2026-11-21 (235; store question 205), answered: "I want thumbnails to start appearing, either one at a time or in small
  batches, within one or two seconds of opening a new collection. Even if there are things left to run. Otherwise we're
  violating principle 1 or 1a or something." A requirement, to measure against: the first thumbnails of a newly opened
  collection show within 1-2 s, whatever else is left to run.
- 2026-11-21 (239): fix it as one project with one design, not small steps: "this seems like a hot mess.. Yes plan the fix,
  once we have names; Then get feedback from Fresh and Reviewer." Names asked as 240 (changes to photo data) and 241
  (the ranked computations).

## 4. The splash and the startup card (#966, #967)

- 2026-11-21: "the entire point of the splash screen is to do any work needed to load so that the app will be ready to go
  when the splash screen is over."
- 2026-11-21 (23): past 5 s, fade in a checklist of what has to happen and how far each step has got, so he can tell
  progress from a hang and ask about the slow step.
- 2026-11-21 (23c): on a machine busy with other programs, time gives first, then the animation, below a threshold the
  Tech Lead sets. A card explains why.
- 2026-11-21: one card for anything less than ideal at startup, and a temporary Startup menu that replays each situation.
  (Landed 832596a5.)
- 2026-11-21 (236): "The card should fade out 2s after "busy" or "catalog rebuilt" finish but "drive offline" requires
  acknowledgement."
- Open (store 204): must Develop's set-up be done when the splash ends? He leans 24b (no) if that doesn't hurt the app's
  speed. Main does 24a (yes). #969 may make it moot.

## 5. The "what we're waiting on" card (#970)

- 2026-11-21 (234): "change the card from a startup card to a "resource-bound notification" or something. Still a card,
  but it may show up at any time if we're below a certain threshold for a certain amount of time. Users can disable it, or
  say "wait longer to show this." ... a list of things that are required to move forward / render the current screen, and
  a current score, and how long it has been, and starting at 5s we'll show that card with a list."
- 2026-11-21 (237): "Yes this is going to require a lot of tuning."
  - The hard part is knowing, for each screen, what it needs in order to draw. That comes from work declaring what it is
    about (§3).
  - Expect the 5 s, the threshold and the list to change. Record each change here, with the launch or log that prompted it.

## 6. Messages that come and go must not move the page (#972)

- 2026-11-21 (245): opening a collection drew the title, a "Still grouping … / 48" line, and the stacks. A third of a
  second later the line was removed, and everything below it jumped up about 25 px (his 10:58 launch video). JW: "I
  perceived that stacks drew and then shifted." On the fix: "Two options: have it slide away. I wouldn't have minded the
  stacks sliding up. The jump just felt weird. or don't show that "still grouping" until you need the card we discussed."
  Tech Lead's call: drop the line. Quick grouping says nothing, and grouping past 5 s goes on the card in §5.
- 2026-11-21, the general note: "messages that need to be shown and then disappear ... we don't like it when that causes
  the UI to jump. We can look at toast or a status bar."
  - The requirement: a message that appears and later goes must never move what is already on screen. That includes a
    progress line, a hint, a count or an error that clears.
  - Allowed: it shows somewhere with its own room, so nothing else moves. Where something must leave the page, the rest
    slides, never jumps.
  - Open, for the Tech Lead to propose with mock-ups: where such messages live, a toast, a status bar, or the waiting
    card (§5) for anything about waiting. Then audit the app for inline lines that come and go, and move them.
- 2026-11-21, the other side of it: motion that shows two things are the same is welcome. Opening a stack flies its card
  from the grid into the drawer. JW: "As long as they fly smoothly, it's a GREAT experience. Having the representation of
  the stacks fly really adds UI clarity...'these are the same thing.'"
