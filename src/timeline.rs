//! 时间轴：把「时间 t」映射成「完整演讲状态」（SPEC §2 / §26）。
//!
//! 本模块是**纯函数 + 纯数据**，不依赖 Slint / cpal / rodio，也不碰文件系统，
//! 因此可以被完整单测覆盖。所有 UI 与音频只负责把 `t` 传进来、把结果画出来。
// 本模块是刻意保留的「核心 API 层」：它被单元测试完整覆盖，但并不要求每个
// 访问器都被当前 UI 调用（例如 `Rehearsal::push_event` / `Stroke::length` 这类
// 查询函数，未来接入时间轴编辑、摄像头轨道时会直接用上）。
// 这里统一放行 dead_code，避免 `cargo build` 输出被几十条"未被 UI 调用"淹没；
// UI 层（src/app.rs、src/main.rs）**不加**这个放行，真正的死代码仍会被指出。
#![allow(dead_code)]

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::model::{Element, ElementId, Page, PageId, ScriptDoc, SectionId, Stroke};

/// 时间轴上的一个事件。**一切"什么时候发生了什么"都用它表达**（SPEC §17）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TimelineEvent {
    /// 元素出现（按快捷键触发的核心事件）。
    Reveal { element_id: ElementId, t: f64 },
    /// 元素消失。
    Hide { element_id: ElementId, t: f64 },
    /// 切页。
    PageChange { page_id: PageId, t: f64 },
    /// 用户手动打的标记点。
    Marker { label: String, t: f64 },
    /// 讲稿锚点：第 t 秒开始讲这一段。
    ScriptMark { section_id: SectionId, t: f64 },
}

impl TimelineEvent {
    pub fn time(&self) -> f64 {
        match self {
            TimelineEvent::Reveal { t, .. }
            | TimelineEvent::Hide { t, .. }
            | TimelineEvent::PageChange { t, .. }
            | TimelineEvent::Marker { t, .. }
            | TimelineEvent::ScriptMark { t, .. } => *t,
        }
    }

    pub fn set_time(&mut self, new_t: f64) {
        match self {
            TimelineEvent::Reveal { t, .. }
            | TimelineEvent::Hide { t, .. }
            | TimelineEvent::PageChange { t, .. }
            | TimelineEvent::Marker { t, .. }
            | TimelineEvent::ScriptMark { t, .. } => *t = new_t,
        }
    }

    /// 用于 UI 分组/着色/提示的稳定短标识。
    pub fn kind_str(&self) -> &'static str {
        match self {
            TimelineEvent::Reveal { .. } => "reveal",
            TimelineEvent::Hide { .. } => "hide",
            TimelineEvent::PageChange { .. } => "page",
            TimelineEvent::Marker { .. } => "marker",
            TimelineEvent::ScriptMark { .. } => "script",
        }
    }

    /// 中文标签，时间轴上鼠标悬停/列表里显示。
    pub fn label(&self) -> String {
        match self {
            TimelineEvent::Reveal { element_id, .. } => format!("出现 {element_id}"),
            TimelineEvent::Hide { element_id, .. } => format!("隐藏 {element_id}"),
            TimelineEvent::PageChange { page_id, .. } => format!("切页 {page_id}"),
            TimelineEvent::Marker { label, .. } => format!("标记 {label}"),
            TimelineEvent::ScriptMark { section_id, .. } => format!("讲稿 {section_id}"),
        }
    }

    /// 同一时刻的排序优先级：切页 → 讲稿 → 出现 → 消失 → 标记。
    ///
    /// 之所以需要它：`t = 0` 时往往同时存在 `PageChange` 和 `ScriptMark`，
    /// 固定次序才能保证回放与单测结果可复现。
    /// 时间轴编辑器（`Rehearsal::move_event`）也用它决定插入位置。
    pub fn tie_break_rank(&self) -> u8 {
        match self {
            TimelineEvent::PageChange { .. } => 0,
            TimelineEvent::ScriptMark { .. } => 1,
            TimelineEvent::Reveal { .. } => 2,
            TimelineEvent::Hide { .. } => 3,
            TimelineEvent::Marker { .. } => 4,
        }
    }
}

/// 事件在时间轴上的全序键：`(时间, 类型次序, 数组下标)`。
///
/// `state_at` 用它挑出"在 t 时刻生效的那个事件"，因此求值结果**与数组的排列无关**：
/// 拖动刻度时事件数组会短暂地不按时间排列（为了不做无谓的排序与抖动），
/// 画面、讲稿、命中测试也必须立刻跟上新时间。
fn order_key(ev: &TimelineEvent, index: usize) -> (f64, u8, usize) {
    (ev.time(), ev.tie_break_rank(), index)
}

/// 按时间排序（稳定：同一时刻保持原有相对顺序，并再按类型次序打破平局）。
///
/// 乱序插入后调用它即可恢复正确顺序。
pub fn sort_events(events: &mut [TimelineEvent]) {
    // 先记录原始下标，保证同 t 同类型的事件也保持插入顺序（稳定排序 + 显式 key）。
    let mut keyed: Vec<(usize, TimelineEvent)> = events.iter().cloned().enumerate().collect();
    keyed.sort_by(|(ia, a), (ib, b)| {
        a.time()
            .partial_cmp(&b.time())
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.tie_break_rank().cmp(&b.tie_break_rank()))
            .then_with(|| ia.cmp(ib))
    });
    for (slot, (_, ev)) in events.iter_mut().zip(keyed) {
        *slot = ev;
    }
}

/// 事件排序是否已经正确（供调试与单测使用，避免每次都排序）。
pub fn is_sorted(events: &[TimelineEvent]) -> bool {
    events.windows(2).all(|w| {
        w[0].time() < w[1].time()
            || (w[0].time() == w[1].time() && w[0].tie_break_rank() <= w[1].tie_break_rank())
    })
}

/// 计算 `state_at(t)` 所需的全部输入。
///
/// 之所以用一个 struct 而不是直接传 `&Project`：V1 的 Create 模式还没有
/// Rehearsal，Review 模式只有 Rehearsal，Present 模式两者都可能用到；
/// 把它们解耦后这个函数就是纯粹的时间函数，单测不需要构造完整项目。
pub struct TimelineInput<'a> {
    pub pages: &'a [Page],
    pub strokes: &'a [Stroke],
    pub script: &'a ScriptDoc,
    pub events: &'a [TimelineEvent],
    /// 录制/回放开始时停留在哪一页（没有 `PageChange` 事件时的初值）。
    pub start_page_index: usize,
}

impl<'a> TimelineInput<'a> {
    /// 从项目 + 可选演练构造输入。
    pub fn new(project: &'a crate::model::Project, rehearsal: Option<&'a crate::model::Rehearsal>) -> Self {
        let start_page_index = rehearsal
            .and_then(|r| project.page_index(&r.start_page_id))
            .unwrap_or(project.current_page)
            .min(project.pages.len().saturating_sub(1));
        Self {
            pages: &project.pages,
            strokes: rehearsal.map(|r| r.strokes.as_slice()).unwrap_or(&[]),
            script: &project.script,
            events: rehearsal.map(|r| r.events.as_slice()).unwrap_or(&[]),
            start_page_index,
        }
    }

    /// `PresentationState::state_at(t)` —— 本产品的核心纯函数。
    pub fn state_at(&self, t: f64) -> PresentationState {
        PresentationState::state_at(self, t)
    }

    /// "所有内容都已出现"的状态。
    ///
    /// Create / Present 模式以及"跳到最后"都用它，避免写两份可见性逻辑。
    pub fn final_state(&self) -> PresentationState {
        self.state_at(f64::INFINITY)
    }

