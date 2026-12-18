use serde::{Deserialize, Serialize};

use super::{format_unix_time, now_unix, stroke::Stroke, PageId, SectionId};
use crate::timeline::{sort_events, TimelineEvent};

/// 一次演练的音频引用。V1 只支持单轨麦克风录音。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioRef {
    /// 相对 `<rehearsal>/` 的文件名，固定为 `audio.wav`。
    pub file: String,
    pub sample_rate: u32,
    pub channels: u16,
    /// 实际写入 WAV 的采样帧数（用于校验 duration，容忍浮点误差）。
    #[serde(default)]
    pub frames: u64,
    /// V1 恒为 `"mic"`。为将来的 `"system"` / 多轨预留（见 README 扩展点）。
    #[serde(default = "default_source")]
    pub source: String,
}

fn default_source() -> String {
    "mic".to_string()
}

/// Final state of the optional camera media written beside `rehearsal.json`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraFileStatus {
    Complete,
    Capturing,
    /// Capture stopped by the user; the available frames remain playable.
    Stopped,
    /// Capture ended after a device/stream error; the partial recording remains playable.
    Partial,
    /// The process ended before the camera manifest was finalized.
    #[default]
    Interrupted,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VideoRef {
    /// Relative path inside this rehearsal directory.
    pub file: String,
    #[serde(default)]
    pub frame_count: u64,
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub dropped_frames: u64,
    #[serde(default)]
    pub status: CameraFileStatus,
    #[serde(default)]
    pub error: Option<String>,
}

impl AudioRef {
    pub fn mic(sample_rate: u32, channels: u16, frames: u64) -> Self {
        Self {
            file: "audio.wav".to_string(),
            sample_rate,
            channels,
            frames,
            source: default_source(),
        }
    }

    pub fn duration(&self) -> f64 {
        if self.sample_rate == 0 || self.channels == 0 {
            return 0.0;
        }
        self.frames as f64 / (self.sample_rate as f64 * self.channels as f64)
    }
}

/// 一次完整的演练（SPEC §13）。这是一等对象，不是一段视频。
///
/// 讲稿锚点（`ScriptMark`）直接存在 [`Rehearsal::events`] 里，通过
/// [`Rehearsal::section_reveal_time`] 反查，避免同一份数据存两遍。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rehearsal {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub created_at_unix: u64,
    /// 录音总时长（秒）。没有音频时也要有值，时间轴依赖它。
    pub duration: f64,
    /// 录制开始时停留在哪一页。
    pub start_page_id: PageId,
    #[serde(default)]
    pub audio: Option<AudioRef>,
    /// Optional camera media. Older rehearsal files omit it and stay valid.
    #[serde(default)]
    pub video: Option<VideoRef>,
    /// 时间轴事件，按 `t` 升序。
    #[serde(default)]
    pub events: Vec<TimelineEvent>,
    #[serde(default)]
    pub strokes: Vec<Stroke>,
}

