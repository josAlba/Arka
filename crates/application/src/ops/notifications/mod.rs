//! System notifications and the webhook (RF-21).

mod center;
mod throttle;
mod webhook_url;

pub use center::{NotificationCenter, NotificationDeps};
pub use throttle::{DEFAULT_WINDOW, NotificationThrottle};
pub use webhook_url::{WEBHOOK_SECRET, WebhookUrl};
