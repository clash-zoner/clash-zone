//! A delay result counts until [`DELAY_FRESH_FOR`] has passed, to the nanosecond, both this app's
//! own and the last entry of mihomo's history, whatever offset mihomo wrote that entry's time in,
//! and whether `/proxies` or a provider reported that history.

use std::collections::{BTreeMap, HashMap};

use jiff::{SignedDuration, Timestamp, tz::Offset};
use mihomo_client::{DelayRecord, Proxy, ProxyKind, ProxyProvider, Vehicle};
use proptest::prelude::*;

use super::{DELAY_FRESH_FOR, DelayEntry, DelayState, Store};

/// Any time from 1970 to about 2100, to the nanosecond.
fn timestamp() -> impl Strategy<Value = Timestamp> {
    (0..4_000_000_000_i128 * 1_000_000_000)
        .prop_map(|nanos| Timestamp::from_nanosecond(nanos).expect("within jiff's range"))
}

/// How long ago a result arrived: anything within two hours either way (a clock that moved back
/// gives a negative age), and the nanoseconds around the limit.
fn age() -> impl Strategy<Value = SignedDuration> {
    let hours = 2 * 60 * 60 * 1_000_000_000_i64;
    let limit = DELAY_FRESH_FOR.as_nanos() as i64;
    prop_oneof![
        (-hours..hours).prop_map(SignedDuration::from_nanos),
        (limit - 2..limit + 2).prop_map(SignedDuration::from_nanos),
    ]
}

/// Any whole quarter hour from UTC-12 to UTC+14.
fn offset() -> impl Strategy<Value = Offset> {
    (-48..=56_i32).prop_map(|quarters| Offset::from_seconds(quarters * 15 * 60).expect("in range"))
}

/// A result this app's own test gave.
#[derive(Debug, Clone, Copy)]
enum Own {
    Measured(u16),
    Failed,
}

/// Where mihomo reports the node: a static proxy is in `/proxies`, a provider's node only with
/// its provider.
#[derive(Debug, Clone, Copy)]
enum Listed {
    Proxies,
    Provider,
}

/// mihomo's proxy entry with one history record.
fn node(time: String, delay: u16) -> Proxy {
    Proxy {
        name: "node".into(),
        kind: ProxyKind::Vmess,
        alive: true,
        udp: true,
        history: vec![DelayRecord { time, delay }],
        extra: BTreeMap::new(),
        provider_name: None,
        now: None,
        all: Vec::new(),
        fixed: None,
        test_url: None,
        hidden: false,
        icon: None,
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: None,
        cases: 256,
        ..ProptestConfig::default()
    })]

    /// The proxy shows its own result while that is fresh, else mihomo's last record while that
    /// is fresh, wherever mihomo listed the node, else nothing.
    #[test]
    fn a_delay_counts_until_thirty_minutes_pass(
        now in timestamp(),
        own in proptest::option::of((
            age(),
            prop_oneof![(1..2000_u16).prop_map(Own::Measured), Just(Own::Failed)],
        )),
        history in proptest::option::of((age(), offset(), 0..2000_u16)),
        listed in prop_oneof![Just(Listed::Proxies), Just(Listed::Provider)],
    ) {
        let fresh = |age: SignedDuration| age < DELAY_FRESH_FOR;
        let reported = history.map(|(age, offset, delay)| {
            node((now - age).display_with_offset(offset).to_string(), delay)
        });
        let (proxies, provided) = match listed {
            Listed::Proxies => (reported, None),
            Listed::Provider => (None, reported),
        };
        let store = Store {
            proxies: proxies
                .into_iter()
                .map(|node| ("node".to_owned(), node))
                .collect(),
            proxy_providers: BTreeMap::from([(
                "sub".to_owned(),
                ProxyProvider {
                    name: "sub".into(),
                    vehicle: Vehicle::Http,
                    test_url: None,
                    updated_at: now.to_string(),
                    proxies: provided.into_iter().collect(),
                    subscription: None,
                },
            )]),
            delays: own
                .iter()
                .map(|(age, own)| {
                    let at = now - *age;
                    let entry = match *own {
                        Own::Measured(delay) => DelayEntry::Measured { delay, at },
                        Own::Failed => DelayEntry::Failed { at },
                    };
                    ("node".to_owned(), entry)
                })
                .collect::<HashMap<_, _>>(),
            ..Store::default()
        };
        let expected = own
            .filter(|(age, _)| fresh(*age))
            .map(|(_, own)| match own {
                Own::Measured(delay) => DelayState::Measured(delay),
                Own::Failed => DelayState::Failed,
            })
            .or_else(|| {
                history
                    .filter(|(age, _, _)| fresh(*age))
                    .map(|(_, _, delay)| match delay {
                        0 => DelayState::Failed,
                        delay => DelayState::Measured(delay),
                    })
            });
        prop_assert_eq!(store.delay("node", now), expected);
    }
}
