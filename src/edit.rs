//! 统一的编辑历史栈（撤销 / 重做）。
//!
//! 设计取舍：**快照式**而不是"反向操作式"。
//! 一次演练的事件数量是几十条量级，克隆一整条事件轨道的代价可以忽略，
//! 换来的是一个很难写错的保证：撤销一定回到编辑前的**等价状态**
//! （而不是"大概率等价，除非某个字段忘了反算"）。
//!
//! 记录里带了 `rehearsal_id`：切换演练之后旧记录不再适用，
//! 调用方据此清空历史（见 `AppState::load_rehearsal_into_player`）。
//!
//! 目前只有事件编辑（移动 / 删除）会写入历史；元素编辑尚未接入，
//! 但 [`EditRecord`] 的形状（before/after + 选中态）对元素同样适用。

use crate::timeline::TimelineEvent;

/// 一次可撤销的编辑。
#[derive(Clone, Debug, PartialEq)]
pub struct EditRecord {
    /// 人类可读的动作名，用于状态栏与「撤销 xxx」按钮。
    pub label: String,
    /// 这次编辑属于哪次演练；切到别的演练后不允许误撤销。
    pub rehearsal_id: String,
    /// 编辑前的完整事件序列（有序）。
    pub before: Vec<TimelineEvent>,
    /// 编辑后的完整事件序列（有序）。
    pub after: Vec<TimelineEvent>,
    /// 编辑前后选中的事件下标（`None` = 没有选中任何刻度）。
    pub selected_before: Option<usize>,
    pub selected_after: Option<usize>,
}

impl EditRecord {
    pub fn new(
        label: impl Into<String>,
        rehearsal_id: impl Into<String>,
        before: Vec<TimelineEvent>,
        after: Vec<TimelineEvent>,
        selected_before: Option<usize>,
        selected_after: Option<usize>,
    ) -> Self {
        Self {
            label: label.into(),
            rehearsal_id: rehearsal_id.into(),
            before,
            after,
            selected_before,
            selected_after,
        }
    }
}

/// 默认保留的撤销步数。
pub const DEFAULT_HISTORY_LIMIT: usize = 100;

/// 撤销 / 重做栈。
#[derive(Debug)]
pub struct History {
    undo: Vec<EditRecord>,
    redo: Vec<EditRecord>,
    limit: usize,
}

impl Default for History {
    fn default() -> Self {
        Self::new(DEFAULT_HISTORY_LIMIT)
    }
}

impl History {
    pub fn new(limit: usize) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            limit: limit.max(1),
        }
    }

    /// 记录一次新编辑：压入 undo 栈，并清空 redo 栈（标准编辑器语义）。
    pub fn push(&mut self, rec: EditRecord) {
        self.redo.clear();
        self.undo.push(rec);
        while self.undo.len() > self.limit {
            self.undo.remove(0);
        }
    }

    /// 弹出最近一次编辑（调用方负责把 `before` 应用回去）。
    pub fn undo(&mut self) -> Option<EditRecord> {
        let rec = self.undo.pop()?;
        self.redo.push(rec.clone());
        Some(rec)
    }

    /// 重做最近被撤销的编辑（调用方负责应用 `after`）。
    pub fn redo(&mut self) -> Option<EditRecord> {
        let rec = self.redo.pop()?;
        self.undo.push(rec.clone());
        Some(rec)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// 下一次撤销 / 重做的动作名（用于按钮文案）。
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|r| r.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|r| r.label.as_str())
    }

    /// `(可撤销步数, 可重做步数)`。
    pub fn depth(&self) -> (usize, usize) {
        (self.undo.len(), self.redo.len())
    }

    /// 清空（切换项目 / 重新录制 / 载入另一次演练时调用）。
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    /// 丢弃所有属于 `rehearsal_id` 之外的历史。
    pub fn retain_rehearsal(&mut self, rehearsal_id: &str) {
        self.undo.retain(|r| r.rehearsal_id == rehearsal_id);
        self.redo.retain(|r| r.rehearsal_id == rehearsal_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(id: &str, t: f64) -> TimelineEvent {
        TimelineEvent::Reveal {
            element_id: id.to_string(),
            t,
        }
    }

    fn record(before: Vec<TimelineEvent>, after: Vec<TimelineEvent>, label: &str) -> EditRecord {
        EditRecord::new(label, "r1", before, after, None, Some(0))
    }

    #[test]
    fn undo_redo_restores_exact_snapshots() {
        let mut h = History::new(10);
        let v0 = vec![ev("a", 1.0), ev("b", 2.0)];
        let v1 = vec![ev("a", 1.0), ev("b", 3.5)];
        h.push(record(v0.clone(), v1.clone(), "移动事件"));
        assert!(h.can_undo() && !h.can_redo());
        assert_eq!(h.undo_label(), Some("移动事件"));

        // 撤销 → 回到编辑前的等价状态（逐元素相等，不只是"看起来一样"）
        let u = h.undo().unwrap();
        assert_eq!(u.before, v0);
        assert_eq!(u.selected_before, None);
        assert!(h.can_redo() && !h.can_undo());

        // 重做 → 又回到编辑后的状态
        let r = h.redo().unwrap();
        assert_eq!(r.after, v1);
        assert_eq!(r.selected_after, Some(0));
        assert!(h.can_undo() && !h.can_redo());
    }

    #[test]
    fn new_edit_clears_redo_stack() {
        let mut h = History::new(10);
        h.push(record(vec![ev("a", 1.0)], vec![ev("a", 2.0)], "第一次"));
        h.undo();
        assert!(h.can_redo());
        h.push(record(vec![ev("a", 2.0)], vec![ev("a", 3.0)], "第二次"));
        assert!(!h.can_redo(), "新编辑之后旧的 redo 必须失效");
        assert_eq!(h.depth(), (1, 0));
    }

    #[test]
    fn history_is_bounded() {
        let mut h = History::new(3);
        for i in 0..5 {
            h.push(record(vec![ev("a", i as f64)], vec![ev("a", i as f64 + 1.0)], "编辑"));
        }
        assert_eq!(h.depth().0, 3);
        // 保留的是最近的 3 步
        assert_eq!(h.undo().unwrap().before, vec![ev("a", 4.0)]);
        // limit 至少为 1，避免 0 容量导致栈永远为空
        let mut h0 = History::new(0);
        h0.push(record(vec![], vec![ev("a", 1.0)], "x"));
        assert!(h0.can_undo());
    }

    #[test]
    fn empty_history_is_safe() {
        let mut h = History::default();
        assert!(h.undo().is_none());
        assert!(h.redo().is_none());
        assert_eq!(h.undo_label(), None);
        assert_eq!(h.depth(), (0, 0));
    }

    #[test]
    fn switching_rehearsal_drops_foreign_records() {
        let mut h = History::new(10);
        h.push(EditRecord::new("旧演练的编辑", "r1", vec![], vec![ev("a", 1.0)], None, None));
        h.push(EditRecord::new("新演练的编辑", "r2", vec![], vec![ev("b", 1.0)], None, None));
        h.retain_rehearsal("r2");
        assert_eq!(h.depth().0, 1);
        assert_eq!(h.undo_label(), Some("新演练的编辑"));
        h.clear();
        assert_eq!(h.depth(), (0, 0));
    }
}
