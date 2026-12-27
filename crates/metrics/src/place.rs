//! Who goes first, and may it run now (docs/design/work-scheduling.md §11.2 and §11.3, #981, slice A1).
//!
//! Pure functions and no state: no bus, no timers, no I/O.
//!
//! [`place_from`]: the place in line, 1 to 7, from what the screen says about a piece of work (the caller answers [`Facts`] from the
//! attention report). Work never says how soon someone needs it, and never that it is on screen.
//!
//! [`gate`]: place, the kind's class per resource (FREE, LIGHT, HEAVY, measured by the cost harness, #980) and each resource's band
//! give run, paced or wait, together with every other gate that exists today (the splash, a nearly full disk, JW's pause of a
//! collection, the fill's hold while Develop is up), so one table answers "may this run now".
//!
//! [`next_waiter`]: which waiter gets a freed permit of a ranked gate.
//! (The unused `place`, `inherit` and `pick` of the first plan were removed in #1047: Tech Lead 4084.)

use crate::Band;

// ------------------------------------------------------------------ places

/// Where work stands in line (defined in `storylight-threads`, so a thread can say where it stands without this crate).
pub use storylight_threads::Place;

/// What the screen says about one piece of work, as yes or no, decided by the caller. A caller that holds the screen's data behind a lock
/// and must not allocate (the scheduler's measuring line, on every pop) answers these from borrowed lookups and calls [`place_from`].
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

/// The place [`Facts`] give: the best any of them gives.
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

/// How many times a waiter may be passed over before it goes anyway: the permit gates' starting value; the cost harness sets the real one.
pub const PASS_OVER_CAP: u32 = 8;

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

/// The `order` within [`Place::Now`] of the one photo in front (full view, preview-view): it alone goes before starved waiters (#1172).
pub const FRONT_ORDER: u64 = 0;

/// Which waiter gets the permit that just freed: the one in the best place, within a place the lower `order`, then the earlier arrival. A
/// waiter passed over `cap` times, or waiting [`STARVED_AFTER_MS`], goes first (the earliest of those), so a steady stream of better-placed
/// requests cannot hold one back for ever; a `cap` of 0 sends every waiter first-come first-served, as the plain queue does. The index of the
/// waiter picked; `None` when no one waits. The photo in front (`Now` with [`FRONT_ORDER`]) goes before the starved ones: when every
/// draw is slow they are all starved, and the front photo would take its turn behind photos long left. Other `Now` waiters do not: scrolled
/// thumbnails are `Now` too, and would starve the rest for as long as the scrolling lasts.
pub fn next_waiter(waiters: &[Waiter], cap: u32) -> Option<usize> {
    let starved = |x: &Waiter| x.passed_over >= cap || x.waited_ms >= STARVED_AFTER_MS;
    let first = |it: &mut dyn Iterator<Item = (usize, &Waiter)>, key: &dyn Fn(&Waiter) -> (Place, u64, u64)| it.min_by_key(|(_, x)| key(x)).map(|(i, _)| i);
    first(&mut waiters.iter().enumerate().filter(|(_, x)| cap > 0 && x.place == Place::Now && x.order == FRONT_ORDER), &|x| (Place::Now, 0, x.arrival))
        .or_else(|| first(&mut waiters.iter().enumerate().filter(|(_, x)| starved(x)), &|x| (Place::Now, 0, x.arrival)))
        .or_else(|| first(&mut waiters.iter().enumerate(), &|x| (x.place, x.order, x.arrival)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_places_are_numbered_one_to_seven_and_named() {
        let all = [Place::Now, Place::OnScreen, Place::Next, Place::AssistantCall, Place::ThisCollection, Place::Elsewhere, Place::Upkeep];
        assert_eq!(all.iter().map(|p| p.number()).collect::<Vec<_>>(), [1, 2, 3, 4, 5, 6, 7]);
        assert!(all.windows(2).all(|w| w[0] < w[1]), "better places sort first");
        assert!(all.iter().all(|p| !p.name().contains("want")), "the names say how soon someone needs it, never 'wanted'");
    }

    /// The order [`place_from`] gives its facts: the best one any of them gives (the order the removed `place` always had).
    #[test]
    fn the_best_fact_gives_the_place() {
        let f = |now, on_screen, next, assistant_call, this_collection, has_subject| Facts { now, on_screen, next, assistant_call, this_collection, has_subject };
        assert_eq!(place_from(&f(true, true, true, true, true, true)), Place::Now);
        assert_eq!(place_from(&f(false, true, true, true, true, true)), Place::OnScreen);
        assert_eq!(place_from(&f(false, false, true, true, true, true)), Place::Next);
        assert_eq!(place_from(&f(false, false, false, true, true, true)), Place::AssistantCall);
        assert_eq!(place_from(&f(false, false, false, false, true, true)), Place::ThisCollection);
        assert_eq!(place_from(&f(false, false, false, false, false, true)), Place::Elsewhere);
        assert_eq!(place_from(&f(false, false, false, false, false, false)), Place::Upkeep, "no subject: sweeps, indexing, cleanup");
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

    /// #1172: ten photos asked for and left, all waiting past the starving age, then one opened: it goes next.
    #[test]
    fn the_photo_in_front_goes_before_the_starved_ones() {
        let mut q: Vec<Waiter> = (0..10).map(|i| Waiter { waited_ms: 60_000, ..w(Place::OnScreen, 0, i) }).collect();
        q.push(w(Place::Now, FRONT_ORDER, 10));
        assert_eq!(next_waiter(&q, PASS_OVER_CAP), Some(10));
        q.iter_mut().for_each(|x| x.passed_over = PASS_OVER_CAP);
        assert_eq!(next_waiter(&q, PASS_OVER_CAP), Some(10), "with every waiter past the cap too");
    }

    /// #1172: only the front one does that. Other `Now` requests (tiles scrolled past) leave a starved background one its turn.
    #[test]
    fn a_starved_background_request_still_goes_while_now_requests_keep_coming() {
        let starved = Waiter { waited_ms: STARVED_AFTER_MS, ..w(Place::Upkeep, u64::MAX, 0) };
        let q = [starved, w(Place::Now, FRONT_ORDER + 1, 1), w(Place::Now, FRONT_ORDER + 1, 2)];
        assert_eq!(next_waiter(&q, PASS_OVER_CAP), Some(0));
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
