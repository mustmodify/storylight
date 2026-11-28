//! Who goes first, and may it run now (docs/design/work-scheduling.md §11.2 and §11.3, #981, slice A1).
//!
//! Two pure functions and no state: no bus, no timers, no I/O. Nothing calls them yet; A2 computes the place in shadow and logs it beside
//! today's lane.
//!
//! [`place`]: a piece of work names its **subject** (the photo, its stack, its collection, at every level it has, or nothing); the
//! screen's report says what JW is looking at and which requests he is visibly waiting on; the assistant's server says which calls
//! are outstanding. From those the work's place in line is worked out, 1 to 7, at whichever level the screen names. Work never says
//! how soon someone needs it, and never that it is on screen: the screen is compared with the subject at every moment.
//!
//! [`gate`]: place, the kind's class per resource (FREE, LIGHT, HEAVY, measured by the cost harness, #980) and each resource's band
//! give run, paced or wait, together with every other gate that exists today (the splash, a nearly full disk, JW's pause of a
//! collection, the fill's hold while Develop is up), so one table answers "may this run now".
//!
//! [`pick`]: the optional tie-break by resource fit, within one place only, with a cap so nothing is passed over for ever.

use crate::Band;
use std::collections::HashSet;

// ------------------------------------------------------------------ places

/// Where work stands in line, best first (the derived order is the serving order). The names in the code are these; the Tasks panel
/// may show others once JW has chosen them (§11.8).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Place {
    /// 1. The photo in front, and any request JW is visibly waiting on, whatever its subject.
    Now = 1,
    /// 2. Subjects that are visible: the open stack, tiles in view, the open collection while it has nothing to show yet.
    OnScreen = 2,
    /// 3. What the likely next step needs (the next photo's decode): bounded.
    Next = 3,
    /// 4. An outstanding assistant call, wherever its subject is.
    AssistantCall = 4,
    /// 5. The rest of the open collection.
    ThisCollection = 5,
    /// 6. Other collections, import follow-ups.
    Elsewhere = 6,
    /// 7. No subject: sweeps, indexing, cleanup.
    Upkeep = 7,
}

impl Place {
    /// The number, 1 to 7.
    pub fn number(self) -> u8 {
        self as u8
    }

    /// For the log lines.
    pub fn name(self) -> &'static str {
        match self {
            Place::Now => "now",
            Place::OnScreen => "on screen",
            Place::Next => "next",
            Place::AssistantCall => "assistant call",
            Place::ThisCollection => "this collection",
            Place::Elsewhere => "elsewhere",
            Place::Upkeep => "upkeep",
        }
    }
}

/// What a piece of work is about, at every level it has. Keys are the canonical ones the rest of the app uses (the photo's path key,
/// the stack's id, the collection's path key); compared as they are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Subject {
    pub photo: Option<String>,
    pub stack: Option<String>,
    pub collection: Option<String>,
}

impl Subject {
    pub fn is_none(&self) -> bool {
        self.photo.is_none() && self.stack.is_none() && self.collection.is_none()
    }
}

/// One piece of work as the place function sees it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Work {
    pub subject: Subject,
    /// The request JW may be visibly waiting on, if this work answers one (an id the screen reports in [`Attention::waiting_requests`]).
    pub request: Option<u64>,
    /// The assistant call this work answers, if it does (an id the server reports in `outstanding_calls`).
    pub assistant_call: Option<u64>,
}

/// What JW is looking at, as the page reports it (the attention report, extended).
#[derive(Clone, Debug, Default)]
pub struct Attention {
    /// The photo in front: the one open in Develop or in the full view.
    pub front_photo: Option<String>,
    pub open_collection: Option<String>,
    /// The open collection has nothing on screen to show yet (a hole where its stacks go).
    pub open_collection_has_nothing_yet: bool,
    pub open_stack: Option<String>,
    /// Tiles in view, photos.
    pub visible_photos: HashSet<String>,
    /// Stacks in view.
    pub visible_stacks: HashSet<String>,
    /// Collections in view (the cards on Home).
    pub visible_collections: HashSet<String>,
    /// Requests JW is visibly waiting on: a spinner where the result goes, the HDR screen open on its preview. The Tasks panel and the
    /// health pill never put anything here.
    pub waiting_requests: HashSet<u64>,
    /// The photos the likely next step needs, most likely first (the next photo's decode, Develop's set-up).
    pub next_photos: Vec<String>,
    /// How many of `next_photos` count: the decode list's plus-and-minus N and its memory budget, so "next" never grows into the whole
    /// collection.
    pub next_bound: usize,
}

/// A work's place from its own subject and the screen. At whichever level the screen names a subject, the best place any level gives.
pub fn place(work: &Work, screen: &Attention, outstanding_calls: &HashSet<u64>) -> Place {
    let s = &work.subject;
    let is = |mine: &Option<String>, theirs: &Option<String>| mine.is_some() && mine == theirs;
    let in_set = |mine: &Option<String>, set: &HashSet<String>| mine.as_ref().is_some_and(|k| set.contains(k));

    let waited_on = work.request.is_some_and(|r| screen.waiting_requests.contains(&r));
    place_from(&Facts {
        now: waited_on || is(&s.photo, &screen.front_photo),
        on_screen: in_set(&s.photo, &screen.visible_photos)
            || is(&s.stack, &screen.open_stack)
            || in_set(&s.stack, &screen.visible_stacks)
            || in_set(&s.collection, &screen.visible_collections)
            || (screen.open_collection_has_nothing_yet && is(&s.collection, &screen.open_collection)),
        next: s.photo.as_ref().is_some_and(|k| screen.next_photos.iter().take(screen.next_bound).any(|n| n == k)),
        assistant_call: work.assistant_call.is_some_and(|c| outstanding_calls.contains(&c)),
        this_collection: is(&s.collection, &screen.open_collection),
        has_subject: !s.is_none(),
    })
}

