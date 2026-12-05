//! Local and subscription profiles: the store, downloads, and scheduled updates.
//!
//! A profile is a mihomo YAML config the user picked. The index (`profiles.toml`) keeps their
//! order, which one is active, and where each came from; the YAML itself lives in
//! `profiles/<id>.yaml`. Remote profiles are downloaded from a subscription URL, and the
//! `subscription-userinfo`, `profile-update-interval`, `content-disposition` and
//! `profile-web-page-url` response headers fill in the profile's usage, schedule, name and web page.
//!
//! [`ProfileIndex::due`] and [`ProfileIndex::next_wakeup`] are pure, so the loop that actually
//! calls [`ProfileStore::update`] can live elsewhere.

mod error;
mod fetch;
mod headers;
mod model;
mod schedule;
mod store;
mod validate;

#[cfg(test)]
mod fixture_server;
#[cfg(test)]
mod tests;

pub use error::ProfileError;
pub use fetch::FetchRoute;
pub use model::{
    Profile, ProfileId, ProfileIndex, ProfileName, ProfileSource, SubscriptionUsage, UpdatePolicy,
};
pub use store::ProfileStore;
