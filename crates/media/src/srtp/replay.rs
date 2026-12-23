/// Remembers the last packets, to accept each of them only once.
#[derive(Debug, Default)]
pub(super) struct ReplayWindow {
    /// One more than the highest index accepted. Zero before the first.
    next: u64,
    /// Bit `n` is set when the index `next - 1 - n` was accepted.
    seen: u128,
}

impl ReplayWindow {
    const SIZE: u64 = u128::BITS as u64;

    pub fn highest(&self) -> Option<u64> {
        self.next.checked_sub(1)
    }

    /// Whether `index` was never accepted. What is too old to be known counts
    /// as already seen.
    pub fn is_new(&self, index: u64) -> bool {
        match (self.next.checked_sub(1)).and_then(|highest| highest.checked_sub(index)) {
            None => true,
            Some(age) => age < Self::SIZE && self.seen & (1 << age) == 0,
        }
    }

    pub fn accept(&mut self, index: u64) {
        let age = match self.highest() {
            Some(highest) if index <= highest => highest - index,
            highest => {
                let advance = highest.map_or(Self::SIZE, |highest| index - highest);
                self.seen = u32::try_from(advance)
                    .ok()
                    .and_then(|advance| self.seen.checked_shl(advance))
                    .unwrap_or(0);
                self.next = index + 1;
                0
            }
        };
        if age < Self::SIZE {
            self.seen |= 1 << age;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_packet_is_accepted_once() {
        let mut window = ReplayWindow::default();
        for index in [10, 12, 11, 300, 299, 173] {
            assert!(window.is_new(index), "{index}");
            window.accept(index);
            assert!(!window.is_new(index), "{index}");
        }
        assert_eq!(window.highest(), Some(300));
        // Still in the window, but never received.
        assert!(window.is_new(200));
        // Too old to tell.
        assert!(!window.is_new(172));
        assert!(!window.is_new(12));
    }
}