impl Rehearsal {
    pub fn new(id: impl Into<String>, name: impl Into<String>, start_page_id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            created_at_unix: now_unix(),
            duration: 0.0,
            start_page_id: start_page_id.into(),
            audio: None,
            video: None,
            events: Vec::new(),
            strokes: Vec::new(),
        }
    }

    /// 插入一个事件并保持按时间有序（允许乱序插入）。
    pub fn push_event(&mut self, event: TimelineEvent) {
        self.events.push(event);
        sort_events(&mut self.events);
    }

    /// 把第 `index` 个事件移动到 `new_t`，并保持事件数组按时间有序。
    ///
    /// 返回该事件**移动后的新下标**：排序会改变下标，UI 的选中态必须跟着走，
    /// 否则下一次拖动会拖到别的刻度上。
    ///
    /// 实现是"摘出来 → 按 (时间, 类型次序) 插回去"，而不是整表重排序：
    /// 稳定排序在面对 `(t, 类型)` 完全相同的多个事件时只保证相对顺序，
    /// 无法反查"我拖的那个现在在哪"。插入规则固定为
    /// "新的 (时间, 类型次序) 相同的事件排在已有事件之后"。
    pub fn move_event(&mut self, index: usize, new_t: f64) -> usize {
        if index >= self.events.len() {
            return index;
        }
        let mut ev = self.events.remove(index);
        ev.set_time(new_t);
        let rank = ev.tie_break_rank();
        let pos = self
            .events
            .iter()
            .position(|e| e.time() > new_t || (e.time() == new_t && e.tie_break_rank() > rank))
            .unwrap_or(self.events.len());
        self.events.insert(pos, ev);
        pos
    }

    /// 把所有 `t >= after_t` 的事件平移 `delta` 秒（用于 Punch-in 替换音频后
    /// 保持事件与声音同步）。返回受影响的事件数量。
    pub fn shift_events_after(&mut self, after_t: f64, delta: f64) -> usize {
        if delta == 0.0 {
            return 0;
        }
        let mut count = 0;
        for ev in &mut self.events {
            if ev.time() >= after_t {
                ev.set_time(ev.time() + delta);
                count += 1;
            }
        }
        if count > 0 {
            sort_events(&mut self.events);
        }
        count
    }

    /// 删除第 `index` 个事件并返回它；越界返回 `None`。
    ///
    /// 删除 `Reveal` 之后元素在回放里就不会再出现——因为"什么时候出现"
    /// 唯一地由事件序列决定，没有第二份可见性数据需要同步。
    pub fn remove_event(&mut self, index: usize) -> Option<TimelineEvent> {
        if index >= self.events.len() {
            return None;
        }
        Some(self.events.remove(index))
    }

    /// 同一页面上的笔迹。
    pub fn strokes_on<'a>(&'a self, page_id: &'a str) -> impl Iterator<Item = &'a Stroke> + 'a {
        self.strokes.iter().filter(move |s| s.page_id == page_id)
    }

    /// 某个讲稿段落第一次被讲到的时刻。
    pub fn section_reveal_time(&self, section_id: &str) -> Option<f64> {
        self.events
            .iter()
            .filter_map(|e| match e {
                TimelineEvent::ScriptMark { section_id: sid, t } if sid == section_id => Some(*t),
                _ => None,
            })
            .next()
    }

    /// 元素第一次出现的时刻。
    pub fn element_reveal_time(&self, element_id: &str) -> Option<f64> {
        self.events
            .iter()
            .filter_map(|e| match e {
                TimelineEvent::Reveal { element_id: eid, t } if eid == element_id => Some(*t),
                _ => None,
            })
            .next()
    }

    /// 所有讲稿锚点（按时间）。
    pub fn script_anchors(&self) -> Vec<(SectionId, f64)> {
        self.events
            .iter()
            .filter_map(|e| match e {
                TimelineEvent::ScriptMark { section_id, t } => Some((section_id.clone(), *t)),
                _ => None,
            })
            .collect()
    }

    pub fn created_at_display(&self) -> String {
        format_unix_time(self.created_at_unix)
    }

    /// 清空旧的讲稿锚点后写入新的（重新录制时用）。
    pub fn set_section_marks(&mut self, marks: &[(SectionId, f64)]) {
        self.events.retain(|e| !matches!(e, TimelineEvent::ScriptMark { .. }));
        for (id, t) in marks {
            self.events.push(TimelineEvent::ScriptMark {
                section_id: id.clone(),
                t: *t,
            });
        }
        sort_events(&mut self.events);
    }
}

/// `project.json` 里保存的演练**元信息**（不包含事件与笔迹，那些在
/// `rehearsals/<id>/rehearsal.json`）。这样项目文件不会随录制次数膨胀。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RehearsalMeta {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub created_at_unix: u64,
    pub duration: f64,
    #[serde(default)]
    pub has_audio: bool,
    #[serde(default)]
    pub event_count: usize,
    #[serde(default)]
    pub stroke_count: usize,
}