    pub fn duration(&self) -> f64 {
        self.events
            .iter()
            .map(|e| e.time())
            .fold(0.0f64, f64::max)
            .max(
                self.strokes
                    .iter()
                    .map(|s| s.end_time)
                    .fold(0.0f64, f64::max),
            )
    }
}

/// 时间 `t` 所对应的完整演讲状态（SPEC §2）。
#[derive(Clone, Debug, PartialEq)]
pub struct PresentationState {
    pub t: f64,
    /// 当前页面下标（一定落在 `pages` 范围内，前提是 `pages` 非空）。
    pub page_index: usize,
    pub page_id: PageId,
    /// 每个元素在该时刻是否可见。按元素 id 索引。
    ///
    /// 注意：这是**事件层**的布尔值（"已经 Reveal 且还没 Hide"），
    /// 与动效进度 [`PresentationState::appearance`] 是两回事：
    /// 元素正在淡入时 `is_visible == true` 而 `appearance < 1.0`。
    /// 时间轴之外的语义（进度提示、`Space` 选下一个、`--selftest` 断言）
    /// 一律用这个布尔值，动效不参与其中。
    visible: HashMap<ElementId, bool>,
    /// 每个元素的**出现进度** 0.0..1.0（SPEC §17：动画 = 时间轴上的状态变化）。
    ///
    /// - 由该元素最近一次 `Reveal` / `Hide` 事件的时间与元素自己的动效时长插值得到；
    /// - 事件层没出现过该元素时，`hidden_by_default == false` 的元素恒为 1.0；
    /// - 只是**求值结果**，不参与可见性判断，也不影响命中测试以外的任何语义。
    appearance: HashMap<ElementId, f32>,
    /// 每条笔迹（与 `strokes` 同序）在该时刻应绘制的前 N 个点。
    pub stroke_point_counts: Vec<usize>,
    /// 当前讲稿段落下标。
    pub section_index: Option<usize>,
    /// 当前（最近一次）标记点标签。
    pub active_marker: Option<String>,
}

/// `appearance` 与 1.0 的容差：浮点插值到边界时按"已完成"处理。
const APPEARANCE_EPS: f32 = 1e-4;

impl PresentationState {
    /// **核心纯函数**：给定 `t`，返回当前页面、每个元素的可见性与出现进度、
    /// 每条笔迹应画的前 N 个点、当前讲稿段落。
    ///
    /// 复杂度 O(events + pages×elements + strokes × log points)，与事件数量线性相关。
    ///
    /// 求值不依赖事件数组的顺序（见 [`order_key`]）：对同一个事件集合，
    /// 无论它们以什么顺序给出，"t 时刻生效的那个事件"都是同一个，
    /// 因此拖动刻度期间的乱序数组也能立刻得到正确画面。
    pub fn state_at(input: &TimelineInput, t: f64) -> Self {
        let page_count = input.pages.len();

        // ---- 1. 当前页面：t 时刻之前"最后一个" PageChange ----
        let mut page_index = input.start_page_index.min(page_count.saturating_sub(1));
        let mut best_page: Option<((f64, u8, usize), &TimelineEvent)> = None;
        // ---- 3. 讲稿段落 / 标记点：同样取"最后一个生效的事件" ----
        let mut best_script: Option<((f64, u8, usize), usize)> = None;
        let mut best_marker: Option<((f64, u8, usize), &str)> = None;
        // ---- 2. 元素：每个元素最后一次生效的 Reveal / Hide ----
        let mut latest: HashMap<&str, ((f64, u8, usize), bool)> = HashMap::new();

        for (i, ev) in input.events.iter().enumerate() {
            if ev.time() > t {
                continue; // 未来的事件不参与求值
            }
            let key = order_key(ev, i);
            match ev {
                TimelineEvent::PageChange { .. } => {
                    if best_page.map_or(true, |(bk, _)| key > bk) {
                        best_page = Some((key, ev));
                    }
                }
                TimelineEvent::ScriptMark { section_id, .. } => {
                    // 指向已删除段落的锚点直接忽略（保持历史语义：它不覆盖上一段）
                    if let Some(si) = input.script.section_index(section_id) {
                        if best_script.map_or(true, |(bk, _)| key > bk) {
                            best_script = Some((key, si));
                        }
                    }
                }
                TimelineEvent::Marker { label, .. } => {
                    if best_marker.map_or(true, |(bk, _)| key > bk) {
                        best_marker = Some((key, label.as_str()));
                    }
                }
                TimelineEvent::Reveal { element_id, .. } => {
                    let keep = match latest.get(element_id.as_str()) {
                        Some((bk, _)) => *bk >= key,
                        None => false,
                    };
                    if !keep {
                        latest.insert(element_id.as_str(), (key, false));
                    }
                }
                TimelineEvent::Hide { element_id, .. } => {
                    let keep = match latest.get(element_id.as_str()) {
                        Some((bk, _)) => *bk >= key,
                        None => false,
                    };
                    if !keep {
                        latest.insert(element_id.as_str(), (key, true));
                    }
                }
            }
        }

        if let Some((_, TimelineEvent::PageChange { page_id, .. })) = best_page {
            if let Some(i) = input.pages.iter().position(|p| &p.id == page_id) {
                page_index = i;
            }
        }
        let page_id = input
            .pages
            .get(page_index)
            .map(|p| p.id.clone())
            .unwrap_or_default();
        let mut section_index = best_script.map(|(_, si)| si);

        // ---- 2. 可见性（事件层）与出现进度（动效层） ----
        let mut visible = HashMap::new();
        let mut appearance = HashMap::new();
        for page in input.pages {
            for el in &page.elements {
                let (vis, ap) = match latest.get(el.id.as_str()) {
                    // 没有任何 Reveal / Hide：由 hidden_by_default 决定，且没有动效
                    // （"一开始就看得见"的东西不该从头播一次淡入）
                    None => {
                        let on = !el.hidden_by_default;
                        (on, if on { 1.0 } else { 0.0 })
                    }
                    // 最近一次事件决定：Reveal 从 0 涨到 1，Hide 从 1 掉到 0
                    Some(((et, _, _), is_hide)) => {
                        let dt = t - *et; // 事件之后经过了多久（负数 = 事件还没发生）
                        let spec = el.animation;
                        if *is_hide {
                            (false, spec.progress_out(dt))
                        } else {
                            (true, spec.progress_in(dt))
                        }
                    }
                };
                visible.insert(el.id.clone(), vis);
                appearance.insert(el.id.clone(), ap.clamp(0.0, 1.0));
            }
        }

        // ---- 4. 笔迹绘制进度 ----
        let stroke_point_counts = input
            .strokes
            .iter()
            .map(|s| s.point_count_at(t))
            .collect();

        // 还没有任何锚点：默认停在第一段，让提示栏不至于空着。
        if section_index.is_none() && !input.script.sections.is_empty() {
            section_index = Some(0);
        }

        PresentationState {
            t,
            page_index,
            page_id,
            visible,
            appearance,
            stroke_point_counts,
            section_index,
            active_marker: best_marker.map(|(_, l)| l.to_string()),
        }
    }

    /// 强制把可见性设为"全部可见"。
    ///
    /// 制作模式用它表达"所有元素都已出现"（方便排版），这样 Create 模式与
    /// `state_at` 的可见性规则就只有一套语义，不会出现"UI 以为可见、
    /// state 以为隐藏"的分裂。出现进度同样置 1，避免编辑时元素是半透明的。
    pub fn show_all(&mut self) {
        for v in self.visible.values_mut() {
            *v = true;
        }
        for a in self.appearance.values_mut() {
            *a = 1.0;
        }
    }

