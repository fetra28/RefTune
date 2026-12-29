use crate::models::{RepeatMode, Track};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};

#[derive(Debug, Clone)]
struct Entry {
    track: Track,
    /// Urutan asli sebelum diacak, dipakai saat shuffle dimatikan.
    order: usize,
}

/// Antrean pemutaran: lagu yang sudah lewat, lagu sekarang, dan lagu berikutnya.
#[derive(Debug, Clone, Default)]
pub struct Queue {
    entries: Vec<Entry>,
    pos: usize,
    shuffle: bool,
    pub repeat: RepeatMode,
}

impl Queue {
    pub fn set(&mut self, tracks: Vec<Track>, start: usize) {
        self.entries = tracks.into_iter().enumerate().map(|(order, track)| Entry { track, order }).collect();
        self.pos = start.min(self.entries.len().saturating_sub(1));
        if self.shuffle && !self.entries.is_empty() {
            // Lagu yang dipilih diputar dulu, lalu semua sisanya diacak.
            self.entries.swap(0, self.pos);
            self.pos = 0;
            self.shuffle_upcoming();
        }
    }

    pub fn current(&self) -> Option<&Track> {
        self.entries.get(self.pos).map(|e| &e.track)
    }

    pub fn upcoming(&self) -> impl Iterator<Item = &Track> {
        self.entries.iter().skip(self.pos + 1).map(|e| &e.track)
    }

    pub fn contains(&self, video_id: &str) -> bool {
        self.entries.iter().any(|e| e.track.video_id == video_id)
    }

    pub fn push(&mut self, tracks: impl IntoIterator<Item = Track>) {
        let next = self.entries.iter().map(|e| e.order + 1).max().unwrap_or(0);
        self.entries.extend(tracks.into_iter().enumerate().map(|(i, track)| Entry { track, order: next + i }));
    }

    pub fn play_next(&mut self, track: Track) {
        // Urutan asli yang sama dengan lagu sekarang membuatnya tetap di depan setelah shuffle dimatikan.
        let order = self.entries.get(self.pos).map_or(0, |e| e.order);
        self.entries.insert((self.pos + 1).min(self.entries.len()), Entry { track, order });
    }

    /// `index` dihitung dari lagu berikutnya (0 = tepat setelah lagu sekarang).
    pub fn remove_upcoming(&mut self, index: usize) -> Option<Track> {
        let i = self.pos + 1 + index;
        (i < self.entries.len()).then(|| self.entries.remove(i).track)
    }

    pub fn move_upcoming(&mut self, from: usize, to: usize) {
        let base = self.pos + 1;
        if base + from.max(to) < self.entries.len() {
            let entry = self.entries.remove(base + from);
            self.entries.insert(base + to, entry);
            if !self.shuffle {
                self.renumber();
            }
        }
    }

    pub fn clear_upcoming(&mut self) {
        self.entries.truncate(self.pos + 1);
    }

    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    pub fn set_shuffle(&mut self, on: bool) {
        if on == self.shuffle {
            return;
        }
        self.shuffle = on;
        if on {
            self.renumber();
            self.shuffle_upcoming();
        } else if let Some(rest) = self.entries.get_mut(self.pos + 1..) {
            rest.sort_by_key(|e| e.order);
        }
    }

    fn renumber(&mut self) {
        self.entries.iter_mut().enumerate().for_each(|(i, e)| e.order = i);
    }

    fn shuffle_upcoming(&mut self) {
        let start = self.pos + 1;
        for i in (start + 1..self.entries.len()).rev() {
            let random = RandomState::new().build_hasher().finish() as usize;
            self.entries.swap(i, start + random % (i - start + 1));
        }
    }