/// Read-only comparison values for one script section in one rehearsal.
/// `None` values are intentional: they distinguish an unmarked section from a zero-second one.
#[derive(Clone, Debug, PartialEq)]
pub struct SectionRunComparison {
    pub rehearsal_id: String,
    pub rehearsal_name: String,
    pub total_duration: f64,
    pub marked: bool,
    pub start: Option<f64>,
    pub duration: Option<f64>,
    /// Reveal/Hide event times relative to this section's ScriptMark.
    pub reveal_hide: Vec<(String, f64)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SectionComparison {
    pub section_id: String,
    pub section_text: String,
    pub runs: Vec<SectionRunComparison>,
}

/// Align multiple rehearsal snapshots against the project's stable ScriptSection IDs.
/// This function only borrows its inputs and never edits rehearsal data.
pub fn compare_script_sections(
    sections: &[super::script::ScriptSection],
    rehearsals: &[Rehearsal],
) -> Vec<SectionComparison> {
    use crate::timeline::TimelineEvent;

    sections
        .iter()
        .enumerate()
        .map(|(section_index, section)| {
            let mut runs = Vec::with_capacity(rehearsals.len());
            for rehearsal in rehearsals {
                let anchors = rehearsal.script_anchors();
                let start = anchors
                    .iter()
                    .find_map(|(id, t)| (id == &section.id).then_some(*t));
                let next_start = start.and_then(|start_t| {
                    sections[section_index + 1..].iter().find_map(|next| {
                        anchors.iter().find_map(|(id, t)| {
                            (id == &next.id && *t >= start_t).then_some(*t)
                        })
                    })
                });
                let end = next_start.unwrap_or(rehearsal.duration);
                let mut reveal_hide = Vec::new();
                if let Some(start_t) = start {
                    for event in &rehearsal.events {
                        let (label, t) = match event {
                            TimelineEvent::Reveal { element_id, t } => (format!("Reveal {element_id}"), *t),
                            TimelineEvent::Hide { element_id, t } => (format!("Hide {element_id}"), *t),
                            _ => continue,
                        };
                        if t >= start_t && t < end {
                            reveal_hide.push((label, t - start_t));
                        }
                    }
                }
                runs.push(SectionRunComparison {
                    rehearsal_id: rehearsal.id.clone(),
                    rehearsal_name: rehearsal.name.clone(),
                    total_duration: rehearsal.duration,
                    marked: start.is_some(),
                    start,
                    duration: start.map(|t| (end - t).max(0.0)),
                    reveal_hide,
                });
            }
            SectionComparison {
                section_id: section.id.clone(),
                section_text: section.full.clone(),
                runs,
            }
        })
        .collect()
}

impl RehearsalMeta {
    pub fn from_rehearsal(r: &Rehearsal) -> Self {
        Self {
            id: r.id.clone(),
            name: r.name.clone(),
            created_at_unix: r.created_at_unix,
            duration: r.duration,
            has_audio: r.audio.is_some(),
            event_count: r.events.len(),
            stroke_count: r.strokes.len(),
        }
    }

