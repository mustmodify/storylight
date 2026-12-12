# Settings pass: the rules, and every tab against them

Tech Lead, 2026-12-05, from JW's requests of the same day ("Please go through settings and apply the rules we
discussed. Like, "no crazy textareas" and "short inputs should be inline" and "indent related settings without a new
checkbox"."). Read against `ui/index.html` on main 54df6fa8. Todos: #1061 (layout, text, every tab), #1063 (drag
handles), #1064 (Images & Analysis), #1065 (dark inputs), #1062 (one home per setting).

## The rules

1. **No free-format text areas.** A setting with structure gets controls for that structure: a table, chips, a
   picker. A text box is only ever one line of plain text (a name, a folder).
2. **Short inputs sit inline with their words.** A number with a unit reads as one line: "Show it after [ 5 ]
   seconds", "[ 2 ] Concurrent builds". A short select does the same: "Where the palette sits [ Top ▾ ]". The box is
   sized for its longest value, not the page's width.
3. **Related settings are indented under what they belong to, without adding a checkbox.** A setting that only
   matters when a checkbox is on sits under it, its left edge on the checkbox's label text. One class
   (`.sub-setting`) and `data-under="<parent id>"` carry the relation, and a ui-smoke check pins the indent. A group
   that has no checkbox (Photo borders, Demosaic) gets a small heading, not an invented checkbox.
4. **Nothing is faded, and the text is bigger.** Labels, help lines (`small`, `.dest`, `.hint`) and inputs use the
   normal text colour at full opacity. Font sizes in the Settings view are about 30% larger, set by one variable.
5. **Inputs are dark in the dark theme** (#1065).
6. **A reorderable list uses drag handles** (#1063), with Alt+↑/↓ from the keyboard.
7. **One home per setting** (#1062).
8. **A label states the setting; it is not a question.** The help line under it says what it does, in one or two
   sentences.

## Every tab

| Tab | What changes | Rule |
|---|---|---|
| Import | "Subfolder pattern — tokens: {name} {yyyy} {mm} {dd} {date}": keep the one-line box and its live preview, but the tokens become small buttons under it that insert themselves at the cursor; the label becomes "Subfolder pattern" | 1 |
| Import | "Start a new event after a gap of [ 1 hour ▾ ]" on one line. The number box shows only for "Custom…", indented under the select on one line, in minutes ("[ 90 ] minutes"; stored in seconds as now) | 2, 3 |
| Import | The verify checkbox: "Read every file back after import and check it" (was a question), with today's help line | 8 |
| Organize | Privacy: "Unlock for [ 15 ] minutes" belongs to Allow Locked: indented under it, inline, and hidden while Allow Locked is hidden | 2, 3 |
| Organize | Collection statuses: drag handles | 6 |
| Organize | "Words for photos" (the `word \| cut \| phrase` text area) goes; its replacement is Images & Analysis | 1 |
| Culling | Photo borders: a small heading, then four lines "Flagged photo [ 2 ] px", "Selected photo [ 3 ] px", "Active photo [ 3 ] px", "Selection wash [ 20 ] %", each with its help line under it | 2, 3 |
| Culling | "Culling shortcuts" help: "The same shortcuts are under Keyboard." | 8 |
| Develop | "Store data to train Auto": the count and "Delete stored runs" go under it with the shared indent (today a hand-set 24 px margin) | 3 |
| Develop | Technical card order: drag handles | 6 |
| Image quality | "Demosaic" and "Trained denoise" become small headings; the three RCD checkboxes sit under Demosaic's heading | 3 |
| Keyboard | "Where the palette sits [ Top ▾ ]" on one line | 2 |
| Integrations | "Apply lens corrections to new photos" belongs to the Lensfun folder: indented under it | 3 |
| Integrations | The lensfun URL is a link that opens in the browser, next to "Copy link" | 8 |
| Advanced | Show a "Waiting Reason" Card, with "Show it after [ 5 ] seconds" under it; Developer mode, with the Claude Code note, Repo folder, Worktree folder, "[ 2 ] Concurrent builds" and the "Dev data is kept…" line under it (JW's own list, #1061) | 2, 3 |
| Images & Analysis (new) | "Auto-tag images", the model line under it, and the table of words (#1064) | 1, 3 |
| Every tab | Rules 4 and 5 | 4, 5 |

Anything a dev finds that this table misses, they list in the sha with the rule it breaks; anything unclear (does
this belong to that checkbox?) they ask about rather than guess.
