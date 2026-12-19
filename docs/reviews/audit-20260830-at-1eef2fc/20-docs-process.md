## Process docs: CONTRIBUTING, STYLE, guides, TODO pointer, reviews queue (PRC)

The process docs are detailed, and most of their rules match the code, but several have drifted from how work actually runs. The todo pointer in TODO.md gives a wrong condition for the one-time import (PRC-1). It also calls the old file frozen while sessions still edit it, because the dev store does not exist yet (PRC-9). The photo-album guide and skill never warn that render_frames ignores the user's Develop edits (PRC-2), and they describe min_score as a sharpness-only gate (PRC-11). CONTRIBUTING runs two cargo queues, the build lease and the board slot, with no precedence rule between them (PRC-5). Fix PRC-1 and PRC-2 first, then PRC-9 and PRC-5.

### HIGH

**PRC-1 · Todo import is compiled in and runs once: an exe built from an older commit imports a stale list, and later edits are dropped without warning** — unclear-instruction · CONFIRMED · found by D02
- **Where:** `TODO.md:30` (also `docs/old/TODO-2026-08-29.md:3-8`, `CONTRIBUTING.md:122-125`)
- **What:** TODO.md says that until the store exists, "an edit there is imported". In fact the file is compiled into the exe with include_str!, and the import runs exactly once, guarded only by a `todo_md_imported` meta row. Every worktree's exe shares one store. So whichever exe makes the first dev_ call imports its own compiled-in copy, and from then on the file is ignored, with no error.
- **Evidence:** `devtools.rs:274` `const TODO_MD: &str = include_str!("../../../docs/old/TODO-2026-08-29.md")`. `devtools.rs:286-292` imports once, guarded by the meta row, which is written at `:439`. `resolve()` (`:138-149`) puts the db in `--git-common-dir`. The store does not exist yet. The main checkout's `target/debug/storylight.exe` was built 2026-08-30 13:30, which is after 6e4902a and 0c76547 but before 1eef2fc (15:44). That exe meets TODO.md's "2026-08-29 or later" condition, yet it would drop #187-#191 and the #178/#181 edits. The commit messages of 6e4902a and 1eef2fc state the rebuild condition; the docs do not.
- **Fix (recommendation):** In TODO.md and the header of the old file, say that the store must first be created by an exe built from main at or after the last edit to `docs/old/TODO-2026-08-29.md`. AI recommendation for JW: have the import store a hash of the text it imported, and have `dev_list_todo` warn when the compiled-in file differs.
- **Verifier:** Both sides checked. The doc's condition is wrong, not just unclear: the stale exe already on disk satisfies it. The stale-branch case is hypothetical today, but the stale-main-exe case is not.

**PRC-2 · Album guide and skill never say render_frames ignores the user's Develop edits** — missing · CONFIRMED · found by D03
- **Where:** `docs/guides/creating-html-photo-albums-hosted-on-github.md:38` (also `skills/storylight-photo-album/SKILL.md:15-20, 42-52`; `docs/building-mcp-tools.md:95`)
- **What:** Both docs call Storylight "the image pipeline" and send every album photo through render_frames. render_frames writes the camera's embedded preview, with a raw-decode fallback, and applies none of the Develop edits (exposure, white balance, crop, noise reduction). The guide (lines 38-39) and building-mcp-tools.md do name the embedded preview, but the skill does not. None of the three draws the conclusion that the user's edits are ignored, so an edited set goes public unedited with no warning.
- **Evidence:** `app/src-tauri/src/mcp.rs:1062-1067, 1123` calls `storylight_ingest::thumbnail_jpeg`. `crates/ingest/src/lib.rs:335-346, 440-451` has no develop_edits lookup. `docs/app.md:546-547` says there is "no export".
- **Fix (recommendation):** In the guide's section 1 and the skill's Render step, say plainly that render_frames exports the camera's own rendition and does not apply Develop edits or crops. Tell the assistant to ask whether the picks were edited. Record edited export as an open todo and point to it from both docs.
- **Verifier:** Core claim confirmed in code. The summary's "never say embedded preview" part was overstated and has been cut; HIGH stands.

### MED