    pub fn created_at_display(&self) -> String {
        format_unix_time(self.created_at_unix)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Stroke;

    #[test]
    fn audio_duration_is_frames_over_rate_times_channels() {
        let a = AudioRef::mic(48_000, 2, 48_000 * 2 * 3);
        assert_eq!(a.duration(), 3.0);
        assert_eq!(AudioRef::mic(0, 0, 10).duration(), 0.0);
    }

    #[test]
    fn script_marks_are_derived_from_events() {
        let mut r = Rehearsal::new("r1", "第一次演练", "p1");
        r.push_event(TimelineEvent::ScriptMark {
            section_id: "s2".into(),
            t: 8.5,
        });
        r.push_event(TimelineEvent::Reveal {
            element_id: "el1".into(),
            t: 4.0,
        });
        r.push_event(TimelineEvent::ScriptMark {
            section_id: "s1".into(),
            t: 0.0,
        });
        // 事件已被排序
        assert_eq!(r.events[0].time(), 0.0);
        assert_eq!(r.section_reveal_time("s2"), Some(8.5));
        assert_eq!(r.section_reveal_time("s9"), None);
        assert_eq!(r.element_reveal_time("el1"), Some(4.0));
        assert_eq!(r.script_anchors().len(), 2);
        // 重写锚点会替换掉旧的
        r.set_section_marks(&[("s1".into(), 0.0), ("s3".into(), 12.0)]);
        assert_eq!(r.script_anchors().len(), 2);
        assert_eq!(r.section_reveal_time("s2"), None);
        assert_eq!(r.section_reveal_time("s3"), Some(12.0));
    }

    // ---------- 时间轴事件编辑（移动 / 删除） ----------

    fn editing_rehearsal() -> Rehearsal {
        let mut r = Rehearsal::new("r1", "演练", "p1");
        r.duration = 40.0;
        for (id, t) in [("a", 2.0), ("b", 8.0), ("c", 20.0)] {
            r.push_event(TimelineEvent::Reveal {
                element_id: id.to_string(),
                t,
            });
        }
        r
    }

    fn reveal_times(r: &Rehearsal) -> Vec<(String, f64)> {
        r.events
            .iter()
            .map(|e| match e {
                TimelineEvent::Reveal { element_id, t } => (element_id.clone(), *t),
                other => (other.kind_str().to_string(), other.time()),
            })
            .collect()
    }

    #[test]
    fn move_event_keeps_sorted_and_returns_new_index() {
        let mut r = editing_rehearsal();
        // 把第 0 个（a @2.0）拖到 25.0 → 应该排到最后，新下标是 2
        let new_index = r.move_event(0, 25.0);
        assert_eq!(new_index, 2);
        assert!(crate::timeline::is_sorted(&r.events));
        assert_eq!(
            reveal_times(&r),
            vec![
                ("b".to_string(), 8.0),
                ("c".to_string(), 20.0),
                ("a".to_string(), 25.0),
            ]
        );
        // 再拖到最前面
        let new_index = r.move_event(2, 0.5);
        assert_eq!(new_index, 0);
        assert!(crate::timeline::is_sorted(&r.events));
        assert_eq!(reveal_times(&r)[0], ("a".to_string(), 0.5));
    }

    #[test]
    fn move_event_is_stable_for_equal_keys() {
        let mut r = Rehearsal::new("r1", "演练", "p1");
        // 同一时刻的 Reveal / Hide：类型次序仍然是 出现 → 消失
        r.push_event(TimelineEvent::Reveal {
            element_id: "a".into(),
            t: 1.0,
        });
        r.push_event(TimelineEvent::Hide {
            element_id: "a".into(),
            t: 1.0,
        });
        r.push_event(TimelineEvent::Reveal {
            element_id: "b".into(),
            t: 5.0,
        });
        // 把 b 拖到 a 所在的 t=1.0：同 (t, 次序) 的排在已有的 Reveal 之后，
        // 但仍要排在同 t 的 Hide 之前（否则"先出现再消失"会变成"先消失再出现"）
        let idx = r.move_event(2, 1.0);
        assert_eq!(idx, 1);
        assert!(crate::timeline::is_sorted(&r.events));
        let kinds: Vec<&str> = r.events.iter().map(|e| e.kind_str()).collect();
        assert_eq!(kinds, vec!["reveal", "reveal", "hide"]);
        match &r.events[1] {
            TimelineEvent::Reveal { element_id, t } => {
                assert_eq!(element_id, "b");
                assert_eq!(*t, 1.0);
            }
            other => panic!("期望 Reveal，实际 {other:?}"),
        }
        // 越界下标不会 panic，原样返回
        assert_eq!(r.move_event(99, 3.0), 99);
    }

    #[test]
    fn remove_event_deletes_only_that_event() {
        let mut r = editing_rehearsal();
        let removed = r.remove_event(1).expect("下标 1 应该存在");
        assert_eq!(removed.time(), 8.0);
        assert!(matches!(removed, TimelineEvent::Reveal { element_id, .. } if element_id == "b"));
        assert_eq!(r.events.len(), 2);
        assert_eq!(r.element_reveal_time("b"), None);
        assert_eq!(r.element_reveal_time("a"), Some(2.0));
        assert_eq!(r.element_reveal_time("c"), Some(20.0));
        // 越界安全
        assert!(r.remove_event(9).is_none());
        assert_eq!(r.events.len(), 2);
    }

    #[test]
    fn shift_events_after_shifts_all_later_events() {
        let mut r = editing_rehearsal();
        // 把 @8.0 之后的所有事件平移 +3s（假设新录音比原段长 3s）
        let n = r.shift_events_after(8.0, 3.0);
        assert_eq!(n, 2); // b @8.0 不动，c @20.0 → 23.0
        assert!(crate::timeline::is_sorted(&r.events));
        let times: Vec<f64> = r.events.iter().map(|e| e.time()).collect();
        assert_eq!(times, vec![2.0, 8.0, 23.0]);
    }

    #[test]
    fn shift_events_after_handles_zero_delta() {
        let mut r = editing_rehearsal();
        let n = r.shift_events_after(5.0, 0.0);
        assert_eq!(n, 0);
        let times: Vec<f64> = r.events.iter().map(|e| e.time()).collect();
        assert_eq!(times, vec![2.0, 8.0, 20.0]);
    }

    #[test]
    fn meta_mirrors_rehearsal() {        let mut r = Rehearsal::new("r1", "演练 01", "p1");
        r.duration = 12.5;
        r.audio = Some(AudioRef::mic(16_000, 1, 16_000 * 12));
        r.strokes.push(Stroke::new("st1", "p1", "#000", 2.0));
        let m = RehearsalMeta::from_rehearsal(&r);
        assert!(m.has_audio);
        assert_eq!(m.stroke_count, 1);
        assert_eq!(m.duration, 12.5);
    }
}
