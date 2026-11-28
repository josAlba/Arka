//! Name of a backup plan.

use crate::shared::text::text_newtype;

text_newtype!(
    /// Display name of a backup plan (`shop (MySQL)`). Unique per server.
    PlanName,
    "plan_name",
    80
);
