use std::path::PathBuf;

use super::Player;

pub(super) enum Edit {
    Append(Vec<PathBuf>),
    Next(Vec<PathBuf>),
    Move { from: usize, to: usize },
    Remove(usize),
    Clear,
}

fn edit(queue: &mut Vec<PathBuf>, active: usize, action: Edit) -> Option<(usize, bool)> {
    let result = match action {
        Edit::Append(paths) => {
            queue.extend(paths);
            (active, true)
        }
        Edit::Next(paths) => {
            let index = (active + 1).min(queue.len());
            queue.splice(index..index, paths);
            (active, true)
        }
        Edit::Move { from, to } if from < queue.len() && to < queue.len() && from != to => {
            let track = queue.remove(from);
            queue.insert(to, track);
            let active = if active == from {
                to
            } else if from < active && active <= to {
                active - 1
            } else if to <= active && active < from {
                active + 1
            } else {
                active
            };
            (active, true)
        }
        Edit::Remove(index) if index < queue.len() => {
            queue.remove(index);
            (
                active
                    .saturating_sub(usize::from(index < active))
                    .min(queue.len().saturating_sub(1)),
                index != active,
            )
        }
        Edit::Clear => {
            queue.clear();
            (0, false)
        }
        _ => return None,
    };
    Some(result)
}

impl Player {
    pub(super) fn edit_queue(&mut self, action: Edit) {
        let mut order = self.shuffle_order.clone();
        let mut history = self.shuffle_history.clone();
        let mut next = None;
        if self.state.shuffle {
            let count = self.state.queue.len();
            if order.len() != count {
                order = (0..count).collect();
            }
            match &action {
                Edit::Move { from, to } => {
                    if let (Some(from), Some(to)) = (
                        order.iter().position(|index| index == from),
                        order.iter().position(|index| index == to),
                    ) {
                        let track = order.remove(from);
                        order.insert(to, track);
                        self.set_queue_order(order, self.state.queue_start);
                    }
                    return;
                }
                Edit::Append(paths) => order.extend(count..count + paths.len()),
                Edit::Next(paths) => {
                    let insert = (self.state.track + 1).min(count);
                    let at = order
                        .iter()
                        .position(|&index| index == self.state.track)
                        .map_or(0, |index| index + 1);
                    for index in order.iter_mut().chain(&mut history) {
                        if *index >= insert {
                            *index += paths.len();
                        }
                    }
                    order.splice(at..at, insert..insert + paths.len());
                }
                Edit::Remove(removed) => {
                    if *removed == self.state.track {
                        let at = order.iter().position(|index| index == removed).unwrap_or(0);
                        next = Some(at);
                    }
                    order.retain(|index| index != removed);
                    history.retain(|index| index != removed);
                    for index in order.iter_mut().chain(&mut history) {
                        *index -= usize::from(*index > *removed);
                    }
                }
                Edit::Clear => {
                    order.clear();
                    history.clear();
                }
            }
        }
        let mut queue = self.state.queue.clone();
        let mut active = self.state.track;
        let mut action = action;
        if !self.state.shuffle && self.state.queue_start > 0 {
            let start = self.state.queue_start;
            let count = queue.len();
            let row = |index| {
                if index < count {
                    (index + count - start) % count
                } else {
                    index
                }
            };
            queue.rotate_left(start);
            active = row(active);
            action = match action {
                Edit::Move { from, to } => Edit::Move {
                    from: row(from),
                    to: row(to),
                },
                Edit::Remove(index) => Edit::Remove(row(index)),
                other => other,
            };
        }
        let Some((track, keep_position)) = edit(&mut queue, active, action) else {
            return;
        };
        let track = next
            .and_then(|at| order.get(at.min(order.len().saturating_sub(1))))
            .copied()
            .unwrap_or(track);
        let previous = std::mem::replace(&mut self.state.queue, queue);
        if !self.send_queue(order, 0) {
            self.state.queue = previous;
            return;
        }
        self.shuffle_history = history;
        let paused = !self.playing;
        let position = if keep_position {
            self.state.position
        } else {
            0.0
        };
        self.state.track = track;
        self.state.position = position;
        self.loaded = false;
        self.dirty = true;
        self.catalog_version = self.catalog_version.wrapping_add(1);
        if !keep_position {
            self.total = 0.0;
            self.ended = false;
        }
        if self.state.queue.is_empty() {
            self.wave_session.deactivate();
            self.playing = false;
            self.track_error = false;
            self.recent_track = None;
            self.apply_track_gain(0);
        } else {
            self.cue(track, position, paused);
        }
    }
}

#[cfg(test)]
#[test]
fn queue_edits_preserve_the_current_occurrence_and_insert_in_order() {
    let mut queue: Vec<_> = ["a", "b", "a", "c"]
        .into_iter()
        .map(PathBuf::from)
        .collect();
    assert_eq!(
        edit(&mut queue, 2, Edit::Move { from: 0, to: 3 }),
        Some((1, true))
    );
    assert_eq!(
        edit(&mut queue, 1, Edit::Next(vec!["d".into(), "e".into()])),
        Some((1, true))
    );
    assert_eq!(queue, ["b", "a", "d", "e", "c", "a"].map(PathBuf::from));
    assert_eq!(edit(&mut queue, 1, Edit::Remove(1)), Some((1, false)));
    assert_eq!(queue[1], PathBuf::from("d"));
}

#[cfg(test)]
#[test]
fn editing_a_rotated_queue_uses_the_visible_row_order() {
    let mut player = Player::with_state(Default::default());
    player.state.queue = ["a", "b", "c", "d"].map(PathBuf::from).to_vec();
    player.state.queue_start = 2;
    player.state.track = 3;
    player.state.position = 1.5;
    player.edit_queue(Edit::Move { from: 0, to: 3 });
    assert_eq!(
        player.queue_paths(),
        ["c", "a", "d", "b"].map(PathBuf::from)
    );
    assert_eq!(player.state.queue[player.state.track], PathBuf::from("d"));
    assert_eq!(player.state.position, 1.5);
}
