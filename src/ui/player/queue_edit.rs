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
        let previous = self.state.queue.clone();
        let Some((track, keep_position)) = edit(&mut self.state.queue, self.state.track, action)
        else {
            return;
        };
        if self.engine.is_some() && !self.send_queue() {
            self.state.queue = previous;
            return;
        }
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