    pub fn is_visible(&self, element_id: &str) -> bool {
        self.visible.get(element_id).copied().unwrap_or(false)
    }

    /// 出现进度 0.0..1.0（0 = 完全没出现，1 = 完全出现）。未知 id 视为 0。
    pub fn appearance(&self, element_id: &str) -> f32 {
        self.appearance.get(element_id).copied().unwrap_or(0.0)
    }

    /// 该元素此刻是否可以参与命中测试。
    ///
    /// 规则（这是"动效不影响点击穿透"的唯一判据）：
    /// **只有已经完全出现的元素才可点**。
    /// - 正在淡入（`appearance < 1`）的元素不抢命中 —— 点击会穿透到它下面的元素；
    /// - 正在退场（刚 Hide、还在淡出）的元素同样不抢命中；
    /// - 硬切（`AnimationKind::None`）在事件瞬间 `appearance` 就是 1.0，行为与动效无关。
    ///
    /// 之所以用"是否已完整出现"而不是"是否 visible"：元素可见但只有 20% 不透明度时
    /// 把它当成可点目标，会让人点在"看不见的东西"上。
    pub fn is_hittable(&self, element_id: &str) -> bool {
        self.is_visible(element_id) && self.appearance(element_id) >= 1.0 - APPEARANCE_EPS
    }

    /// 当前页面里按绘制顺序排列、且在 `t` 时刻可见的元素下标。
    pub fn visible_elements<'a>(&'a self, page: &'a Page) -> impl Iterator<Item = &'a Element> + 'a {
        page.draw_order()
            .into_iter()
            .filter_map(move |i| page.elements.get(i))
            .filter(move |el| self.is_visible(&el.id))
    }

    pub fn stroke_points(&self, stroke_index: usize) -> usize {
        self.stroke_point_counts.get(stroke_index).copied().unwrap_or(0)
    }

    /// 当前时刻可见元素的数量（用于"还有几个没出现"的提示）。
    pub fn visible_count(&self, page: &Page) -> usize {
        self.visible_elements(page).count()
    }
}

/// 空间 → 元素 反查：返回点 `(x, y)` 命中的**最上层**元素（页面坐标系）。
///
/// 纯几何函数：不考虑可见性，是否可见由调用方结合 [`PresentationState`] 判断。
pub fn hit_test_element(page: &Page, x: f64, y: f64) -> Option<ElementId> {
    // 逆着绘制顺序找，第一个命中的就是最上层的。
    page.draw_order()
        .into_iter()
        .rev()
        .find(|&i| page.elements[i].contains(x, y))
        .map(|i| page.elements[i].id.clone())
}

/// 同上，但只在 `state` 认为**已经完整出现**的元素里找（见 [`PresentationState::is_hittable`]）。
///
/// 动效期间的"点击穿透"规则就落在这里：淡入还没走完的元素不会被选中，
/// 点击会落到它下面那个已经出现的元素上，或者被当作空白。
pub fn hit_test_appeared_element(
    page: &Page,
    state: &PresentationState,
    x: f64,
    y: f64,
) -> Option<ElementId> {
    page.draw_order()
        .into_iter()
        .rev()
        .find(|&i| {
            let el = &page.elements[i];
            state.is_hittable(&el.id) && el.contains(x, y)
        })
        .map(|i| page.elements[i].id.clone())
}

/// 点到线段的最近点参数 `u ∈ [0, 1]`，以及距离平方。
fn project_on_segment(px: f64, py: f64, ax: f64, ay: f64, bx: f64, by: f64) -> (f64, f64) {
    let dx = bx - ax;
    let dy = by - ay;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= f64::EPSILON {
        let ddx = px - ax;
        let ddy = py - ay;
        return (0.0, ddx * ddx + ddy * ddy);
    }
    let u = (((px - ax) * dx + (py - ay) * dy) / len_sq).clamp(0.0, 1.0);
    let cx = ax + u * dx;
    let cy = ay + u * dy;
    let ddx = px - cx;
    let ddy = py - cy;
    (u, ddx * ddx + ddy * ddy)
}

/// 空间 → 时间 反查：给定画布上的点，返回这条笔迹上**几何最近点**的时间戳。
///
/// 这是本产品区别于普通笔记软件的核心能力（SPEC §6 / §18）：
/// 点击手写轨迹上的某一笔，就能回到"当时正在写这个字"的说话时间。
///
/// 注意这里做的是**线段上的插值**而不是取最近的采样点：采样点之间可能相隔
/// 几十毫秒，插值能让 seek 的精度提升一个量级，代价可以忽略。
pub fn nearest_stroke_time(stroke: &Stroke, x: f64, y: f64) -> f64 {
    match stroke.points.len() {
        0 => 0.0,
        1 => stroke.points[0].t,
        _ => {
            let mut best = (f64::MAX, stroke.points[0].t);
            for w in stroke.points.windows(2) {
                let (a, b) = (w[0], w[1]);
                let (u, dist_sq) = project_on_segment(x, y, a.x, a.y, b.x, b.y);
                if dist_sq < best.0 {
                    best = (dist_sq, a.t + u * (b.t - a.t));
                }
            }
            best.1
        }
    }
}

/// 点到笔迹的最短距离（页面坐标系）。用于命中判定。
pub fn stroke_distance(stroke: &Stroke, x: f64, y: f64) -> f64 {
    match stroke.points.len() {
        0 => f64::MAX,
        1 => {
            let dx = x - stroke.points[0].x;
            let dy = y - stroke.points[0].y;
            (dx * dx + dy * dy).sqrt()
        }
        _ => stroke
            .points
            .windows(2)
            .map(|w| project_on_segment(x, y, w[0].x, w[0].y, w[1].x, w[1].y).1)
            .fold(f64::MAX, f64::min)
            .sqrt(),
    }
}

/// 命中一条笔迹：在所有页面内笔迹中取最近的一条，超过 `tolerance` 视为没点到。
///
/// 返回 `(笔迹下标, 该点对应的时间戳)`。
pub fn hit_test_stroke(
    strokes: &[Stroke],
    page_id: &str,
    x: f64,
    y: f64,
    tolerance: f64,
) -> Option<(usize, f64)> {
    let mut best: Option<(usize, f64, f64)> = None; // (idx, dist, t)
    for (i, s) in strokes.iter().enumerate() {
        if s.page_id != page_id || s.points.is_empty() {
            continue;
        }
        let d = stroke_distance(s, x, y);
        if d > tolerance {
            continue;
        }
        // 距离可视作容差内的"置信度"，取最近的；距离相同则取后画的（更上面）。
        match best {
            Some((_, bd, _)) if bd <= d => {}
            _ => best = Some((i, d, nearest_stroke_time(s, x, y))),
        }
    }
    best.map(|(i, _, t)| (i, t))
}

/// 元素 → 时间的反查：返回在 `t_hint` 时刻（或之前）最近一次 Reveal 的时间。
///
/// 若该时刻之前没有 Reveal（比如用户把播放头拖到了元素出现之前），
/// 则回退到第一次 Reveal 的时间。都没有则返回 `None`。
///
/// 用于「点击画布上的元素 → 音频 seek 回当时的讲话位置」（SPEC §6）。
pub fn reveal_time(events: &[TimelineEvent], element_id: &str, t_hint: f64) -> Option<f64> {
    let mut first: Option<f64> = None;
    let mut last_before: Option<f64> = None;
    for ev in events {
        if let TimelineEvent::Reveal { element_id: eid, t } = ev {
            if eid != element_id {
                continue;
            }
            if first.is_none() {
                first = Some(*t);
            }
            if *t <= t_hint {
                last_before = Some(*t);
            }
        }
    }
    last_before.or(first)
}

