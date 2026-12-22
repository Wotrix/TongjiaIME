//! Offline per-user ranking. No UI, host hooks, wall-clock scheduling or network.
mod cycle;
mod native;
mod ranking;
mod store;
mod training;
pub use native::Runtime;
pub use ranking::{Event, FeatureVector, Frame, InitialPage, Model, Row, SCHEMA, WIDTH};
pub use store::{now, State, Store, WINDOW};
pub use training::{evaluate, evaluate_gate, train, Due, Report, MIN_EVENTS};
