//! 前进、后退：跳转前记下所在位置，像浏览器一样。只在内存里，换书时清空。

/// 每个方向最多记这么多步。
const LIMIT: usize = 100;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct History {
    back: Vec<usize>,
    forward: Vec<usize>,
}

impl History {
    /// 即将从 `from` 跳走：记入后退列表，清空前进列表。
    pub fn record(&mut self, from: usize) {
        if self.back.last() != Some(&from) {
            self.back.push(from);
            if self.back.len() > LIMIT {
                self.back.remove(0);
            }
        }
        self.forward.clear();
    }

    /// 后退：返回要去的位置，并把当前位置记入前进列表。
    pub fn back(&mut self, current: usize) -> Option<usize> {
        let target = self.back.pop()?;
        self.forward.push(current);
        Some(target)
    }

    /// 前进：返回要去的位置，并把当前位置记入后退列表。
    pub fn forward(&mut self, current: usize) -> Option<usize> {
        let target = self.forward.pop()?;
        self.back.push(current);
        Some(target)
    }

    pub fn can_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub fn clear(&mut self) {
        self.back.clear();
        self.forward.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::History;

    #[test]
    fn back_and_forward_like_a_browser() {
        let mut h = History::default();
        h.record(10); // 10 → 20
        h.record(20); // 20 → 30
        assert_eq!(h.back(30), Some(20));
        assert_eq!(h.back(20), Some(10));
        assert_eq!(h.back(10), None);
        assert_eq!(h.forward(10), Some(20));
        assert!(h.can_forward());
        h.record(20); // 新的跳转清空前进列表
        assert!(!h.can_forward());
        assert_eq!(h.back(99), Some(20));
    }

    #[test]
    fn repeated_position_is_recorded_once() {
        let mut h = History::default();
        h.record(5);
        h.record(5);
        assert_eq!(h.back(7), Some(5));
        assert_eq!(h.back(5), None);
    }
}