/// 该元素是否是"在 `t` 时刻已经出现但本来默认隐藏"的（即由录制时的快捷键触发）。
pub fn was_triggered(events: &[TimelineEvent], element_id: &str, t: f64) -> bool {
    events
        .iter()
        .any(|e| matches!(e, TimelineEvent::Reveal { element_id: eid, t: et } if eid == element_id && *et <= t))
}

/// 取当前页面上"下一个还没出现的元素"（按绘制顺序），用于 `Space` 快捷键。
pub fn next_hidden_element(page: &Page, state: &PresentationState) -> Option<ElementId> {
    page.draw_order()
        .into_iter()
        .filter_map(|i| page.elements.get(i))
        .find(|el| !state.is_visible(&el.id))
        .map(|el| el.id.clone())
}

/// 把波形（-1.0 ~ 1.0 的样本）降采样成 `bins` 个峰值，供时间轴绘制。
///
/// 直接取每段的最大绝对值即可（SPEC §9-A 只需要"看得出停顿和快慢"，不需要精确）。
pub fn waveform_peaks(samples: &[f32], bins: usize) -> Vec<f32> {
    if samples.is_empty() || bins == 0 {
        return Vec::new();
    }
    let chunk = samples.len().div_ceil(bins).max(1);
    let mut out = Vec::with_capacity(bins);
    for c in samples.chunks(chunk) {
        let peak = c.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        out.push(peak.min(1.0));
    }
    out
}

/// 把波形峰值归一化到 0..1，避免小声录音看起来是一条直线。
pub fn normalize_peaks(peaks: &mut [f32]) {
    let max = peaks.iter().cloned().fold(0.0f32, f32::max);
    if max > 1e-4 {
        for p in peaks.iter_mut() {
            *p = (*p / max).min(1.0);
        }
    }
}

/// 秒 → `mm:ss.d` 显示。
pub fn format_time(t: f64) -> String {
    let t = t.max(0.0);
    let m = (t / 60.0).floor() as u64;
    let s = t - m as f64 * 60.0;
    format!("{:02}:{:04.1}", m, s)
}

// ================= 讲稿面板：字号 / 行高 / 自动滚动（纯函数） =================
//
// 自动滚动的核心是"第 i 行在内容坐标系里的 y"。行高由这里算，再由 Rust 传给
// `ui/script_panel.slint`（而不是让 Slint 自己估一个高度），
// 这样"滚到哪一行"只有一处定义，不会出现两边各算一套导致的错位。

/// 讲稿字号档位（0=小 1=中 2=大）对应的缩放系数。
pub const SCRIPT_SIZE_SCALES: [f64; 3] = [0.85, 1.0, 1.35];

pub fn script_size_scale(size_level: i32) -> f64 {
    SCRIPT_SIZE_SCALES[size_level.clamp(0, 2) as usize]
}

/// 讲稿正文字号（px）。完整档字号小一点以便一屏看到更多字。
pub fn script_font_px(level: i32, size_level: i32) -> f64 {
    let base = if level == 0 { 14.0 } else { 15.0 };
    (base * script_size_scale(size_level)).round()
}

/// 讲稿行高（px）：完整档留两行的余量，提示 / 关键词档一行就够。
pub fn script_row_height(level: i32, size_level: i32) -> f64 {
    let factor = if level == 0 { 3.3 } else { 2.3 };
    (script_font_px(level, size_level) * factor).round().max(28.0)
}

/// 行间距与上下内边距（与 `ui/script_panel.slint` 用同一组常量）。
pub const SCRIPT_ROW_SPACING: f64 = 3.0;
pub const SCRIPT_PAD: f64 = 6.0;

/// 自动滚动的目标偏移（px，向下为正）。
///
/// 规则只有一条，所以可预期、可测试：**让当前段落贴着可视区顶部**，
/// 下面留给"下一句"的预览区因此最大——提词器最怕的不是看不到上一句，
/// 而是看不到下一句。偏移被钳制在 `[0, 内容高 - 可视高]`，
/// 内容装得下时恒为 0（不滚动）；第一段恒为 0（不把顶部内边距滚掉）。
pub fn script_scroll_offset(
    index: usize,
    row_count: usize,
    row_height: f64,
    viewport_h: f64,
) -> f64 {
    if row_count == 0 || row_height <= 0.0 || viewport_h <= 0.0 {
        return 0.0;
    }
    let content_h =
        SCRIPT_PAD * 2.0 + row_count as f64 * row_height + row_count.saturating_sub(1) as f64 * SCRIPT_ROW_SPACING;
    let max_offset = (content_h - viewport_h).max(0.0);
    let i = index.min(row_count - 1) as f64;
    let row_top = i * (row_height + SCRIPT_ROW_SPACING);
    row_top.clamp(0.0, max_offset)
}