    /// Posisi setelah lagu sekarang. `auto` = lagu habis sendiri, bukan karena tombol Next.
    fn next_pos(&self, auto: bool) -> Option<usize> {
        if self.entries.is_empty() {
            None
        } else if auto && self.repeat == RepeatMode::One {
            Some(self.pos)
        } else if self.pos + 1 < self.entries.len() {
            Some(self.pos + 1)
        } else {
            (self.repeat == RepeatMode::All).then_some(0)
        }
    }

    pub fn peek_next(&self, auto: bool) -> Option<&Track> {
        self.next_pos(auto).map(|i| &self.entries[i].track)
    }

    pub fn advance(&mut self, auto: bool) -> Option<&Track> {
        self.pos = self.next_pos(auto)?;
        self.current()
    }

    /// Langsung ke salah satu lagu berikutnya; yang dilewati menjadi riwayat antrean.
    pub fn jump_upcoming(&mut self, index: usize) -> Option<&Track> {
        let i = self.pos + 1 + index;
        if i >= self.entries.len() {
            return None;
        }
        self.pos = i;
        self.current()
    }

    pub fn previous(&mut self) -> Option<&Track> {
        self.pos = self.pos.checked_sub(1)?;
        self.current()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(ids: &str) -> Queue {
        let mut q = Queue::default();
        q.set(ids.chars().map(|c| Track::placeholder(&c.to_string())).collect(), 0);
        q
    }

    fn rest(q: &Queue) -> String {
        q.upcoming().map(|t| t.video_id.as_str()).collect()
    }

    #[test]
    fn repeat_one_repeats_only_when_the_song_ends_by_itself() {
        let mut q = queue("abc");
        q.repeat = RepeatMode::One;
        assert_eq!(q.advance(true).unwrap().video_id, "a");
        assert_eq!(q.advance(false).unwrap().video_id, "b");
    }

    #[test]
    fn queue_ends_unless_repeat_all() {
        let mut q = queue("ab");
        q.advance(true);
        assert!(q.peek_next(true).is_none());
        assert!(q.advance(true).is_none());
        assert_eq!(q.current().unwrap().video_id, "b");
        q.repeat = RepeatMode::All;
        assert_eq!(q.advance(true).unwrap().video_id, "a");
        assert!(q.previous().is_none());
    }

    #[test]
    fn shuffle_plays_every_song_once_and_can_be_undone() {
        let ids: String = ('a'..='z').collect();
        let mut q = queue(&ids);
        q.set_shuffle(true);
        assert_eq!(q.current().unwrap().video_id, "a");
        assert_ne!(rest(&q), ids[1..]);
        let mut sorted: Vec<char> = rest(&q).chars().collect();
        sorted.sort();
        assert_eq!(sorted.into_iter().collect::<String>(), ids[1..]);
        q.play_next(Track::placeholder("!"));
        q.set_shuffle(false);
        assert_eq!(rest(&q), format!("!{}", &ids[1..]));
    }

    #[test]
    fn shuffled_set_keeps_the_chosen_song_first() {
        let mut q = Queue::default();
        q.set_shuffle(true);
        q.set("abcdef".chars().map(|c| Track::placeholder(&c.to_string())).collect(), 3);
        assert_eq!(q.current().unwrap().video_id, "d");
        assert_eq!(q.upcoming().count(), 5);
        q.set(vec![], 0);
        assert!(q.current().is_none() && q.advance(true).is_none());
    }

    #[test]
    fn upcoming_can_be_edited() {
        let mut q = queue("abcd");
        q.move_upcoming(2, 0);
        assert_eq!(rest(&q), "dbc");
        assert_eq!(q.remove_upcoming(1).unwrap().video_id, "b");
        assert!(q.remove_upcoming(9).is_none());
        q.push([Track::placeholder("e")]);
        assert_eq!(rest(&q), "dce");
        assert_eq!(q.jump_upcoming(1).unwrap().video_id, "c");
        assert!(q.jump_upcoming(1).is_none());
        assert_eq!(rest(&q), "e");
        q.clear_upcoming();
        assert_eq!(rest(&q), "");
    }
}