/// What the screen says about one piece of work, as yes or no: everything [`place`] looks up, decided by the caller. A caller that holds
/// the screen's data behind a lock and must not allocate (the scheduler's measuring line, on every pop) answers these from borrowed
/// lookups and calls [`place_from`], so no [`Attention`] is built.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    /// The photo in front, or a request JW is visibly waiting on.
    pub now: bool,
    /// The open stack, a tile or stack in view, a collection in view, or the open collection with nothing to show yet.
    pub on_screen: bool,
    /// Within the decode list's bound.
    pub next: bool,
    /// An outstanding assistant call waits on it.
    pub assistant_call: bool,
    /// In the open collection.
    pub this_collection: bool,
    /// It names a photo, a stack or a collection.
    pub has_subject: bool,
}

/// The place [`Facts`] give: the best any of them gives, the order [`place`] always had.
pub fn place_from(f: &Facts) -> Place {
    if f.now {
        Place::Now
    } else if f.on_screen {
        Place::OnScreen
    } else if f.next {
        Place::Next
    } else if f.assistant_call {
        Place::AssistantCall
    } else if f.this_collection {
        Place::ThisCollection
    } else if f.has_subject {
        Place::Elsewhere
    } else {
        Place::Upkeep
    }
}

/// Work that ranked work waits on takes the better of the two places (an export waiting on a render, Auto waiting on a decode): a
/// low-ranked job never holds up a first-ranked one.
pub fn inherit(own: Place, waited_on_by: impl IntoIterator<Item = Place>) -> Place {
    waited_on_by.into_iter().fold(own, Place::min)
}

// ------------------------------------------------------------------ gates

/// What one resource's use costs, as the cost harness measures it (#980): the class of a kind of work on a resource.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Class {
    /// Under 2 ms of the probe's p99: runs at red.
    Free,
    /// Under 10 ms: runs paced at red.
    Light,
    /// More: waits at red.
    Heavy,
}

/// The resources that are gated apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Resource {
    Cpu,
    Gpu,
    Memory,
    Disk,
}

/// A kind of work's classes per resource. `None` on every one is a kind nobody has measured yet: it keeps today's gate (the processor
/// band alone). A kind with some classes set counts only those; a resource left `None` beside them costs nothing there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Weights {
    pub cpu: Option<Class>,
    pub gpu: Option<Class>,
    pub memory: Option<Class>,
    pub disk: Option<Class>,
}

impl Weights {
    pub fn class(&self, r: Resource) -> Option<Class> {
        match r {
            Resource::Cpu => self.cpu,
            Resource::Gpu => self.gpu,
            Resource::Memory => self.memory,
            Resource::Disk => self.disk,
        }
    }
    /// Nothing measured.
    pub fn is_unmeasured(&self) -> bool {
        self.cpu.is_none() && self.gpu.is_none() && self.memory.is_none() && self.disk.is_none()
    }
}

/// A kind of work, as the gates see it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Kind {
    pub weights: Weights,
    /// The render fill: it draws on a device of its own and waits while JW is in Develop.
    pub holds_for_develop: bool,
}

/// Each resource's band now. `Unknown` (nothing reads it yet: the graphics card and the disk have no band today) never strains.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bands {
    pub cpu: Band,
    pub gpu: Band,
    pub memory: Band,
    pub disk: Band,
}

impl Default for Bands {
    fn default() -> Self {
        Bands { cpu: Band::Green, gpu: Band::Unknown, memory: Band::Green, disk: Band::Unknown }
    }
}

impl Bands {
    pub fn of(&self, r: Resource) -> Band {
        match r {
            Resource::Cpu => self.cpu,
            Resource::Gpu => self.gpu,
            Resource::Memory => self.memory,
            Resource::Disk => self.disk,
        }
    }
}

/// Everything besides place and kind that can stop work: the gates that exist today, in the one table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct World {
    pub bands: Bands,
    /// The splash is up: no chores (work.rs, "the splash is not a time to run chores").
    pub splash_up: bool,
    /// The disk is nearly full: every pass writes the catalog or the caches (#382).
    pub disk_nearly_full: bool,
    /// JW paused this work's collection.
    pub collection_paused: bool,
    /// JW is in Develop.
    pub develop_up: bool,
}

/// Why work waits; for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Splash,
    DiskFull,
    Paused,
    DevelopUp,
    /// A strained resource the kind is heavy on (or, for a kind nobody has measured, the processor at red).
    Band(Resource),
}

/// What the gates say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    Run,
    /// Runs, at a slower pace.
    Paced,
    Wait(Why),
}

/// What visible work (tiles and stacks in view that are not the open stack) does at red: today it waits, with the chores (the queue's
/// "health" limit holds the `Visible` lane). JW 235 and §11.3 want it to run, paced, and say how is decided from measurement (JW 211); the
/// Tech Lead writes that after the cost harness reports. Until then the table equals today's gates, so A2's shadow shows only what the new
/// order changes. The one place to change it (proposal: `Gate::Paced`).
pub const ON_SCREEN_AT_RED: Gate = Gate::Wait(Why::Band(Resource::Cpu));

/// Of work on screen, which kind of lane it holds today. Place 2 is two things in the queue now: the open stack (and the photo in
/// Develop), which the user's own lanes serve, and the stacks and tiles merely in view, which are held like chores by the splash, a
/// nearly full disk and red. The gate keeps that difference until measurement says otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    /// The open stack, the photo in front: today's `Open` lane.
    Open,
    /// Merely in view: today's `Visible` lane.
    Visible,
}

