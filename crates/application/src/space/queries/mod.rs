//! Queries of the space watch (SDD §9.3). They read `rm_space` and the configuration of the
//! watches; they never measure nor save.

mod get_space_overview;

pub use get_space_overview::{GetSpaceOverview, GetSpaceOverviewHandler};
