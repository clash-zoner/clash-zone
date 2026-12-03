//! Where a profile sits in the list, and where a drag or a "move" puts it.

use zone_core::ProfileId;

/// `order` with `moved` taken out and put in the place `onto` holds: after `onto` when it was
/// dragged down the list, before it when dragged up. An id that is not in the list changes nothing.
pub fn moved(order: &[ProfileId], moved: &ProfileId, onto: &ProfileId) -> Vec<ProfileId> {
    let position = |id: &ProfileId| order.iter().position(|known| known == id);
    match (position(moved), position(onto)) {
        (Some(from), Some(to)) => {
            let mut next = order.to_vec();
            let id = next.remove(from);
            next.insert(to, id);
            next
        }
        (None, _) | (_, None) => order.to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(names: &[&str]) -> Vec<ProfileId> {
        names
            .iter()
            .map(|name| name.parse().expect("a valid id"))
            .collect()
    }

    #[test]
    fn a_card_takes_the_place_of_the_one_it_is_dropped_on() {
        let order = ids(&["a", "b", "c", "d"]);
        let id = |name: &str| name.parse::<ProfileId>().expect("a valid id");
        assert_eq!(
            [
                moved(&order, &id("a"), &id("c")),
                moved(&order, &id("d"), &id("b")),
                moved(&order, &id("b"), &id("a")),
                moved(&order, &id("b"), &id("b")),
                moved(&order, &id("x"), &id("b")),
                moved(&order, &id("b"), &id("x")),
            ],
            [
                ids(&["b", "c", "a", "d"]),
                ids(&["a", "d", "b", "c"]),
                ids(&["b", "a", "c", "d"]),
                order.clone(),
                order.clone(),
                order,
            ]
        );
    }
}
