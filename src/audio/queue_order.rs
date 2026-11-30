use std::hash::{BuildHasher, RandomState};

/// Put the chosen track first and shuffle every other entry.
pub fn shuffled_queue(count: usize, current: Option<usize>) -> Vec<usize> {
    let mut order: Vec<_> = (0..count).collect();
    let start = if let Some(index) = current.filter(|&index| index < count) {
        order.swap(0, index);
        1
    } else {
        0
    };
    shuffle(&mut order[start..]);
    order
}

pub fn shuffled_round(count: usize, last: usize) -> Vec<usize> {
    let mut order = shuffled_queue(count, None);
    if count > 1 && order[0] == last {
        order.swap(0, 1);
    }
    order
}

fn shuffle(indices: &mut [usize]) {
    let random = RandomState::new();
    for i in (1..indices.len()).rev() {
        let pick = ((u128::from(random.hash_one(i)) * (i as u128 + 1)) >> 64) as usize;
        indices.swap(i, pick);
    }
}

pub(super) fn is_permutation(order: &[usize], count: usize) -> bool {
    if order.len() != count {
        return false;
    }
    let mut used = vec![false; count];
    order.iter().all(|&index| {
        used.get_mut(index)
            .is_some_and(|used| !std::mem::replace(used, true))
    })
}

#[cfg(test)]
#[test]
fn shuffle_puts_selected_occurrence_first_and_keeps_every_entry() {
    for count in [0, 1, 2, 32] {
        let selected = count / 2;
        let order = shuffled_queue(count, Some(selected));
        assert!(is_permutation(&order, count));
        if count > 0 {
            assert_eq!(order[0], selected);
        }
        let round = shuffled_round(count, 0);
        assert!(is_permutation(&round, count));
        if count > 1 {
            assert_ne!(round[0], 0);
        }
    }
    assert!(!is_permutation(&[0, 0], 2));
}