**PRC-3 · Queue rule not followed: entries JW already ruled on (and that are built) remain in the review queue** — stale-status · CONFIRMED · found by D04, D05, D06
- **Where:** `docs/DECISIONS-TO-REVIEW.md:435` (also `:14`, `:532`, `:563`, `:615`, `:662`, `:807`, `:863`; `docs/SPEC.md:280`)
- **What:** The header says to delete or move an entry once JW has reviewed it ("This is a queue, not a log"). Yet many decided and built entries remain. The few open items (#174, #175, the face-sharpness thresholds) are buried in about 300 lines of settled material.
- **Evidence:** The rule is at `:7-10`. Decided entries remain: `:435` "DECIDED by JW", `:532` "JW ruled ... adopted", `:563` "JW's ruling", `:662`/`:863` "JW's rulings ... built". The dapple question at `:615-616` is answered at `:647-648` (#183). The file is 925 lines, and the open items sit at `:652-654`.
- **Fix (recommendation):** Move the lasting facts (thresholds, model choices, cost numbers) into docs/app.md, the rubric doc comments or MODELS.md. Delete the settled entries, and leave only open questions with their todo numbers. JW decides whether the queue rule still stands.
- **Verifier:** Both sides checked.

**PRC-4 · The worktree command, run in Git Bash as its ```bash fence suggests, loses its backslashes and puts the worktree inside the current checkout** — unclear-instruction · CONFIRMED · found by D01
- **Where:** `CONTRIBUTING.md:24` (also the `devtools.rs:730` refusal text, which is fine in PowerShell)
- **What:** `git worktree add %USERPROFILE%\storylight-wt\<name> -b wt/<name> main` sits in a ```bash block. In Git Bash the unquoted backslashes are escape characters, so the path becomes the drive-relative `<drive>:Users<name>storylight-wt<name>`. That lands the worktree inside the current checkout, which is exactly what §1 is meant to prevent, and dev_create_claim then refuses it.
- **Evidence:** In this environment, `echo git worktree add %USERPROFILE%\storylight-wt\foo ...` printed the path with every backslash eaten (`<drive>:Users<name>storylight-wtfoo`).
- **Fix (recommendation):** Use forward slashes (`~/storylight-wt/<name>`), which work in both shells, or quote the path and label the block powershell.
- **Verifier:** Reproduced with echo in Git Bash.

**PRC-5 · Two cargo queues (build lease and board slot) with no rule for which wins, and the lease allows up to 3 builds where the board allows 1** — contradiction · CONFIRMED · found by D01
- **Where:** `CONTRIBUTING.md:105` (also `:59-61`, `:117-120`, `:166-193`; `docs/guides/adversarial-reviewer.md:117-121`; `devtools.rs:32`)
- **What:** The lease "replaces the cargo slot", but dev-tool sessions must also post on and read the board. Nothing says what to do when the two disagree. The lease setting allows up to 3 concurrent builds, while the board rule and the reviewer guide say one at a time, because more freezes the PC.
- **Evidence:** `devtools.rs:1091-1129` promotes FIFO within the store and knows nothing of the board. `devtools.rs:32` has MAX_BUILDS_CAP=3. CONTRIBUTING:106-107 says "default 1, at most 3"; :61 and :166 say one build at a time.
- **Fix (recommendation):** State one precedence rule, for example: build only when the lease says holding AND no earlier board QUEUED is outstanding. Say that max_builds above 1 breaks the one-at-a-time rule, or record JW's decision on when 2-3 is allowed (AI recommendation: keep it at 1 while JW is at the machine).
- **Verifier:** The default is 1, so the build-count conflict only bites if someone raises the setting. The precedence gap is real.

**PRC-6 · With dev mode on, unclear which board posts still apply (MERGING/MERGED, hot-file claims, relay kills)** — unclear-instruction · CONFIRMED · found by D01
- **Where:** `CONTRIBUTING.md:127` (also `:150-157`, `:228`; `README.md:360`)
- **What:** §2 makes chat.txt the fallback only "without dev mode". But MERGING/MERGED, hot-file claims and relay-kill posts have no dev-tool equivalent, since claims are per todo, not per file. README says chat.txt is for merges and hot files whatever the mode. A dev-mode session could read §2 as permission to skip those posts.
- **Evidence:** `devtools.rs:1365-1380` has no merge or file-claim tool, and dev_add_status is free text with no rule tying it to merges.
- **Fix (recommendation):** State which posts every session makes on chat.txt whatever the mode (MERGING/MERGED, hot-file claims, the cargo slot mirror), and that only todos, claims and schema numbers move to the dev tools.
- **Verifier:** The ambiguity is real but moderate, since :130-134 still mentions MERGING/MERGED.

**PRC-7 · The -j 2 limit relies on memory; build.ps1 and the README/app.md build commands run at full parallelism** — reconsider-decision · CONFIRMED · found by D01
- **Where:** `CONTRIBUTING.md:59` (also `scripts/build.ps1:49`; `.cargo/config.toml:11-12`; `README.md:416, 432`; `docs/app.md:8`)
- **What:** §1 relies on sessions remembering `-j 2`. Yet the repo's own build script and the "how to run" commands use cargo's default (all cores), and build.ps1 neither takes a lease nor posts the slot. The reasoning that put sccache in config.toml ("so no session forgets it") applies here too.
- **Evidence:** `build.ps1:49` reads `if ($CargoArgs) { cargo build @CargoArgs } else { cargo build }`. config.toml sets only rustc-wrapper.
- **Fix (recommendation):** For JW to decide. AI recommendation: add `jobs = 2` under [build] in .cargo/config.toml. It would apply to every checkout, including JW's own terminal builds; reverse it by removing the line or passing -j. At minimum, default build.ps1 to -j 2, fix the README and app.md commands, and note that build.ps1 still needs the lease or slot.
- **Verifier:** Confirmed in build.ps1, config.toml, README and app.md.

**PRC-8 · Nothing says who rebuilds the main checkout's exe, or how; build.ps1 run there would close JW's app and every session's relay** — missing · CONFIRMED · found by D01
- **Where:** `CONTRIBUTING.md:69` (also `:54-55`, `:214`, `:224-228`; `scripts/build.ps1:33-46`; `docs/guides/adversarial-reviewer.md:61-62`)
- **What:** JW runs main's exe, and landing happens in the main checkout, but no rule says who rebuilds main after landing. CONTRIBUTING recommends build.ps1. Run in the main checkout, it closes JW's app (gracefully, but without asking) and Stop-Process's every relay built there, which is every open session's relay. §3 says to ask before killing the app and to post before killing relays.
- **Evidence:** `build.ps1:33-46` stops every storylight and storylight-mcp process under this checkout's target\. JW's config runs relays from the main checkout's target\debug.
- **Fix (recommendation):** Add a rule that builders never build in the main checkout and that JW (or a session JW asks) rebuilds main, or require asking JW and posting first. Cross-reference the reviewer's "hold the main rebuild until a migration is reviewed" rule.
- **Verifier:** Confirmed. The close waits 15 s and is graceful, but nobody is asked.

**PRC-9 · TODO.md and CONTRIBUTING say the todo list lives in the dev store, but the store doesn't exist yet and sessions are still editing the 'frozen' file** — contradiction · CONFIRMED · found by D02
- **Where:** `TODO.md:3` (also `TODO.md:38`; `CONTRIBUTING.md:143`, `:208-210`; `docs/old/TODO-2026-08-29.md:1`)
- **What:** TODO.md opens by saying the list lives in the dev store and calls the old file "frozen; the app imported it", while lines 30-34 say the old file is still the list until the store exists. There is no store, and three commits on 08-30/10-08 edited the old file. CONTRIBUTING sends found work to dev_add_todo and says "The todo list is no longer a file, so it no longer collides", with no fallback.
- **Evidence:** There is no storylight-dev.sqlite in `~/storylight/.git`. `git log -- docs/old/TODO-2026-08-29.md` shows 1eef2fc, 0c76547 and 6e4902a.
- **Fix (recommendation):** Put the current state first: "Today (no dev store yet): edit docs/old/TODO-2026-08-29.md; once dev_list_todo answers, use the tools." Drop "frozen; the app imported it" until it is true. Give CONTRIBUTING's dev_add_todo row the same fallback, and qualify the "no longer collides" line.
- **Verifier:** Confirmed. TODO.md:30-34 does name the fallback, so a session that reads the whole file finds it. CONTRIBUTING and the "frozen" labels point the other way. Related to PRC-1.

**PRC-10 · Z-index 'pick the tier and use its number' rule causes layering inversions while existing overlays stay on the old values** — unclear-instruction · CONFIRMED · found by D02
- **Where:** `STYLE.md:48`
- **What:** STYLE.md gives a target tier scale and tells builders to use the tier numbers, but no existing overlay has been moved to it since 2026-08-22, and no todo exists to do so. A new element placed by the rule would invert against the old values. Sticky chrome at 100 would sit above the pile drawer (40) and #gmerge-bar (50). A transient drag element at 500 would sit under the tasks panel (600) and .ctx-menu (1000). A modal at 600 would tie with the tasks panel.
- **Evidence:** `ui/index.html:938` .tasks-panel 600; `:992` .stack-loupe 40; `:836` .ctx-menu 1000; `:739/:826` ghosts 999; `:832` .rubber-band 950; `:908` .fly-ghost 900; `ui/library.js:3085` #gmerge-bar 50. The scale dates from a4fa1c0, and no migration todo exists.
- **Fix (recommendation):** AI recommendation: move the roughly ten existing values onto the scale in one CSS change. Until then, tell builders to place new overlays relative to the current values, and add a migration todo.
- **Verifier:** Confirmed. A mitigation: STYLE.md's table lists the "now" values and says they are ad hoc.

**PRC-11 · min_score is described as a sharpness gate, but acceptability now also counts blown highlights and subject light** — stale-status · CONFIRMED · found by D03
- **Where:** `docs/guides/creating-html-photo-albums-hosted-on-github.md:42` (also `skills/storylight-photo-album/SKILL.md:42-52`; the guide checklist at line 145)
- **What:** The guide and the skill describe min_score only as a sharpness gate, with low texture as the only failure mode. Since a002671 (2026-08-29), acceptability is the minimum over soft, blown and the subject/face light issues. The guide's own example is a concert shoot, where stage lights can push good frames into "blown" and the face-light issues, so the guide's one diagnosis points the wrong way.
- **Evidence:** `crates/library/src/lib.rs:1369-1415` (issues_of); `mcp.rs:1088-1090`. The tools.json render_frames description says "sharpness and blown highlights". `docs/REVIEWS-WANTED.md:32-33` holds an open MED-HIGH finding that blown area on the embedded JPEG scores recoverable highlights as unusable. The guide was last changed in ce370f4 (2026-08-23).
- **Fix (recommendation):** Rewrite guide section 1 and skill step 5: min_score gates on acceptability, the weakest of soft, blown and subject light. Read the printed held-back reasons, and skip the gate when a measure misreads the shoot (low texture as soft, stage lights or recoverable highlights as blown).
- **Verifier:** Confirmed in code, tools.json and REVIEWS-WANTED.

### LOW

**PRC-12 · When the app is down there is no way to add a todo or claim a schema number, and the doc doesn't say what to do** — missing · CONFIRMED · found by D01
- **Where:** `CONTRIBUTING.md:143` (also `:127-128`, `:145`, `:249-250`; `TODO.md:33-37`)
- **What:** The persistence table routes todos and schema numbers only to dev tools, and those are served by JW's running app. When the app is down the relay exits, so a session has nowhere durable to record found work. The only fallback named is chat.txt, which §2 calls non-durable.
- **Evidence:** `mcp-proxy/src/main.rs:239-244` ("Storylight is not running", exit 3); `devtools.rs:1352-1360`.
- **Fix (recommendation):** Add a down-app rule, for example: write the todo into docs/DECISIONS-TO-REVIEW.md or a named pending file and add it when the app is back, and wait for JW before writing a migration. Or say that the session waits.
- **Verifier:** Downgraded to LOW: a session waits or improvises, and nothing is lost.

**PRC-13 · §6a describes problems that were fixed in #165 in the present tense** — history-narration · CONFIRMED · found by D01
- **Where:** `CONTRIBUTING.md:305` (also `:312`)
- **What:** The section lists the triple or quadruple decode, the double sidecar parse, the heaviest pass starting first and the overwritten EXIF capture dates as findings. It never says they were fixed, and its #165 pointer leads to a done item.
- **Evidence:** 5f1558f, 7a87751, 5ef8555, 6742338; `docs/old/TODO-2026-08-29.md:918` strikes through #165.
- **Fix (recommendation):** Keep the rule with a one-line reason that cites 5f1558f, drop the bug list, and point at analysis::measure as the single decode.
- **Verifier:** The text is framed as a dated past trace, so it is mildly misleading rather than strictly present tense; LOW.

**PRC-14 · Reviewer guide: 'storylight-mcp.exe call dev_* works only if that exe was built after dev mode landed' is wrong** — inaccurate · CONFIRMED · found by D01
- **Where:** `docs/guides/adversarial-reviewer.md:107` (also `CONTRIBUTING.md:122-124`; `TODO.md:24-31`)
- **What:** The relay's `call` mode forwards any tool name to the app. What matters is the running app's build and its dev-mode setting, not the relay exe's age.
- **Evidence:** The `call` mode has existed since 3a62c4e (2026-08-23, `mcp-proxy main.rs:219-245`). The dev tools were added to the app in b83e540 (2026-08-29).
- **Fix (recommendation):** Reword: "works only when JW's running app was built after 2026-08-29 with Developer mode on; otherwise use chat.txt."
- **Verifier:** Only the reviewer guide needs fixing; CONTRIBUTING and TODO.md are not wrong on this point.

**PRC-15 · The finishing procedure leaves out steps listed elsewhere (claim done after landing, REVIEWS-WANTED entry, MERGING/MERGED, schema landed)** — missing · CONFIRMED · found by D01
- **Where:** `CONTRIBUTING.md:69` (also `:142`, `:152-154`, `:208-210`, `:248-249`, `:452-453`)
- **What:** §1's finish step covers only merge, build, test, landing and the diff check. The other landing steps are spread over four sections. Nothing says to mark the claim done only after the work is on main.
- **Evidence:** `devtools.rs:817-846` accepts done at any time and never checks that the branch is merged.
- **Fix (recommendation):** Make the finish step an ordered checklist: merge main, build/test, post MERGING, land, post MERGED with the sha, dev_update_claim done, dev_update_schema_claim landed (if any), add the REVIEWS-WANTED entry, remove the worktree and branch.
- **Verifier:** The gap is real but small, since each step is documented somewhere.

**PRC-16 · Worktrees left under .claude/worktrees/ can't be claimed, and one is still live** — missing · CONFIRMED · found by D01
- **Where:** `CONTRIBUTING.md:31`
- **What:** The doc says old worktrees "stay where they are until they land", but the claim tool refuses any path outside the worktree root. One such worktree holds unmerged work.
- **Evidence:** `devtools.rs:732-737`. `git worktree list` shows `.claude/worktrees/focusmap` at 2195972 [wt/focusmap], which is not merged into main.
- **Fix (recommendation):** Say what to do: `git worktree move` it under storylight-wt before claiming, or land it unclaimed and record that.
- **Verifier:** Confirmed with merge-base --is-ancestor.

**PRC-17 · §7 sends permission blocks to chat.txt, which §2 says is not durable** — contradiction · CONFIRMED · found by D01
- **Where:** `CONTRIBUTING.md:433` (also `:131-137`)
- **What:** "report it on chat.txt or to JW" contradicts §2's rule that anything that must outlast the board goes in the repo first. The cited failure, a deletion that sat undone, is exactly a lost notice.
- **Evidence:** CONTRIBUTING.md:131-132: "assume it will not persist ... it can be cleared or deleted at any time".
- **Fix (recommendation):** Route it to a todo (dev_add_todo) or docs/DECISIONS-TO-REVIEW.md, and also tell JW.
- **Verifier:** The "or to JW" alternative softens it; a todo is the durable route.

**PRC-18 · Build-board timestamp rule lives only in the reviewer guide, and its command is bash-only** — missing · CONFIRMED · found by D01
- **Where:** `CONTRIBUTING.md:153` (also `docs/guides/adversarial-reviewer.md:99-100`; `CONTRIBUTING.md:159-160`, `:169`)
- **What:** CONTRIBUTING's board formats ask for a `<time>` but give no warning about invented times. Only the reviewer guide warns about them, and its `$(date +%H:%M)` fails in PowerShell.
- **Evidence:** adversarial-reviewer.md:99-100.
- **Fix (recommendation):** Move the rule into CONTRIBUTING §2 with both forms: `$(date +%H:%M)` for Bash, `Get-Date -Format HH:mm` for PowerShell.
- **Verifier:** Minor, since sessions also have Bash.

**PRC-19 · §6b names `bus_await` as a current waiting mechanism; it was removed** — stale-status · CONFIRMED · found by D01
- **Where:** `CONTRIBUTING.md:370`
- **What:** The last-resort list includes `bus_await`, which no longer exists, and ui-smoke asserts that nothing calls it.
- **Evidence:** Removed in 9078f98 (2026-08-29, #169). `tools/ui-smoke/checks.js:1084`.
- **Fix (recommendation):** Drop `bus_await` from the list. Bus::call and PendingReply::wait (`crates/bus/src/lib.rs:212, 501`) remain.
- **Verifier:** Confirmed: no definition exists, only the smoke check.

**PRC-20 · STYLE.md describes the dropdown and context-menu dismissal patterns wrongly** — inaccurate · CONFIRMED · found by D02
- **Where:** `STYLE.md:88`
- **What:** STYLE.md describes one pattern for each case, but the code differs. The health dropdown closes on a document click plus Esc. The tasks panel closes on a window pointerdown, with no Esc. .ctx-menu closes on a window pointerdown with a contains() check, plus Esc. Capture phase plus stopPropagation is used only by the decode badge, to keep parent handlers from firing.
- **Evidence:** `ui/main.js:334-342`, `:1326-1333`; `ui/library.js:2609-2615`, `:80-96`.
- **Fix (recommendation):** Describe one pattern to copy (window pointerdown with contains() plus Escape), bring the health dropdown in line with it, and correct the explanation of capture phase.
- **Verifier:** Confirmed against all four handlers.

**PRC-21 · STYLE's Modals section omits the settings dialog's viewport suspend and the askUser rule for confirmations** — missing · CONFIRMED · found by D02
- **Where:** `STYLE.md:70`
- **What:** Only Tasks and the health dropdown are named as overlays that suspend the viewport. The settings dialog suspends it too, because the top layer does not beat the native viewport, which contradicts line 44's "top layer already wins". There is also no guidance that confirmations must use askUser, and window.confirm is stubbed to always answer no.
- **Evidence:** `ui/main.js:1066-1072`, `:5-24`; the reviewer guide's "`confirm()` always said yes".
- **Fix (recommendation):** Add settings to the list of overlays, say that a <dialog> over Develop needs the suspend too, and add "Confirmations: askUser(), never confirm()."
- **Verifier:** Confirmed.

**PRC-22 · STYLE's local z-index table and stated range are incomplete** — inaccurate · CONFIRMED · found by D02
- **Where:** `STYLE.md:17`
- **What:** Local badges are missing from the table, and the import view's #merge-bar is fixed-position with no z-index and absent from the global table. The table also gives .decode-warn as 20, but the CSS sets 30.
- **Evidence:** `ui/index.html:565` (.home-pile .cnt 20), `:766` (.stack-flags 20), `:754` (markers 30), `:188` (.an-boxes 3), `:1130` (.decode-warn 30); `ui/library.js:368` (inline z on pile sheets); `ui/main.js:850-853` (#merge-bar).
- **Fix (recommendation):** Add the missing rows (or say the table lists examples only), fix .decode-warn, and add #merge-bar to the drawers/bars tier.
- **Verifier:** Confirmed, including the extra .decode-warn discrepancy.

**PRC-23 · Incident doc still calls the three 'wipe suspect' findings current code weaknesses** — stale-status · CONFIRMED · found by D02
- **Where:** `docs/incident-2026-08-08-appdata-and-review.md:62`
- **What:** The doc says, in the present tense, that the re-migration guard, decorative schema versioning and non-transactional commands "are real code weaknesses". All were fixed by 2026-08-09, and a real migration ladder now exists. The doc also uses he/his for JW (lines 19, 47).
- **Evidence:** `CODE-REVIEW-FINDINGS.md:3-6, :55` ("None open"); `crates/catalog/src/schema.rs:30` CURRENT_VERSION = 14.
- **Fix (recommendation):** Put it in the past tense ("were real weaknesses, since fixed") or drop the sentence, and use neutral wording for JW.
- **Verifier:** Confirmed.

**PRC-24 · The 'is-ancestor' check for MERGED claims fails for squash landings, which CONTRIBUTING allows** — inaccurate · CONFIRMED · found by D03
- **Where:** `docs/guides/adversarial-reviewer.md:50`
- **What:** `git merge-base --is-ancestor <branch> main` reports a correct squash landing as unmerged, and after the branch is deleted there is nothing left to test.
- **Evidence:** CONTRIBUTING.md:66-72 allows ff-only or --squash and says to delete the branch afterwards.
- **Fix (recommendation):** For a fast-forward, use is-ancestor with the branch sha the builder posted. For a squash, check that `git diff <branch-sha> main -- <files>` is empty, or find the squash commit by its message. Record the sha before the branch is deleted.
- **Verifier:** The logic holds. LOW because it only causes false alarms, never a hidden missing merge.

**PRC-25 · Reviewer guide polices the cargo slot but never mentions the build lease that replaces it** — stale-status · CONFIRMED · found by D03
- **Where:** `docs/guides/adversarial-reviewer.md:117`
- **What:** "Police the cargo slot" covers only the chat.txt QUEUED protocol. Since 2026-08-29, sessions with the dev tools queue in dev_list_build_lease instead.
- **Evidence:** CONTRIBUTING.md:92, 105-120.
- **Fix (recommendation):** Add: "Check dev_list_build_lease as well as the board; a lease holder may not have posted a QUEUED."
- **Verifier:** Confirmed.

**PRC-26 · Album guide and skill have drifted apart on min_score and on confirming before publishing** — contradiction · CONFIRMED · found by D03
- **Where:** `docs/guides/creating-html-photo-albums-hosted-on-github.md:145` (also `:52-54`, `:111-117`)
- **What:** The guide's checklist requires "`min_score` set", while its section 1 says to skip the gate when a good set grades D/F. The guide's hosting section omits the skill's "confirm before creating a public repo and pushing" step. "On one numbered sheet" ignores get_sheet's paging.
- **Evidence:** guide:42-48 against :145; skill:112-113 against guide:111-117; the tools.json get_sheet description ("At most `count` tiles per sheet").
- **Fix (recommendation):** Checklist: "min_score set, or deliberately skipped after reading the histogram". Add the confirm-before-publish line to section 5, and say "numbered sheets (paged)".
- **Verifier:** All three drifts are real; minor because agents follow the skill.

**PRC-27 · concerns.md has fallen out of the process: no rule routes anything to it, and no entry since 2026-08-22** — unclear-instruction · CONFIRMED · found by D15c
- **Where:** `docs/concerns.md:3`
- **What:** concerns.md calls itself the log for deferred observations, but CONTRIBUTING's "where things go" table has no row for it, and deferred findings now become todos (e.g. #183). Its pass-2 entry duplicates archive #64. A session cannot tell which home to use.
- **Evidence:** `CONTRIBUTING.md:139-146`; `docs/old/TODO-2026-08-29.md:10-11`, `:1357-1359`; the last content commit is 27deea2 (2026-08-22).
- **Fix (recommendation):** Either add a CONTRIBUTING row ("an observation deferred with data -> docs/concerns.md"), or fold the two entries into todos and retire the file.
- **Verifier:** Confirmed that the file is orphaned and the routing is ambiguous.

**PRC-28 · TODO.md's relay example passes JSON with double quotes, which Windows PowerShell 5.1 strips for native exes** — unclear-instruction · PLAUSIBLE · found by D01, D02
- **Where:** `TODO.md:30` (also `TODO.md:26`; `CONTRIBUTING.md:123`, whose `'{}'` survives)
- **What:** Hypothesis: `storylight-mcp.exe call dev_add_todo '{"text":"..."}'` works in Git Bash, but PowerShell 5.1 may deliver `{text:...}`, and the relay would then exit 2.
- **Evidence:** `mcp-proxy/src/main.rs:219-231` rejects non-JSON with exit 2. The PS 5.1 behaviour is known (fixed only in PS 7.3), but it was not tested here.
- **Fix (recommendation):** Say "from Git Bash", or give the PowerShell form with escaped quotes.
- **Verifier:** Not executed.

**PRC-29 · Rule 6's process-tree check for taking over a lapsed slot doesn't work with sccache on** — inaccurate · PLAUSIBLE · found by D01
- **Where:** `CONTRIBUTING.md:180` (also `.cargo/config.toml:12`)
- **What:** Hypothesis: with sccache as the rustc wrapper, rustc is spawned by the long-lived sccache server for both builds and rust-analyzer checks. The parent chain would then end at sccache.exe, which says nothing about whose build it is.
- **Evidence:** config.toml:11-12 sets the wrapper for every checkout. CONTRIBUTING:45 says "One server per user serves every build". This rests on sccache's documented design, untested here.
- **Fix (recommendation):** Base the check on cargo.exe only, and treat any rustc under sccache as "a build may be running".
- **Verifier:** The cargo.exe parent chain still works, so the check can be partly salvaged.

**PRC-30 · sccache cross-worktree misses called 'not known'; sccache's documented path caveat (and possibly MSIX) were not checked** — unsupported-claim · PLAUSIBLE · found by D01
- **Where:** `CONTRIBUTING.md:41` (also `docs/DECISIONS-TO-REVIEW.md:668-676`; `CONTRIBUTING.md:49`)
- **What:** Two untested hypotheses could explain the 0% vs 68% hit rates: sccache's absolute-path requirement for Rust cache hits, and the MSIX %LOCALAPPDATA% redirect changing where the server's cache lives.
- **Evidence:** CONTRIBUTING:41-44; app.md:15-20 lists %LOCALAPPDATA% as redirected.
- **Fix (recommendation):** Add both as labelled hypotheses, and test once with `sccache --show-stats` plus a check of the running server's cache directory.
- **Verifier:** The doc honestly says "not known", so "unsupported claim" overstates it. The MSIX idea fits the 0%/68% difference better. The sccache README was not checked.

**PRC-31 · §4 hard-codes the schema version, omits the landed/released tool, and 'already shipped' depends on the running exe being current** — unclear-instruction · PLAUSIBLE · found by D01
- **Where:** `CONTRIBUTING.md:245`
- **What:** "today CURRENT_VERSION is 14" will go stale, and "Mark it landed" doesn't name dev_update_schema_claim. The "already shipped" refusal compares against the running exe's compiled version. So a number already on main with no landed row (like v14, which predates the store) could be claimed while JW's exe is older than main.
- **Evidence:** `devtools.rs:1233-1235`; `schema.rs:30`; v14 landed in 921155d (08-29), before the store (b83e540, 08-29).
- **Fix (recommendation):** Drop the literal 14, name dev_update_schema_claim, and add "also check crates/catalog/src/schema.rs on main before claiming".
- **Verifier:** The hazard is narrower than claimed, but the hard-coded 14 and the missing tool name are real.

**PRC-32 · The incident's lessons (reviews stay read-only, one agent owns the data, say which AppData you read) aren't in CONTRIBUTING or the reviewer guide** — missing · PLAUSIBLE · found by D02
- **Where:** `docs/incident-2026-08-08-appdata-and-review.md:69`
- **What:** Two of the incident rules appear nowhere a fresh session reads: reviews stay read-only on live data, and during a live incident one agent owns the data. The incident doc's explorer.exe launch advice may also conflict with skills/storylight/SKILL.md:119.
- **Evidence:** A grep finds no "read-only", "owns the data" or "incident" rule in CONTRIBUTING.md or adversarial-reviewer.md. Incident doc:71-74 vs SKILL.md:119.
- **Fix (recommendation):** Add a short "live user data" subsection to CONTRIBUTING, put the read-only rule in the reviewer guide, point the incident doc at both, and align the launch advice ("ask JW to launch it").
- **Verifier:** The two missing rules are confirmed. The AppData rule is largely covered at CONTRIBUTING:229-234. The doc is linked from more places than claimed. The launch conflict is weak.

**PRC-33 · concerns.md pass-2 entry: the CLIP option's cost is now overstated, and the entry doesn't link its todos** — reconsider-decision · PLAUSIBLE · found by D02
- **Where:** `docs/concerns.md:93`
- **What:** The entry defers CLIP as "a real feature, not a tweak". ONNX Runtime with DirectML has since landed in crates/vision, so the runtime part of L-5.9b already exists. The entry doesn't cite #64/#65.
- **Evidence:** `crates/vision/Cargo.toml:6-17`; `docs/old/TODO-2026-08-29.md:374-378`; `docs/SPEC.md:148`.
- **Fix (recommendation):** Add "Tracked: #64, #65" and note that the ONNX/DirectML runtime is in place. AI recommendation for JW to decide: revisit the deferral on its result, not on the amount of work.
- **Verifier:** The live todo store was not checked for current numbers. The deferral is JW's call.

**PRC-34 · The 'preview our own render' revisit has no todo, and the dormant plumbing points at an unrelated todo number** — missing · PLAUSIBLE · found by D02
- **Where:** `docs/concerns.md:47`
- **What:** concerns.md deliberately keeps dormant code: Viewport::load_preview/showing_preview, the vig_grain.w shader bypass, and open_preview, which is registered but has no UI caller. No todo owns the revisit, so a cleanup could remove this code. The open_preview comment cites #128.
- **Evidence:** `app/src-tauri/src/main.rs:490-500, :1677`; `crates/pipeline/src/shaders/display.wgsl:335-338`; `docs/old/TODO-2026-08-29.md:563`.
- **Fix (recommendation):** Add a todo that names the dormant symbols, cite it in concerns.md, and point the main.rs comment at it.
- **Verifier:** "Unrelated #128" is overstated: progressive open was phase 1 of #128, so the citation is historical. The live store was not checked.

**PRC-35 · 'Verify after answering, not before' conflicts with the say-exactly-what-is-true rules** — contradiction · PLAUSIBLE · found by D03
- **Where:** `docs/guides/adversarial-reviewer.md:131`
- **What:** Read literally, the line licenses giving JW an unverified answer without labelling it, which pulls against CONTRIBUTING §6 and the guide's own UNVERIFIED rule.
- **Evidence:** CONTRIBUTING.md:282-294; adversarial-reviewer.md:31.
- **Fix (recommendation):** "Lead with the answer or the limit in one line. If not yet verified, say so in that line ('likely X, checking'), then verify and correct."
- **Verifier:** The same line allows stating "the limit", so this is a tension that wording would fix, not a hard contradiction.

**PRC-36 · Two different instructions for recording review findings** — contradiction · PLAUSIBLE · found by D03
- **Where:** `docs/guides/adversarial-reviewer.md:125` (also `docs/REVIEWS-WANTED.md:10`)
- **What:** The reviewer guide says to record findings with an owner in REVIEWS-WANTED. REVIEWS-WANTED says to delete the line once the findings are recorded as todos or fixed, yet it keeps a "findings being fixed" section, and one entry points to a commit message.
- **Evidence:** `docs/REVIEWS-WANTED.md:10-12` against `:19-24`.
- **Fix (recommendation):** Pick one home, e.g. each finding becomes a todo and the REVIEWS-WANTED line lists the todo numbers and owner until fixed. Make both docs say the same thing.
- **Verifier:** The two can be read as complementary, so this is an ambiguity more than a contradiction.

**PRC-37 · Album size estimate is not measured for render_frames output** — unsupported-claim · PLAUSIBLE · found by D03
- **Where:** `docs/guides/creating-html-photo-albums-hosted-on-github.md:40` (also `skills/storylight-photo-album/SKILL.md:106`)
- **What:** "a 40-50 photo album lands well under 15 MB" and "crisp" come from the first album, which was made with Python + Pillow. render_frames re-encodes at the image crate's default JPEG quality with no sharpening, so its output has not been measured.
- **Evidence:** `app/src-tauri/src/mcp.rs:1126`; `crates/ingest/src/lib.rs:440-451`; guide:29-31.
- **Fix (recommendation):** Label the figure an estimate, or measure one 40-frame render_frames export and quote that number with its date.
- **Verifier:** The actual size is unmeasured and could fall on either side of 15 MB.

### NIT

**PRC-38 · STYLE.md tells bug history inside a current-behaviour rule** — history-narration · CONFIRMED · found by D02
- **Where:** `STYLE.md:84` (also `STYLE.md:60-61`)
- **What:** "The colour-profile picker leaked this way onto every Develop tab until 2026-08-23" is history that belongs in the commit message. The quoted "tasks list ... below the photos" bug is softer, since it reads as a symptom.
- **Evidence:** STYLE.md:84; commit 54e68b8.
- **Fix (recommendation):** Drop the dated sentence, and describe the trap as a symptom ("a dropdown over Develop is clipped by the photo").
- **Verifier:** Style only.

**PRC-39 · Reviewer guide uses an unnamed first-person 'I' and narrates incidents** — history-narration · CONFIRMED · found by D03
- **Where:** `docs/guides/adversarial-reviewer.md:89` (also `:100`)
- **What:** "I got this wrong once" and "I invented plausible times for a while" are first-person stories from an unnamed session. The rules stand without them.
- **Evidence:** adversarial-reviewer.md:89, 100; commit a476469 records the history.
- **Fix (recommendation):** State only the rules: check the mtimes before concluding; use a generated time, never a typed one.
- **Verifier:** Style only.