/// 平滑逼近：把 `current` 朝 `target` 推进一步（每帧调用）。
///
/// 用"指数逼近 + 最小步进"而不是直接赋值：目标不变时几帧内收敛并停住
/// （差值小于 `min_step` 直接吸附），目标变化时是一段连续的小位移，
/// 而不是每帧把滚动条硬拽到新位置。
pub fn approach(current: f64, target: f64, factor: f64, min_step: f64) -> f64 {
    let d = target - current;
    if d.abs() <= min_step {
        return target;
    }
    current + d * factor.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Element, Page, ScriptDoc, ScriptSection, Stroke};

    /// 构造一个 3 页项目：p1 上 el1(默认隐藏)/el2(默认显示)，p2 上 el3(默认隐藏)。
    fn fixture() -> (Vec<Page>, ScriptDoc) {
        let mut p1 = Page::new("p1", "第 1 页");
        let mut el1 = Element::text("el1", 0.0, 0.0, 100.0, 40.0, "A");
        el1.hidden_by_default = true;
        let mut el2 = Element::text("el2", 0.0, 50.0, 100.0, 40.0, "B");
        el2.hidden_by_default = false;
        p1.elements = vec![el1, el2];

        let mut p2 = Page::new("p2", "第 2 页");
        let mut el3 = Element::text("el3", 0.0, 0.0, 100.0, 40.0, "C");
        el3.hidden_by_default = true;
        p2.elements = vec![el3];

        let p3 = Page::new("p3", "第 3 页");

        let script = ScriptDoc {
            sections: vec![
                ScriptSection::new("s1", "第一段"),
                ScriptSection::new("s2", "第二段"),
                ScriptSection::new("s3", "第三段"),
            ],
        };
        (vec![p1, p2, p3], script)
    }

    fn fixture_strokes() -> Vec<Stroke> {
        let mut s = Stroke::new("st1", "p1", "#e11d48", 3.0);
        s.push(0.0, 0.0, 10.0);
        s.push(10.0, 0.0, 11.0);
        s.push(20.0, 0.0, 12.0);
        vec![s]
    }

    fn events() -> Vec<TimelineEvent> {
        vec![
            TimelineEvent::PageChange {
                page_id: "p1".into(),
                t: 0.0,
            },
            TimelineEvent::ScriptMark {
                section_id: "s1".into(),
                t: 0.0,
            },
            TimelineEvent::Reveal {
                element_id: "el1".into(),
                t: 5.0,
            },
            TimelineEvent::ScriptMark {
                section_id: "s2".into(),
                t: 8.0,
            },
            TimelineEvent::PageChange {
                page_id: "p2".into(),
                t: 20.0,
            },
            TimelineEvent::Reveal {
                element_id: "el3".into(),
                t: 21.0,
            },
            TimelineEvent::Hide {
                element_id: "el1".into(),
                t: 30.0,
            },
        ]
    }

    // ---------- 验收标准 2.1：state_at(t) 的可见性 / 笔迹点数 ----------

    #[test]
    fn state_at_visibility_over_time() {
        let (pages, script) = fixture();
        let strokes = fixture_strokes();
        let evs = events();
        let input = TimelineInput {
            pages: &pages,
            strokes: &strokes,
            script: &script,
            events: &evs,
            start_page_index: 0,
        };

        // t = 0：el1 还没出现，el2 默认可见
        let s0 = input.state_at(0.0);
        assert_eq!(s0.page_index, 0);
        assert_eq!(s0.page_id, "p1");
        assert!(!s0.is_visible("el1"));
        assert!(s0.is_visible("el2"));
        assert!(!s0.is_visible("el3"));
        assert_eq!(s0.section_index, Some(0));

        // t = 6：el1 已出现
        let s6 = input.state_at(6.0);
        assert!(s6.is_visible("el1"));
        assert!(s6.is_visible("el2"));

        // t = 9：讲稿推进到第 2 段
        assert_eq!(input.state_at(9.0).section_index, Some(1));

        // t = 20 / 22：切页 + el3 出现
        let s20 = input.state_at(20.0);
        assert_eq!(s20.page_index, 1);
        assert_eq!(s20.page_id, "p2");
        assert!(!s20.is_visible("el3"));
        let s22 = input.state_at(22.0);
        assert!(s22.is_visible("el3"));

        // t = 31：el1 被 Hide 掉
        assert!(!input.state_at(31.0).is_visible("el1"));

        // 边界：t 极大 = 终态
        let sf = input.final_state();
        assert!(sf.is_visible("el3"));
        assert_eq!(sf.page_index, 1);
    }

    #[test]
    fn state_at_stroke_point_counts() {
        let (pages, script) = fixture();
        let strokes = fixture_strokes();
        let evs = events();
        let input = TimelineInput {
            pages: &pages,
            strokes: &strokes,
            script: &script,
            events: &evs,
            start_page_index: 0,
        };

        assert_eq!(input.state_at(9.9).stroke_points(0), 0);
        assert_eq!(input.state_at(10.0).stroke_points(0), 1);
        assert_eq!(input.state_at(10.5).stroke_points(0), 1);
        assert_eq!(input.state_at(11.0).stroke_points(0), 2);
        assert_eq!(input.state_at(12.0).stroke_points(0), 3);
        assert_eq!(input.state_at(100.0).stroke_points(0), 3);
        // 越界索引安全
        assert_eq!(input.state_at(100.0).stroke_points(42), 0);
    }

    #[test]
    fn show_all_makes_every_element_visible() {
        let (pages, script) = fixture();
        let input = TimelineInput {
            pages: &pages,
            strokes: &[],
            script: &script,
            events: &[],
            start_page_index: 0,
        };
        // 没有任何事件时，hidden_by_default 的元素是隐藏的
        let mut st = input.state_at(f64::INFINITY);
        assert!(!st.is_visible("el1"));
        assert!(!st.is_visible("el3"));
        st.show_all();
        assert!(st.is_visible("el1"));
        assert!(st.is_visible("el2"));
        assert!(st.is_visible("el3"));
    }

    #[test]
    fn state_at_before_start_page_change() {
        // 录制从第 2 页开始，且 t=0 没有 PageChange 时，应停在 start_page_index。
        let (pages, script) = fixture();
        let input = TimelineInput {
            pages: &pages,
            strokes: &[],
            script: &script,
            events: &[],
            start_page_index: 2,
        };
        assert_eq!(input.state_at(0.0).page_index, 2);
        assert_eq!(input.state_at(-5.0).page_index, 2);
    }

    #[test]
    fn visible_elements_filters_and_orders_by_z() {
        let (mut pages, script) = fixture();
        let mut top = Element::text("el_top", 0.0, 0.0, 10.0, 10.0, "top");
        top.z = 9;
        top.hidden_by_default = false;
        pages[0].elements.push(top);
        let input = TimelineInput {
            pages: &pages,
            strokes: &[],
            script: &script,
            events: &[],
            start_page_index: 0,
        };
        let s = input.state_at(0.0);
        // z 大的排后面（后绘制）
        let ids: Vec<&str> = s
            .visible_elements(&pages[0])
            .map(|e| e.id.as_str())
            .collect();
        assert_eq!(ids, vec!["el2", "el_top"]);
        assert_eq!(s.visible_count(&pages[0]), 2);
    }

    // ---------- 验收标准 2.2：Reveal 事件排序 / 乱序插入 ----------

    #[test]
    fn events_are_sorted_after_out_of_order_insert() {
        let mut evs = vec![
            TimelineEvent::Reveal {
                element_id: "b".into(),
                t: 14.21,
            },
            TimelineEvent::Reveal {
                element_id: "d".into(),
                t: 28.32,
            },
            TimelineEvent::Reveal {
                element_id: "a".into(),
                t: 8.42,
            },
            TimelineEvent::Reveal {
                element_id: "c".into(),
                t: 21.75,
            },
        ];
        sort_events(&mut evs);
        assert!(is_sorted(&evs));
        let order: Vec<(String, f64)> = evs
            .iter()
            .map(|e| match e {
                TimelineEvent::Reveal { element_id, t } => (element_id.clone(), *t),
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(
            order,
            vec![
                ("a".to_string(), 8.42),
                ("b".to_string(), 14.21),
                ("c".to_string(), 21.75),
                ("d".to_string(), 28.32),
            ]
        );
    }

    #[test]
    fn same_timestamp_uses_kind_priority_then_insertion_order() {
        let mut evs = vec![
            TimelineEvent::Marker {
                label: "m".into(),
                t: 0.0,
            },
            TimelineEvent::Reveal {
                element_id: "e1".into(),
                t: 0.0,
            },
            TimelineEvent::ScriptMark {
                section_id: "s1".into(),
                t: 0.0,
            },
            TimelineEvent::PageChange {
                page_id: "p1".into(),
                t: 0.0,
            },
            TimelineEvent::Reveal {
                element_id: "e2".into(),
                t: 0.0,
            },
        ];
        sort_events(&mut evs);
        let kinds: Vec<&str> = evs.iter().map(|e| e.kind_str()).collect();
        assert_eq!(kinds, vec!["page", "script", "reveal", "reveal", "marker"]);
        // 同类型内部保持插入顺序
        match (&evs[2], &evs[3]) {
            (
                TimelineEvent::Reveal { element_id: a, .. },
                TimelineEvent::Reveal { element_id: b, .. },
            ) => {
                assert_eq!((a.as_str(), b.as_str()), ("e1", "e2"));
            }
            _ => panic!("unexpected order"),
        }
    }

    #[test]
    fn sorting_is_stable_for_many_equal_events() {
        let mut evs: Vec<TimelineEvent> = (0..50)
            .map(|i| TimelineEvent::Reveal {
                element_id: format!("e{i}"),
                t: 3.0,
            })
            .collect();
        sort_events(&mut evs);
        for (i, e) in evs.iter().enumerate() {
            match e {
                TimelineEvent::Reveal { element_id, .. } => assert_eq!(element_id, &format!("e{i}")),
                _ => unreachable!(),
            }
        }
    }

    // ---------- 验收标准 2.3：nearest_stroke_time 空间→时间 ----------

    #[test]
    fn nearest_stroke_time_interpolates_along_segment() {
        let strokes = fixture_strokes();
        let s = &strokes[0];
        // 起点
        assert!((nearest_stroke_time(s, 0.0, 0.0) - 10.0).abs() < 1e-9);
        // 终点
        assert!((nearest_stroke_time(s, 20.0, 0.0) - 12.0).abs() < 1e-9);
        // 正中点：x=5 → 线段 1 的中点 → t = 10.5
        assert!((nearest_stroke_time(s, 5.0, 0.0) - 10.5).abs() < 1e-9);
        // x=15 → 第二段中点 → t = 11.5
        assert!((nearest_stroke_time(s, 15.0, 0.0) - 11.5).abs() < 1e-9);
        // 垂直方向偏移不影响参数 u
        assert!((nearest_stroke_time(s, 5.0, 100.0) - 10.5).abs() < 1e-9);
        // 超出两端会被 clamp
        assert!((nearest_stroke_time(s, -50.0, 0.0) - 10.0).abs() < 1e-9);
        assert!((nearest_stroke_time(s, 500.0, 0.0) - 12.0).abs() < 1e-9);
    }

    #[test]
    fn nearest_stroke_time_degenerate_cases() {
        let empty = Stroke::new("e", "p1", "#000", 1.0);
        assert_eq!(nearest_stroke_time(&empty, 1.0, 1.0), 0.0);

        let mut single = Stroke::new("s", "p1", "#000", 1.0);
        single.push(5.0, 5.0, 7.25);
        assert_eq!(nearest_stroke_time(&single, 100.0, 100.0), 7.25);

        // 重复点（原地停顿）不应产生 NaN
        let mut dup = Stroke::new("d", "p1", "#000", 1.0);
        dup.push(1.0, 1.0, 1.0);
        dup.push(1.0, 1.0, 2.0);
        let t = nearest_stroke_time(&dup, 1.0, 1.0);
        assert!(t.is_finite());
        assert!((1.0..=2.0).contains(&t));
    }

    #[test]
    fn nearest_stroke_time_picks_geometrically_closest_segment() {
        // Z 字形：距离查询点更近的那一段应胜出，而不是时间上更早的那段
        let mut s = Stroke::new("z", "p1", "#000", 1.0);
        s.push(0.0, 0.0, 1.0);
        s.push(100.0, 0.0, 2.0);
        s.push(100.0, 100.0, 3.0);
        s.push(0.0, 100.0, 4.0);
        // 点在最后一段附近 → 时间应接近 4.0
        let t = nearest_stroke_time(&s, 50.0, 100.0);
        assert!((t - 3.5).abs() < 1e-6, "got {t}");
    }

    #[test]
    fn hit_test_prefers_topmost_element_and_respects_visibility() {
        let mut p = Page::new("p1", "第 1 页");
        let mut under = Element::text("under", 0.0, 0.0, 100.0, 100.0, "under");
        under.hidden_by_default = false;
        let mut over = Element::text("over", 0.0, 0.0, 100.0, 100.0, "over");
        over.z = 5;
        over.hidden_by_default = true;
        p.elements = vec![under, over];

        // 纯几何：命中 z 更大的 over
        assert_eq!(hit_test_element(&p, 50.0, 50.0).as_deref(), Some("over"));
        assert_eq!(hit_test_element(&p, 500.0, 50.0), None);

        // 考虑可见性：t=0 时 over 还没出现 → 命中 under
        let script = ScriptDoc::default();
        let input = TimelineInput {
            pages: std::slice::from_ref(&p),
            strokes: &[],
            script: &script,
            events: &[],
            start_page_index: 0,
        };
        let s = input.state_at(0.0);
        assert_eq!(
            hit_test_appeared_element(&p, &s, 50.0, 50.0).as_deref(),
            Some("under")
        );
        assert_eq!(next_hidden_element(&p, &s).as_deref(), Some("over"));
    }

    #[test]
    fn hit_test_stroke_returns_time_of_nearest_point() {
        let strokes = fixture_strokes();
        let hit = hit_test_stroke(&strokes, "p1", 5.0, 2.0, 5.0);
        assert!(hit.is_some());
        let (idx, t) = hit.unwrap();
        assert_eq!(idx, 0);
        assert!((t - 10.5).abs() < 1e-9);

        // 容差之外点不中
        assert!(hit_test_stroke(&strokes, "p1", 5.0, 500.0, 5.0).is_none());
        // 页面不匹配也不命中
        assert!(hit_test_stroke(&strokes, "p2", 5.0, 0.0, 5.0).is_none());
    }

    // ---------- 验收标准 2.4：按时间反查讲稿段落 ----------

    #[test]
    fn script_section_lookup_by_time() {
        let (pages, script) = fixture();
        let evs = events();
        let input = TimelineInput {
            pages: &pages,
            strokes: &[],
            script: &script,
            events: &evs,
            start_page_index: 0,
        };
        assert_eq!(input.state_at(0.0).section_index, Some(0));
        assert_eq!(input.state_at(7.99).section_index, Some(0));
        assert_eq!(input.state_at(8.0).section_index, Some(1));
        assert_eq!(input.state_at(19.0).section_index, Some(1));
        assert_eq!(input.state_at(999.0).section_index, Some(1));
    }

    #[test]
    fn script_defaults_to_first_section_when_no_marks() {
        let (pages, script) = fixture();
        let input = TimelineInput {
            pages: &pages,
            strokes: &[],
            script: &script,
            events: &[],
            start_page_index: 0,
        };
        assert_eq!(input.state_at(3.0).section_index, Some(0));

        // 空讲稿不应 panic
        let empty = ScriptDoc::default();
        let input2 = TimelineInput {
            pages: &pages,
            strokes: &[],
            script: &empty,
            events: &[],
            start_page_index: 0,
        };
        assert_eq!(input2.state_at(3.0).section_index, None);
    }

    #[test]
    fn reveal_time_navigation() {
        let evs = events();
        // 元素在 t=5 出现
        assert_eq!(reveal_time(&evs, "el1", 100.0), Some(5.0));
        assert_eq!(reveal_time(&evs, "el3", 100.0), Some(21.0));
        // 播放头在出现之前 → 回退到首次出现时间
        assert_eq!(reveal_time(&evs, "el1", 1.0), Some(5.0));
        // 不存在的元素
        assert_eq!(reveal_time(&evs, "nope", 100.0), None);
        assert!(was_triggered(&evs, "el1", 6.0));
        assert!(!was_triggered(&evs, "el1", 4.0));
    }

    // ---------- 出现进度 appearance（SPEC §17：动画 = 时间轴上的状态变化） ----------

    /// 单页 + 单元素 + 一次 Reveal @5s 的输入；元素动效可控。
    fn appearance_fixture(
        spec: crate::model::element::AnimationSpec,
        events: Vec<TimelineEvent>,
    ) -> (Vec<Page>, ScriptDoc, Vec<TimelineEvent>) {
        let mut p = Page::new("p1", "第 1 页");
        let mut el = Element::text("el1", 0.0, 0.0, 100.0, 40.0, "A");
        el.hidden_by_default = true;
        el.animation = spec;
        let mut under = Element::text("under", 0.0, 0.0, 100.0, 40.0, "B");
        under.hidden_by_default = false;
        p.elements = vec![el, under];
        (vec![p], ScriptDoc::default(), events)
    }

    fn ti<'a>(
        pages: &'a [Page],
        script: &'a ScriptDoc,
        events: &'a [TimelineEvent],
    ) -> TimelineInput<'a> {
        TimelineInput {
            pages,
            strokes: &[],
            script,
            events,
            start_page_index: 0,
        }
    }

    #[test]
    fn appearance_interpolates_inside_the_event_window() {
        use crate::model::element::{AnimationKind, AnimationSpec};
        let evs = vec![TimelineEvent::Reveal {
            element_id: "el1".into(),
            t: 5.0,
        }];
        let (pages, script, events) = appearance_fixture(AnimationSpec::new(AnimationKind::Fade, 0.4), evs);
        let input = ti(&pages, &script, &events);

        // 事件之前：完全没出现（可见性也还是 false）
        assert_eq!(input.state_at(4.9).appearance("el1"), 0.0);
        assert!(!input.state_at(4.9).is_visible("el1"));
        // 事件瞬间：动效刚开始，此时还是"看不见"
        assert_eq!(input.state_at(5.0).appearance("el1"), 0.0);
        // 但事件语义上已经"出现"了 —— 动效不改变可见性语义
        assert!(input.state_at(5.0).is_visible("el1"));
        // 动效中途：线性 0.5
        let mid = input.state_at(5.2).appearance("el1");
        assert!((mid - 0.5).abs() < 1e-6, "got {mid}");
        // 动效结束那一刻就是 1.0，之后保持 1.0
        assert_eq!(input.state_at(5.4).appearance("el1"), 1.0);
        assert_eq!(input.state_at(50.0).appearance("el1"), 1.0);
        // 一开始就可见的元素不播动效
        assert_eq!(input.state_at(0.0).appearance("under"), 1.0);
        assert_eq!(input.state_at(4.9).appearance("under"), 1.0);
        // 未知 id 视为没出现
        assert_eq!(input.state_at(50.0).appearance("nope"), 0.0);
    }

    #[test]
    fn appearance_hard_cut_with_none() {
        use crate::model::element::{AnimationKind, AnimationSpec};
        let evs = vec![TimelineEvent::Reveal {
            element_id: "el1".into(),
            t: 5.0,
        }];
        // 硬切：事件瞬间就是 1.0，没有中间帧
        let (pages, script, events) = appearance_fixture(AnimationSpec::new(AnimationKind::None, 0.4), evs);
        let input = ti(&pages, &script, &events);
        assert_eq!(input.state_at(4.999).appearance("el1"), 0.0);
        assert_eq!(input.state_at(5.0).appearance("el1"), 1.0);
        assert_eq!(input.state_at(5.001).appearance("el1"), 1.0);
        // 时长为 0 的淡入同样是硬切
        let (pages, script, events) = appearance_fixture(AnimationSpec::new(AnimationKind::Fade, 0.0), vec![TimelineEvent::Reveal {
            element_id: "el1".into(),
            t: 5.0,
        }]);
        let input = ti(&pages, &script, &events);
        assert_eq!(input.state_at(5.0).appearance("el1"), 1.0);
    }

    #[test]
    fn appearance_ramps_down_after_hide() {
        use crate::model::element::{AnimationKind, AnimationSpec};
        let evs = vec![
            TimelineEvent::Reveal {
                element_id: "el1".into(),
                t: 1.0,
            },
            TimelineEvent::Hide {
                element_id: "el1".into(),
                t: 5.0,
            },
        ];
        let (pages, script, events) = appearance_fixture(AnimationSpec::new(AnimationKind::Fade, 0.4), evs);
        let input = ti(&pages, &script, &events);
        assert_eq!(input.state_at(4.0).appearance("el1"), 1.0);
        // Hide 瞬间：还完全看得见
        assert_eq!(input.state_at(5.0).appearance("el1"), 1.0);
        // 但可见性立刻变成 false（界面上"还没出现/已消失"的语义一直是硬的）
        assert!(!input.state_at(5.0).is_visible("el1"));
        let mid = input.state_at(5.2).appearance("el1");
        assert!((mid - 0.5).abs() < 1e-6, "got {mid}");
        assert_eq!(input.state_at(5.4).appearance("el1"), 0.0);
        assert_eq!(input.state_at(99.0).appearance("el1"), 0.0);

        // 硬切 Hide：瞬间归零
        let (pages, script, events) = appearance_fixture(
            AnimationSpec::new(AnimationKind::None, 0.4),
            vec![
                TimelineEvent::Reveal {
                    element_id: "el1".into(),
                    t: 1.0,
                },
                TimelineEvent::Hide {
                    element_id: "el1".into(),
                    t: 5.0,
                },
            ],
        );
        let input = ti(&pages, &script, &events);
        assert_eq!(input.state_at(4.999).appearance("el1"), 1.0);
        assert_eq!(input.state_at(5.0).appearance("el1"), 0.0);
    }

    /// 每个元素用自己的动效参数（录制时新增的 Reveal 也遵循元素配置）。
    #[test]
    fn appearance_uses_each_elements_own_spec() {
        use crate::model::element::{AnimationKind, AnimationSpec};
        let mut p = Page::new("p1", "第 1 页");
        let mut slow = Element::text("slow", 0.0, 0.0, 10.0, 10.0, "s");
        slow.hidden_by_default = true;
        slow.animation = AnimationSpec::new(AnimationKind::SlideUp, 1.0);
        let mut fast = Element::text("fast", 0.0, 0.0, 10.0, 10.0, "f");
        fast.hidden_by_default = true;
        fast.animation = AnimationSpec::new(AnimationKind::ZoomPop, 0.2);
        p.elements = vec![slow, fast];
        let events = vec![
            TimelineEvent::Reveal {
                element_id: "slow".into(),
                t: 2.0,
            },
            TimelineEvent::Reveal {
                element_id: "fast".into(),
                t: 2.0,
            },
        ];
        let pages = vec![p];
        let script = ScriptDoc::default();
        let input = ti(&pages, &script, &events);
        // t=2.2：慢的才走到 20%，快的已经完成
        let a_slow = input.state_at(2.2).appearance("slow");
        assert!((a_slow - 0.2).abs() < 1e-6, "got {a_slow}");
        assert_eq!(input.state_at(2.2).appearance("fast"), 1.0);
        assert_eq!(input.state_at(3.0).appearance("slow"), 1.0);
    }

    /// 命中测试与 appearance 的关系：只有"已经完全出现"的元素才可点。
    #[test]
    fn hit_test_requires_completed_appearance() {
        use crate::model::element::{AnimationKind, AnimationSpec};
        let mut p = Page::new("p1", "第 1 页");
        let mut below = Element::text("below", 0.0, 0.0, 200.0, 100.0, "B");
        below.hidden_by_default = false;
        let mut above = Element::text("above", 0.0, 0.0, 200.0, 100.0, "A");
        above.hidden_by_default = true;
        above.z = 9;
        above.animation = AnimationSpec::new(AnimationKind::Fade, 0.4);
        p.elements = vec![below.clone(), above];
        let events = vec![TimelineEvent::Reveal {
            element_id: "above".into(),
            t: 5.0,
        }];
        let pages = vec![p];
        let script = ScriptDoc::default();
        let input = ti(&pages, &script, &events);

        // 动效中途：上面的元素不抢命中，点击穿透到下面那个
        let mid = input.state_at(5.2);
        assert!(mid.is_visible("above"));
        assert!(!mid.is_hittable("above"));
        assert_eq!(
            hit_test_appeared_element(&pages[0], &mid, 50.0, 50.0).as_deref(),
            Some("below")
        );
        // 动效完成：它重新成为最上层命中目标
        let done = input.state_at(5.4);
        assert!(done.is_hittable("above"));
        assert_eq!(
            hit_test_appeared_element(&pages[0], &done, 50.0, 50.0).as_deref(),
            Some("above")
        );
        // 硬切：事件瞬间就可点
        let mut hard = pages[0].elements[1].clone();
        hard.animation = AnimationSpec::new(AnimationKind::None, 0.4);
        let mut p2 = Page::new("p1", "第 1 页");
        p2.elements = vec![below.clone(), hard];
        let pages2 = vec![p2];
        let input2 = ti(&pages2, &script, &events);
        assert!(input2.state_at(5.0).is_hittable("above"));
        // 退场中也一样不抢命中
        let hide_events = vec![
            TimelineEvent::Reveal {
                element_id: "above".into(),
                t: 1.0,
            },
            TimelineEvent::Hide {
                element_id: "above".into(),
                t: 5.0,
            },
        ];
        let input3 = ti(&pages, &script, &hide_events);
        let fading_out = input3.state_at(5.2);
        assert!(!fading_out.is_visible("above"));
        assert!(!fading_out.is_hittable("above"));
        assert_eq!(
            hit_test_appeared_element(&pages[0], &fading_out, 50.0, 50.0).as_deref(),
            Some("below")
        );
    }

    #[test]
    fn show_all_also_fills_appearance() {
        let (pages, script) = fixture();
        let input = TimelineInput {
            pages: &pages,
            strokes: &[],
            script: &script,
            events: &[],
            start_page_index: 0,
        };
        let mut st = input.state_at(f64::INFINITY);
        assert_eq!(st.appearance("el1"), 0.0);
        st.show_all();
        assert_eq!(st.appearance("el1"), 1.0);
        assert_eq!(st.appearance("el3"), 1.0);
        assert!(st.is_hittable("el1"));
    }

    /// 求值不依赖事件数组的排列：拖动刻度时数组会短暂乱序。
    #[test]
    fn state_at_is_order_independent() {
        let (pages, script) = fixture();
        let strokes = fixture_strokes();
        let sorted = events();
        let mut reversed = sorted.clone();
        reversed.reverse();
        let a = TimelineInput {
            pages: &pages,
            strokes: &strokes,
            script: &script,
            events: &sorted,
            start_page_index: 0,
        };
        let b = TimelineInput {
            pages: &pages,
            strokes: &strokes,
            script: &script,
            events: &reversed,
            start_page_index: 0,
        };
        for t in [0.0, 4.9, 5.0, 5.2, 6.0, 9.0, 20.0, 21.5, 30.0, 31.0, 999.0] {
            let (sa, sb) = (a.state_at(t), b.state_at(t));
            assert_eq!(sa.page_index, sb.page_index, "t={t}");
            assert_eq!(sa.section_index, sb.section_index, "t={t}");
            assert_eq!(sa.active_marker, sb.active_marker, "t={t}");
            for id in ["el1", "el2", "el3"] {
                assert_eq!(sa.is_visible(id), sb.is_visible(id), "t={t} id={id}");
                assert_eq!(sa.appearance(id), sb.appearance(id), "t={t} id={id}");
            }
        }
    }

    /// 同一时刻的 Reveal/Hide：Hide 胜出（与排序后的结果一致），顺序无关。
    #[test]
    fn same_time_hide_wins_regardless_of_order() {
        let (pages, script) = fixture();
        let mut evs = vec![
            TimelineEvent::Hide {
                element_id: "el1".into(),
                t: 5.0,
            },
            TimelineEvent::Reveal {
                element_id: "el1".into(),
                t: 5.0,
            },
        ];
        let input = ti(&pages, &script, &evs);
        assert!(!input.state_at(5.0).is_visible("el1"));
        evs.reverse();
        let input = ti(&pages, &script, &evs);
        assert!(!input.state_at(5.0).is_visible("el1"));
    }

    // ---------- 讲稿自动滚动（纯几何） ----------

    #[test]
    fn script_font_and_row_height_follow_level_and_size() {
        // 字号档位越大，字与行高都更大
        for level in [0, 1] {
            let small = script_font_px(level, 0);
            let mid = script_font_px(level, 1);
            let big = script_font_px(level, 2);
            assert!(small < mid && mid < big, "level={level}");
            assert!(script_row_height(level, 0) < script_row_height(level, 2));
        }
        // 完整档每行更高（要放两行）
        assert!(script_row_height(0, 1) > script_row_height(1, 1));
        // 越界档位被钳制，不 panic
        assert_eq!(script_size_scale(-5), SCRIPT_SIZE_SCALES[0]);
        assert_eq!(script_size_scale(99), SCRIPT_SIZE_SCALES[2]);
    }

    #[test]
    fn script_scroll_offset_top_aligns_current_row() {
        let h = 40.0;
        let rows = 10;
        let viewport = 120.0;
        // 内容高度 = 6 + 10*40 + 9*3 + 6 = 439 → 最大偏移 319
        let content_h = 439.0;
        assert_eq!(script_scroll_offset(0, rows, h, viewport), 0.0, "第一段不滚动");
        // 第 2 行贴着顶部：2*(40+3) = 86
        assert_eq!(script_scroll_offset(2, rows, h, viewport), 86.0);
        // 越界下标钳到最后一行的偏移，且不超过最大偏移
        let last = script_scroll_offset(99, rows, h, viewport);
        assert_eq!(last, content_h - viewport);
        assert!(last <= content_h - viewport);
        // 内容装得下 → 不滚动
        assert_eq!(script_scroll_offset(9, 2, h, 400.0), 0.0);
        // 单调不减：越靠后的段落滚动越多
        let mut prev = -1.0;
        for i in 0..rows {
            let v = script_scroll_offset(i, rows, h, viewport);
            assert!(v >= prev, "行 {i} 的偏移应单调不减");
            prev = v;
        }
        // 边界输入不 panic
        assert_eq!(script_scroll_offset(3, 0, h, viewport), 0.0);
        assert_eq!(script_scroll_offset(3, rows, 0.0, viewport), 0.0);
        assert_eq!(script_scroll_offset(3, rows, h, 0.0), 0.0);
    }

    #[test]
    fn approach_converges_without_overshoot() {
        let mut v = 0.0;
        for _ in 0..60 {
            let next = approach(v, 100.0, 0.25, 0.5);
            assert!(next >= v && next <= 100.0, "单调且不过冲：{v} → {next}");
            v = next;
        }
        assert_eq!(v, 100.0, "最终应精确吸附到目标");
        // 目标不变时立刻停住（不抖）
        assert_eq!(approach(100.0, 100.0, 0.25, 0.5), 100.0);
        // 反方向同样收敛
        let mut v = 100.0;
        for _ in 0..60 {
            v = approach(v, 0.0, 0.25, 0.5);
        }
        assert_eq!(v, 0.0);
    }

    // ---------- 波形与时间格式化 ----------
    #[test]
    fn waveform_downsampling() {
        let samples: Vec<f32> = (0..1000).map(|i| if i % 100 == 0 { 1.0 } else { 0.01 }).collect();
        let peaks = waveform_peaks(&samples, 10);
        assert_eq!(peaks.len(), 10);
        assert!(peaks.iter().all(|p| (0.0..=1.0).contains(p)));
        assert!(peaks.iter().any(|p| *p > 0.9));

        let mut norm = vec![0.1f32, 0.05, 0.2];
        normalize_peaks(&mut norm);
        assert!((norm[2] - 1.0).abs() < 1e-6);

        assert!(waveform_peaks(&[], 10).is_empty());
        assert!(waveform_peaks(&[1.0], 0).is_empty());
    }

    #[test]
    fn time_formatting() {
        assert_eq!(format_time(0.0), "00:00.0");
        assert_eq!(format_time(8.42), "00:08.4");
        assert_eq!(format_time(75.5), "01:15.5");
        assert_eq!(format_time(-1.0), "00:00.0");
    }

    #[test]
    fn duration_is_max_of_events_and_strokes() {
        let (pages, script) = fixture();
        let strokes = fixture_strokes();
        let evs = events();
        let input = TimelineInput {
            pages: &pages,
            strokes: &strokes,
            script: &script,
            events: &evs,
            start_page_index: 0,
        };
        // 事件最大 t = 30，笔迹最大 t = 12
        assert_eq!(input.duration(), 30.0);
    }
}