/// Which of the two a piece of work on screen is. Work not on screen answers `Visible`, which only place 2 reads.
pub fn screen_of(work: &Work, screen: &Attention) -> Screen {
    let is = |mine: &Option<String>, theirs: &Option<String>| mine.is_some() && mine == theirs;
    if is(&work.subject.photo, &screen.front_photo) || is(&work.subject.stack, &screen.open_stack) {
        Screen::Open
    } else {
        Screen::Visible
    }
}

/// May work of this place and kind run now?
pub fn gate(place: Place, on: Screen, kind: &Kind, world: &World) -> Gate {
    // JW's own pause names itself first, and holds whatever the place (as a collection's hold does in the queue today)
    if world.collection_paused {
        return Gate::Wait(Why::Paused);
    }
    // today's lanes: Action and Open run through the splash, a full disk and red; Visible and everything behind it are held by all three
    let users_own = place == Place::Now || (place == Place::OnScreen && on == Screen::Open);
    if !users_own {
        if world.splash_up {
            return Gate::Wait(Why::Splash);
        }
        if world.disk_nearly_full {
            return Gate::Wait(Why::DiskFull);
        }
    }
    if kind.holds_for_develop && world.develop_up {
        return Gate::Wait(Why::DevelopUp);
    }
    if users_own {
        return Gate::Run;
    }
    // the bands gate at red only
    const ALL: [Resource; 4] = [Resource::Cpu, Resource::Gpu, Resource::Memory, Resource::Disk];
    let red = |r: Resource| world.bands.of(r) == Band::Red;
    if place == Place::OnScreen {
        // merely in view (§11.4, the rules for now): a kind nobody has measured keeps today's gate; a measured one by its worst class on a red
        // resource: FREE runs, LIGHT runs paced, HEAVY waits (`ON_SCREEN_AT_RED`)
        if kind.weights.is_unmeasured() {
            return if red(Resource::Cpu) { ON_SCREEN_AT_RED } else { Gate::Run };
        }
        let on_red = |c: Class| ALL.iter().any(|r| kind.weights.class(*r) == Some(c) && red(*r));
        return if on_red(Class::Heavy) {
            ON_SCREEN_AT_RED
        } else if on_red(Class::Light) {
            Gate::Paced
        } else {
            Gate::Run
        };
    }
    if kind.weights.is_unmeasured() {
        return if red(Resource::Cpu) { Gate::Wait(Why::Band(Resource::Cpu)) } else { Gate::Run };
    }
    let mut answer = Gate::Run;
    for r in ALL {
        let Some(class) = kind.weights.class(r) else { continue };
        if !red(r) {
            continue;
        }
        match class {
            Class::Free => {}
            Class::Light => {
                if answer == Gate::Run {
                    answer = Gate::Paced;
                }
            }
            Class::Heavy => {
                if !matches!(answer, Gate::Wait(_)) {
                    answer = Gate::Wait(Why::Band(r));
                }
            }
        }
    }
    answer
}

// ------------------------------------------------------------------ the tie-break

/// A job waiting in one place, for the tie-break.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub place: Place,
    pub weights: Weights,
    /// How many times work behind it was taken ahead of it by the tie-break: the caller counts, from [`Pick::passed_over`].
    pub passed_over: u32,
}

/// How many times the tie-break may pass a job over before it goes anyway. A starting value; the cost harness sets the real one.
pub const PASS_OVER_CAP: u32 = 8;

/// The tie-break's answer: which job goes, and which jobs it was taken ahead of (each of those counts one more pass-over).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pick {
    pub index: usize,
    pub passed_over: Vec<usize>,
}

/// Which waiting job goes next. `waiting` is in arrival order. Only the best place's jobs are in the running, so it never moves work
/// across places; among them the first one goes, unless its heavy resource is strained now and a later one's is healthy, which goes
/// ahead of it, until the first has been passed over [`PASS_OVER_CAP`] times (a steady stream of healthy-resource work must not starve it).
pub fn pick(waiting: &[Waiting], bands: &Bands, cap: u32) -> Option<Pick> {
    let best = waiting.iter().map(|w| w.place).min()?;
    let strained = |w: &Waiting| {
        [Resource::Cpu, Resource::Gpu, Resource::Memory, Resource::Disk]
            .iter()
            .any(|r| w.weights.class(*r) == Some(Class::Heavy) && matches!(bands.of(*r), Band::Orange | Band::Red))
    };
    let in_place: Vec<usize> = (0..waiting.len()).filter(|i| waiting[*i].place == best).collect();
    for (n, i) in in_place.iter().enumerate() {
        let w = &waiting[*i];
        if !strained(w) || w.passed_over >= cap {
            return Some(Pick { index: *i, passed_over: in_place[..n].to_vec() });
        }
    }
    // every one in the place is strained: the first goes
    Some(Pick { index: in_place[0], passed_over: Vec::new() })
}

/// The indexes around `i` in a sequence of `len`, in the order they are wanted (Next, nearest first): `+1, -1, +2, -2`, then two forward for
/// one back (`+3, +4, -3, +5, +6, -4, ...`; the user steps forward more than back). A side that has run out of photos is skipped, not
/// padded. One definition for Develop's decode list (decodes.rs) and the permit rank (work.rs), moved here unchanged from decodes.rs (#987 B3).
pub fn around(i: usize, len: usize) -> Vec<usize> {
    let (ahead, behind) = (len.saturating_sub(i + 1), i.min(len));
    let (mut forward, mut back) = (1, 1);
    let mut out = Vec::with_capacity(ahead + behind);
    let mut step = 0usize;
    while forward <= ahead || back <= behind {
        let want_forward = if step < 4 { step % 2 == 0 } else { (step - 4) % 3 != 2 };
        step += 1;
        if want_forward && forward <= ahead {
            out.push(i + forward);
            forward += 1;
        } else if !want_forward && back <= behind {
            out.push(i - back);
            back += 1;
        }
    }
    out
}

