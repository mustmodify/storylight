//! The cost harness (#980): how much 1,000 of each kind of background work slows what JW feels, idle and during a build, and the
//! FREE / LIGHT / HEAVY class each kind earns. A headless tool: it never launches the app and never opens AppData, the catalog or the
//! settings (see [`guard`]). How to run it, and when to re-run it: docs/cost-harness.md.

pub mod class;
pub mod guard;
pub mod plan;
pub mod report;
pub mod stats;