// ---------------------------------------------------------------- who gets a freed permit (#987, §11.6 B)

/// One request waiting for a permit of a ranked gate (the decode permit, the previews' gate).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Waiter {
    /// Its place now (the caller works it out from the live attention report each time a permit frees).
    pub place: Place,
    /// Its order within the place: a tile's position on screen (top left first), or anything that sorts; `u64::MAX` for none.
    pub order: u64,
    /// When it asked: lower is earlier.
    pub arrival: u64,
    /// How many later arrivals went ahead of it.
    pub passed_over: u32,
    /// How long it has waited, in ms.
    pub waited_ms: u64,
}

/// A waiter this old goes next whatever its place: nothing waits for ever behind better-placed work.
pub const STARVED_AFTER_MS: u64 = 10_000;

/// Which waiter gets the permit that just freed: the one in the best place, within a place the lower `order`, then the earlier arrival. A
/// waiter passed over `cap` times, or waiting [`STARVED_AFTER_MS`], goes first (the earliest of those), so a steady stream of better-placed
/// requests cannot hold one back for ever; a `cap` of 0 sends every waiter first-come first-served, as the plain queue does. The index of the
/// waiter picked; `None` when no one waits.
pub fn next_waiter(waiters: &[Waiter], cap: u32) -> Option<usize> {
    let starved = |x: &Waiter| x.passed_over >= cap || x.waited_ms >= STARVED_AFTER_MS;
    let first = |it: &mut dyn Iterator<Item = (usize, &Waiter)>, key: &dyn Fn(&Waiter) -> (Place, u64, u64)| it.min_by_key(|(_, x)| key(x)).map(|(i, _)| i);
    first(&mut waiters.iter().enumerate().filter(|(_, x)| starved(x)), &|x| (Place::Now, 0, x.arrival))
        .or_else(|| first(&mut waiters.iter().enumerate(), &|x| (x.place, x.order, x.arrival)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> HashSet<String> {
        v.iter().map(|x| x.to_string()).collect()
    }
    fn photo(p: &str) -> Work {
        Work { subject: Subject { photo: Some(p.into()), stack: None, collection: Some("c1".into()) }, ..Default::default() }
    }
    fn screen() -> Attention {
        Attention {
            front_photo: Some("front".into()),
            open_collection: Some("c1".into()),
            open_stack: Some("stackA".into()),
            visible_photos: s(&["tile1", "tile2"]),
            visible_stacks: s(&["stackB"]),
            visible_collections: s(&["home-card"]),
            next_photos: vec!["n1".into(), "n2".into(), "n3".into(), "n4".into()],
            next_bound: 2,
            ..Default::default()
        }
    }
    fn none() -> HashSet<u64> {
        HashSet::new()
    }

    #[test]
    fn the_photo_in_front_is_now() {
        assert_eq!(place(&photo("front"), &screen(), &none()), Place::Now);
    }

    #[test]
    fn a_request_he_is_visibly_waiting_on_is_now_whatever_its_subject() {
        // Synchronize pressed on Home is about collections elsewhere, and it is first
        let mut sc = screen();
        sc.waiting_requests = [77].into();
        let sync = Work { subject: Subject { collection: Some("elsewhere".into()), ..Default::default() }, request: Some(77), ..Default::default() };
        assert_eq!(place(&sync, &sc, &none()), Place::Now);
        // a hole that is not on the screen's report of waits ranks by its subject
        let other = Work { request: Some(78), ..sync.clone() };
        assert_eq!(place(&other, &sc, &none()), Place::Elsewhere);
        // and work with no request id is not made first by someone else's wait
        assert_eq!(place(&Work { request: None, ..sync }, &sc, &none()), Place::Elsewhere);
    }

    #[test]
    fn what_is_visible_is_on_screen_at_whichever_level_the_screen_names() {
        let sc = screen();
        assert_eq!(place(&photo("tile1"), &sc, &none()), Place::OnScreen, "a tile in view");
        let in_open_stack = Work { subject: Subject { photo: Some("x".into()), stack: Some("stackA".into()), collection: Some("c1".into()) }, ..Default::default() };
        assert_eq!(place(&in_open_stack, &sc, &none()), Place::OnScreen, "its stack is the open one, though the photo itself is not named");
        let in_visible_stack = Work { subject: Subject { photo: Some("y".into()), stack: Some("stackB".into()), collection: Some("c1".into()) }, ..Default::default() };
        assert_eq!(place(&in_visible_stack, &sc, &none()), Place::OnScreen, "its stack is in view");
        let card = Work { subject: Subject { collection: Some("home-card".into()), ..Default::default() }, ..Default::default() };
        assert_eq!(place(&card, &sc, &none()), Place::OnScreen, "a collection card in view");
    }

    #[test]
    fn the_open_collection_is_on_screen_only_while_it_has_nothing_to_show() {
        let mut sc = screen();
        let rest = Work { subject: Subject { collection: Some("c1".into()), ..Default::default() }, ..Default::default() };
        assert_eq!(place(&rest, &sc, &none()), Place::ThisCollection);
        sc.open_collection_has_nothing_yet = true;
        assert_eq!(place(&rest, &sc, &none()), Place::OnScreen);
    }

    #[test]
    fn next_is_bounded_to_the_decode_lists_reach() {
        let sc = screen();
        assert_eq!(place(&photo("n1"), &sc, &none()), Place::Next);
        assert_eq!(place(&photo("n2"), &sc, &none()), Place::Next);
        assert_eq!(place(&photo("n3"), &sc, &none()), Place::ThisCollection, "past the bound it is the rest of the collection");
        let mut zero = screen();
        zero.next_bound = 0;
        assert_eq!(place(&photo("n1"), &zero, &none()), Place::ThisCollection, "a bound of none means none");
        let mut wide = screen();
        wide.next_bound = 99;
        assert_eq!(place(&photo("n4"), &wide, &none()), Place::Next, "a bound past the list is the list");
    }

    #[test]
    fn an_assistants_waiting_call_is_fourth_wherever_its_subject_is() {
        let sc = screen();
        let elsewhere = Work { subject: Subject { photo: Some("z".into()), collection: Some("far".into()), ..Default::default() }, assistant_call: Some(5), ..Default::default() };
        assert_eq!(place(&elsewhere, &sc, &[5].into()), Place::AssistantCall);
        assert_eq!(place(&elsewhere, &sc, &none()), Place::Elsewhere, "the call has ended (30 s timeout or a closed connection): its subject's place");
        let upkeep = Work { assistant_call: Some(5), ..Default::default() };
        assert_eq!(place(&upkeep, &sc, &[5].into()), Place::AssistantCall, "even with no subject");
        // but on screen it is on screen, and the front photo is now: the best place any reason gives
        let on_screen = Work { assistant_call: Some(5), ..photo("tile2") };
        assert_eq!(place(&on_screen, &sc, &[5].into()), Place::OnScreen);
        let front = Work { assistant_call: Some(5), ..photo("front") };
        assert_eq!(place(&front, &sc, &[5].into()), Place::Now);
        let next = Work { assistant_call: Some(5), ..photo("n1") };
        assert_eq!(place(&next, &sc, &[5].into()), Place::Next, "next (3) is better than an assistant's call (4)");
    }

    #[test]
    fn the_rest_of_the_open_collection_then_other_collections_then_upkeep() {
        let sc = screen();
        assert_eq!(place(&photo("somewhere-in-c1"), &sc, &none()), Place::ThisCollection);
        let other = Work { subject: Subject { photo: Some("p".into()), collection: Some("c9".into()), ..Default::default() }, ..Default::default() };
        assert_eq!(place(&other, &sc, &none()), Place::Elsewhere);
        assert_eq!(place(&Work::default(), &sc, &none()), Place::Upkeep, "no subject: sweeps, indexing, cleanup");
        assert!(Work::default().subject.is_none());
    }

    #[test]
    fn with_nothing_open_everything_with_a_subject_is_elsewhere() {
        let nothing = Attention::default();
        assert_eq!(place(&photo("a"), &nothing, &none()), Place::Elsewhere);
        assert_eq!(place(&Work::default(), &nothing, &none()), Place::Upkeep);
    }

    #[test]
    fn the_places_are_numbered_one_to_seven_and_named() {
        let all = [Place::Now, Place::OnScreen, Place::Next, Place::AssistantCall, Place::ThisCollection, Place::Elsewhere, Place::Upkeep];
        assert_eq!(all.iter().map(|p| p.number()).collect::<Vec<_>>(), [1, 2, 3, 4, 5, 6, 7]);
        assert!(all.windows(2).all(|w| w[0] < w[1]), "better places sort first");
        assert!(all.iter().all(|p| !p.name().contains("want")), "the names say how soon someone needs it, never 'wanted'");
    }

    #[test]
    fn work_takes_the_better_place_of_whoever_waits_on_it() {
        assert_eq!(inherit(Place::Elsewhere, [Place::Now]), Place::Now, "an export waiting on a render");
        assert_eq!(inherit(Place::Elsewhere, [Place::ThisCollection, Place::OnScreen, Place::Upkeep]), Place::OnScreen);
        assert_eq!(inherit(Place::Next, [Place::Upkeep]), Place::Next, "a worse waiter changes nothing");
        assert_eq!(inherit(Place::Upkeep, []), Place::Upkeep, "nobody waiting: its own");
    }

    // ---- gates

    fn world() -> World {
        World::default()
    }
    /// A place's gate, for work that is not merely in view.
    fn g(p: Place, k: &Kind, w: &World) -> Gate {
        gate(p, Screen::Open, k, w)
    }
    fn gv(k: &Kind, w: &World) -> Gate {
        gate(Place::OnScreen, Screen::Visible, k, w)
    }
    fn red() -> Bands {
        Bands { cpu: Band::Red, ..Bands::default() }
    }
    fn heavy_cpu() -> Kind {
        Kind { weights: Weights { cpu: Some(Class::Heavy), ..Default::default() }, ..Default::default() }
    }
    fn light_cpu() -> Kind {
        Kind { weights: Weights { cpu: Some(Class::Light), ..Default::default() }, ..Default::default() }
    }
    fn free_cpu() -> Kind {
        Kind { weights: Weights { cpu: Some(Class::Free), ..Default::default() }, ..Default::default() }
    }

    #[test]
    fn at_green_everything_runs() {
        for p in [Place::Now, Place::OnScreen, Place::Next, Place::AssistantCall, Place::ThisCollection, Place::Elsewhere, Place::Upkeep] {
            for k in [Kind::default(), heavy_cpu(), light_cpu(), free_cpu()] {
                assert_eq!(g(p, &k, &world()), Gate::Run, "{p:?} {k:?}");
            }
        }
    }

    #[test]
    fn what_he_is_waiting_on_runs_in_every_band() {
        for cpu in [Band::Teal, Band::Green, Band::Yellow, Band::Orange, Band::Red, Band::Unknown] {
            let w = World { bands: Bands { cpu, ..Bands::default() }, ..world() };
            assert_eq!(g(Place::Now, &heavy_cpu(), &w), Gate::Run, "{cpu:?}");
        }
    }

    #[test]
    fn on_screen_work_at_red_waits_unless_the_kind_is_measured_free_or_light() {
        let w = World { bands: red(), ..world() };
        // the open stack and the photo in Develop run at red (today's Open lane)
        assert_eq!(g(Place::OnScreen, &heavy_cpu(), &w), Gate::Run);
        assert_eq!(g(Place::OnScreen, &Kind::default(), &w), Gate::Run);
        // tiles and stacks merely in view wait at red today (the Visible lane is held with the chores): kept for a kind nobody has measured and for HEAVY ones
        assert_eq!(ON_SCREEN_AT_RED, Gate::Wait(Why::Band(Resource::Cpu)), "today's gate; JW 235 would have it paced, decided from measurement");
        assert_eq!(gv(&heavy_cpu(), &w), ON_SCREEN_AT_RED);
        assert_eq!(gv(&Kind::default(), &w), ON_SCREEN_AT_RED, "classed or not");
        assert_eq!(gv(&free_cpu(), &w), Gate::Run, "a FREE kind runs at red (§11.4, JW 235: thumbnails within a second or two)");
        assert_eq!(gv(&light_cpu(), &w), Gate::Paced, "a LIGHT kind runs paced");
        let orange = World { bands: Bands { cpu: Band::Orange, ..Bands::default() }, ..world() };
        assert_eq!(gv(&heavy_cpu(), &orange), Gate::Run, "only red gates");
    }

    #[test]
    fn behind_the_screen_free_runs_light_is_paced_and_heavy_waits_at_red() {
        let w = World { bands: red(), ..world() };
        for p in [Place::Next, Place::AssistantCall, Place::ThisCollection, Place::Elsewhere, Place::Upkeep] {
            assert_eq!(g(p, &free_cpu(), &w), Gate::Run, "{p:?} free");
            assert_eq!(g(p, &light_cpu(), &w), Gate::Paced, "{p:?} light");
            assert_eq!(g(p, &heavy_cpu(), &w), Gate::Wait(Why::Band(Resource::Cpu)), "{p:?} heavy");
        }
    }

    #[test]
    fn a_kind_nobody_has_measured_keeps_todays_gate_the_processor_at_red() {
        let w = World { bands: red(), ..world() };
        assert!(Kind::default().weights.is_unmeasured());
        assert_eq!(g(Place::ThisCollection, &Kind::default(), &w), Gate::Wait(Why::Band(Resource::Cpu)));
        let gpu_red = World { bands: Bands { gpu: Band::Red, ..Bands::default() }, ..world() };
        assert_eq!(g(Place::ThisCollection, &Kind::default(), &gpu_red), Gate::Run, "today's gate looks at the processor alone");
        let orange = World { bands: Bands { cpu: Band::Orange, ..Bands::default() }, ..world() };
        assert_eq!(g(Place::ThisCollection, &Kind::default(), &orange), Gate::Run);
    }

    #[test]
    fn each_resource_gates_by_its_own_band_and_the_worst_answer_holds() {
        let gpu_heavy = Kind { weights: Weights { gpu: Some(Class::Heavy), cpu: Some(Class::Free), ..Default::default() }, ..Default::default() };
        let gpu_red = World { bands: Bands { gpu: Band::Red, ..Bands::default() }, ..world() };
        assert_eq!(g(Place::ThisCollection, &gpu_heavy, &gpu_red), Gate::Wait(Why::Band(Resource::Gpu)));
        let cpu_red = World { bands: red(), ..world() };
        assert_eq!(g(Place::ThisCollection, &gpu_heavy, &cpu_red), Gate::Run, "heavy on the graphics card, free on the processor: the processor's red does not hold it");
        let mixed = Kind { weights: Weights { cpu: Some(Class::Light), disk: Some(Class::Heavy), ..Default::default() }, ..Default::default() };
        let both = World { bands: Bands { cpu: Band::Red, disk: Band::Red, ..Bands::default() }, ..world() };
        assert_eq!(g(Place::Elsewhere, &mixed, &both), Gate::Wait(Why::Band(Resource::Disk)), "wait beats paced");
        let unknown = World { bands: Bands { disk: Band::Unknown, ..Bands::default() }, ..world() };
        assert_eq!(g(Place::Elsewhere, &mixed, &unknown), Gate::Run, "a resource nothing reads never strains");
    }

    #[test]
    fn the_splash_holds_everything_but_the_users_own_lanes_as_today() {
        let w = World { splash_up: true, ..world() };
        assert_eq!(g(Place::Now, &free_cpu(), &w), Gate::Run);
        assert_eq!(g(Place::OnScreen, &free_cpu(), &w), Gate::Run, "the open stack: today's Open lane runs through the splash");
        assert_eq!(gv(&free_cpu(), &w), Gate::Wait(Why::Splash), "tiles merely in view: today's Visible lane is held (proposal for the Tech Lead: let them run)");
        for p in [Place::Next, Place::AssistantCall, Place::ThisCollection, Place::Elsewhere, Place::Upkeep] {
            assert_eq!(g(p, &free_cpu(), &w), Gate::Wait(Why::Splash), "{p:?}");
        }
    }

    #[test]
    fn a_nearly_full_disk_holds_what_is_not_the_open_stack_as_today() {
        let w = World { disk_nearly_full: true, ..world() };
        assert_eq!(g(Place::Now, &free_cpu(), &w), Gate::Run);
        assert_eq!(g(Place::OnScreen, &free_cpu(), &w), Gate::Run);
        assert_eq!(gv(&free_cpu(), &w), Gate::Wait(Why::DiskFull), "visible thumbnails write to the disk cache: #382");
        assert_eq!(g(Place::ThisCollection, &free_cpu(), &w), Gate::Wait(Why::DiskFull), "even a FREE kind: every pass writes");
        assert_eq!(g(Place::Upkeep, &Kind::default(), &w), Gate::Wait(Why::DiskFull));
    }

    #[test]
    fn a_paused_collections_work_waits_in_every_place() {
        let w = World { collection_paused: true, ..world() };
        for p in [Place::Now, Place::OnScreen, Place::Next, Place::ThisCollection, Place::Elsewhere] {
            assert_eq!(g(p, &free_cpu(), &w), Gate::Wait(Why::Paused), "{p:?}: it is held as it is today, whatever its lane");
        }
    }

    #[test]
    fn the_fill_waits_while_develop_is_up_and_other_kinds_do_not() {
        let fill = Kind { holds_for_develop: true, ..free_cpu() };
        let w = World { develop_up: true, ..world() };
        assert_eq!(g(Place::OnScreen, &fill, &w), Gate::Wait(Why::DevelopUp));
        assert_eq!(gv(&fill, &w), Gate::Wait(Why::DevelopUp));
        assert_eq!(g(Place::Elsewhere, &fill, &w), Gate::Wait(Why::DevelopUp));
        assert_eq!(g(Place::OnScreen, &free_cpu(), &w), Gate::Run);
        assert_eq!(g(Place::OnScreen, &fill, &world()), Gate::Run, "Develop is not up");
    }

    #[test]
    fn when_several_gates_hold_the_first_in_the_tables_order_is_the_reason() {
        let w = World { splash_up: true, disk_nearly_full: true, collection_paused: true, develop_up: true, bands: red() };
        let fill = Kind { holds_for_develop: true, ..heavy_cpu() };
        assert_eq!(g(Place::Elsewhere, &fill, &w), Gate::Wait(Why::Paused), "JW's own pause names itself before the machine's reasons");
        let w2 = World { collection_paused: false, ..w };
        assert_eq!(g(Place::Elsewhere, &fill, &w2), Gate::Wait(Why::Splash));
        let w3 = World { splash_up: false, ..w2 };
        assert_eq!(g(Place::Elsewhere, &fill, &w3), Gate::Wait(Why::DiskFull));
    }

    #[test]
    fn work_on_screen_is_the_open_stack_or_merely_in_view() {
        let sc = screen();
        assert_eq!(screen_of(&photo("front"), &sc), Screen::Open);
        let in_open_stack = Work { subject: Subject { photo: Some("x".into()), stack: Some("stackA".into()), ..Default::default() }, ..Default::default() };
        assert_eq!(screen_of(&in_open_stack, &sc), Screen::Open);
        assert_eq!(screen_of(&photo("tile1"), &sc), Screen::Visible, "a tile in view");
        let in_view_stack = Work { subject: Subject { stack: Some("stackB".into()), ..Default::default() }, ..Default::default() };
        assert_eq!(screen_of(&in_view_stack, &sc), Screen::Visible);
    }

    // ---- the tie-break

    fn job(place: Place, weights: Weights, passed_over: u32) -> Waiting {
        Waiting { place, weights, passed_over }
    }
    fn disk_heavy() -> Weights {
        Weights { disk: Some(Class::Heavy), ..Default::default() }
    }
    fn cpu_heavy() -> Weights {
        Weights { cpu: Some(Class::Heavy), ..Default::default() }
    }
    fn disk_red() -> Bands {
        Bands { disk: Band::Red, ..Bands::default() }
    }

    #[test]
    fn nothing_waiting_picks_nothing_and_one_job_picks_itself() {
        assert_eq!(pick(&[], &Bands::default(), PASS_OVER_CAP), None);
        assert_eq!(pick(&[job(Place::Upkeep, Weights::default(), 0)], &Bands::default(), PASS_OVER_CAP), Some(Pick { index: 0, passed_over: vec![] }));
    }

    #[test]
    fn with_everything_healthy_the_first_to_arrive_in_the_best_place_goes() {
        let w = [job(Place::Elsewhere, Weights::default(), 0), job(Place::ThisCollection, cpu_heavy(), 0), job(Place::ThisCollection, disk_heavy(), 0)];
        assert_eq!(pick(&w, &Bands::default(), PASS_OVER_CAP), Some(Pick { index: 1, passed_over: vec![] }));
    }

    #[test]
    fn work_whose_heavy_resource_is_healthy_goes_ahead_of_earlier_work_whose_is_strained() {
        let w = [job(Place::ThisCollection, disk_heavy(), 0), job(Place::ThisCollection, cpu_heavy(), 0)];
        assert_eq!(pick(&w, &disk_red(), PASS_OVER_CAP), Some(Pick { index: 1, passed_over: vec![0] }));
        let orange = Bands { disk: Band::Orange, ..Bands::default() };
        assert_eq!(pick(&w, &orange, PASS_OVER_CAP).unwrap().index, 1, "strained is orange or red");
        let yellow = Bands { disk: Band::Yellow, ..Bands::default() };
        assert_eq!(pick(&w, &yellow, PASS_OVER_CAP).unwrap().index, 0, "yellow is not strained");
    }

    #[test]
    fn it_never_moves_work_across_places() {
        let w = [job(Place::ThisCollection, disk_heavy(), 0), job(Place::Elsewhere, cpu_heavy(), 0)];
        assert_eq!(pick(&w, &disk_red(), PASS_OVER_CAP), Some(Pick { index: 0, passed_over: vec![] }), "the worse place is not in the running");
    }

    #[test]
    fn when_every_one_in_the_place_is_strained_the_first_goes() {
        let w = [job(Place::Next, disk_heavy(), 0), job(Place::Next, disk_heavy(), 0)];
        assert_eq!(pick(&w, &disk_red(), PASS_OVER_CAP), Some(Pick { index: 0, passed_over: vec![] }));
    }

    #[test]
    fn work_passed_over_the_cap_number_of_times_goes_anyway() {
        let w = [job(Place::ThisCollection, disk_heavy(), PASS_OVER_CAP - 1), job(Place::ThisCollection, cpu_heavy(), 0)];
        assert_eq!(pick(&w, &disk_red(), PASS_OVER_CAP).unwrap().index, 1, "one pass left");
        let w = [job(Place::ThisCollection, disk_heavy(), PASS_OVER_CAP), job(Place::ThisCollection, cpu_heavy(), 0)];
        assert_eq!(pick(&w, &disk_red(), PASS_OVER_CAP), Some(Pick { index: 0, passed_over: vec![] }), "the cap is reached: it goes");
        assert_eq!(pick(&w, &disk_red(), 0).unwrap().index, 0, "a cap of 0 turns the tie-break off");
    }

    #[test]
    fn a_steady_stream_of_healthy_work_cannot_starve_the_first_job() {
        // the caller counts each pass-over; the strained job goes within the cap whatever keeps arriving
        let mut first_passed = 0;
        let mut went_at = None;
        for round in 0..100 {
            let w = [job(Place::Elsewhere, disk_heavy(), first_passed), job(Place::Elsewhere, cpu_heavy(), 0)];
            let p = pick(&w, &disk_red(), PASS_OVER_CAP).unwrap();
            if p.index == 0 {
                went_at = Some(round);
                break;
            }
            first_passed += p.passed_over.iter().filter(|i| **i == 0).count() as u32;
        }
        assert_eq!(went_at, Some(PASS_OVER_CAP as usize));
    }

    /// The list as decodes.rs built it before it moved here: the pin that the move changed no order.
    fn around_as_it_was(i: usize, len: usize) -> Vec<usize> {
        let (ahead, behind) = (len.saturating_sub(i + 1), i.min(len));
        let (mut forward, mut back) = (1, 1);
        let mut out = Vec::new();
        let mut step = 0usize;
        while forward <= ahead || back <= behind {
            let want_forward = if step < 4 { step % 2 == 0 } else { (step - 4) % 3 != 2 };
            step += 1;
            if want_forward && forward <= ahead {
                out.push(i + forward);
                forward += 1;
            } else if !want_forward && back <= behind {
                out.push(i - back);
                back += 1;
            }
        }
        out
    }

    #[test]
    fn around_is_the_order_decodes_used_before_it_moved_here() {
        for len in 0..=12 {
            for i in 0..len.max(1) {
                assert_eq!(around(i, len), around_as_it_was(i, len), "len {len} at {i}");
            }
        }
        assert_eq!(around(0, 5), vec![1, 2, 3, 4], "at the start, all of it is ahead");
        assert_eq!(around(2, 6), vec![3, 1, 4, 0, 5], "+1, -1, +2, -2, +3");
    }

    fn w(place: Place, order: u64, arrival: u64) -> Waiter {
        Waiter { place, order, arrival, passed_over: 0, waited_ms: 0 }
    }

    #[test]
    fn the_best_place_gets_the_permit() {
        let line = [w(Place::Elsewhere, 0, 1), w(Place::OnScreen, 5, 2), w(Place::ThisCollection, 0, 3), w(Place::Now, 0, 4)];
        assert_eq!(next_waiter(&line, PASS_OVER_CAP), Some(3), "now beats on screen beats this collection beats elsewhere");
        assert_eq!(next_waiter(&line[..3], PASS_OVER_CAP), Some(1));
        assert_eq!(next_waiter(&[], PASS_OVER_CAP), None);
    }

    #[test]
    fn within_a_place_the_tile_nearest_the_top_left_goes_first_then_the_earlier() {
        let line = [w(Place::OnScreen, 7, 1), w(Place::OnScreen, 2, 2), w(Place::OnScreen, 2, 3), w(Place::OnScreen, u64::MAX, 0)];
        assert_eq!(next_waiter(&line, PASS_OVER_CAP), Some(1), "order 2 is before 7, and the earlier of the two order-2 requests");
        let same = [w(Place::Elsewhere, u64::MAX, 9), w(Place::Elsewhere, u64::MAX, 4), w(Place::Elsewhere, u64::MAX, 6)];
        assert_eq!(next_waiter(&same, PASS_OVER_CAP), Some(1), "no order: first come first served");
    }

    #[test]
    fn a_waiter_passed_over_too_often_or_waiting_too_long_goes_first() {
        let mut line = [w(Place::Elsewhere, 0, 1), w(Place::OnScreen, 0, 2)];
        assert_eq!(next_waiter(&line, 8), Some(1));
        line[0].passed_over = 8;
        assert_eq!(next_waiter(&line, 8), Some(0), "passed over the cap: it goes");
        line[0].passed_over = 7;
        assert_eq!(next_waiter(&line, 8), Some(1), "one short of the cap");
        line[0].waited_ms = STARVED_AFTER_MS;
        assert_eq!(next_waiter(&line, 8), Some(0), "waited as long as the limit");
        let two = [Waiter { passed_over: 9, ..w(Place::Upkeep, 0, 5) }, Waiter { passed_over: 9, ..w(Place::Elsewhere, 0, 3) }];
        assert_eq!(next_waiter(&two, 8), Some(1), "of two starved ones, the earlier asker");
    }

    #[test]
    fn a_cap_of_zero_is_first_come_first_served() {
        let line = [w(Place::Elsewhere, 0, 3), w(Place::Now, 0, 9), w(Place::OnScreen, 0, 1)];
        assert_eq!(next_waiter(&line, 0), Some(2), "the earliest asker, whatever the places");
    }
}
