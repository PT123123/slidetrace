use serde::{Deserialize, Serialize};

/// 元素 id。使用可读字符串（`el3`）而不是 UUID，方便人工检查 project.json。
pub type ElementId = String;

/// 元素出现 / 消失的动效类型。
///
/// SPEC §17 把"动画"定义成**某个视觉内容在时间轴上的状态变化**，因此这里的
/// 类型不是"播放器里的一段特效"，而是"`state_at(t)` 里 appearance 从 0 到 1 的
/// 插值方式"：时间轴求值负责给出进度，UI 只负责把进度画出来。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnimationKind {
    /// 硬切：事件瞬间就完成（appearance 直接跳到 0 / 1，没有中间帧）。
    None,
    /// 淡入淡出。
    Fade,
    /// 自下轻微上移 + 淡入。
    SlideUp,
    /// 轻微放大 + 淡入。
    ZoomPop,
}

impl Default for AnimationKind {
    fn default() -> Self {
        AnimationKind::Fade
    }
}

impl AnimationKind {
    /// 与 Slint 之间传递用的稳定短标识（`ui/canvas.slint` 按它选择变换方式）。
    pub fn as_str(self) -> &'static str {
        match self {
            AnimationKind::None => "none",
            AnimationKind::Fade => "fade",
            AnimationKind::SlideUp => "slide_up",
            AnimationKind::ZoomPop => "zoom_pop",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "none" => AnimationKind::None,
            "slide_up" => AnimationKind::SlideUp,
            "zoom_pop" => AnimationKind::ZoomPop,
            _ => AnimationKind::Fade,
        }
    }

    /// Inspector 里显示的中文名。
    pub fn label(self) -> &'static str {
        match self {
            AnimationKind::None => "硬切",
            AnimationKind::Fade => "淡入",
            AnimationKind::SlideUp => "上移",
            AnimationKind::ZoomPop => "放大",
        }
    }

    /// Inspector 里可选的四种动效（顺序即 UI 顺序）。
    pub const ALL: [AnimationKind; 4] = [
        AnimationKind::None,
        AnimationKind::Fade,
        AnimationKind::SlideUp,
        AnimationKind::ZoomPop,
    ];
}

/// 默认动效时长（秒）。
///
/// 选 0.35s 是刻意的：旧项目文件没有 `animation` 字段，会被 `#[serde(default)]`
/// 补成"淡入 0.35s"。比硬切更贴近 SPEC §17 的意图（内容"出现"而不是"闪一下"），
/// 又短到不会让人等——真正需要绝对硬切的项目可以在 Inspector 里选「硬切」。
pub const DEFAULT_ANIMATION_DURATION: f64 = 0.35;

/// 元素的动效参数。**纯数据**：插值逻辑在 [`AnimationSpec::progress_in`] /
/// [`AnimationSpec::progress_out`] 里，它们只依赖"事件发生后过了多久"，
/// 因此 `state_at(t)` 依然是纯函数。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnimationSpec {
    #[serde(default)]
    pub kind: AnimationKind,
    /// 动效时长（秒）。`<= 0` 与 `None` 等价：硬切。
    #[serde(default = "default_animation_duration")]
    pub duration: f64,
}

fn default_animation_duration() -> f64 {
    DEFAULT_ANIMATION_DURATION
}

impl Default for AnimationSpec {
    fn default() -> Self {
        Self {
            kind: AnimationKind::default(),
            duration: DEFAULT_ANIMATION_DURATION,
        }
    }
}

impl AnimationSpec {
    pub fn new(kind: AnimationKind, duration: f64) -> Self {
        Self { kind, duration }
    }

    /// 归一化时长：负数 / NaN / 无穷 → 0（0 表示硬切）。
    pub fn secs(&self) -> f64 {
        if !self.duration.is_finite() {
            0.0
        } else {
            self.duration.max(0.0)
        }
    }

    /// 是否硬切（`None` 或时长为 0）。
    pub fn is_instant(&self) -> bool {
        self.kind == AnimationKind::None || self.secs() <= f64::EPSILON
    }

    /// **出现进度**：`dt` = 当前时间 − Reveal 事件时间（`dt < 0` 视为 0）。
    ///
    /// 语义边界（单测逐个钉住）：
    /// - `dt < 0`（事件还没发生）→ 0.0
    /// - `dt = 0`（事件瞬间）→ 0.0（动效刚开始），但硬切直接是 1.0
    /// - `0 < dt < duration` → `dt / duration` 线性插值
    /// - `dt >= duration`（动效结束）→ 1.0
    pub fn progress_in(&self, dt: f64) -> f32 {
        if self.is_instant() {
            return if dt >= 0.0 { 1.0 } else { 0.0 };
        }
        if !dt.is_finite() {
            return if dt > 0.0 { 1.0 } else { 0.0 };
        }
        (dt / self.secs()).clamp(0.0, 1.0) as f32
    }

    /// **退场进度**：`dt` = 当前时间 − Hide 事件时间（`dt < 0` 视为 0）。
    ///
    /// 与 [`AnimationSpec::progress_in`] 对称：事件是"过渡的起点"，所以
    /// - `dt = 0`（Hide 瞬间）→ 1.0（此刻还完全看得见）
    /// - `dt >= duration` → 0.0（已经看不见）
    /// - 硬切：`dt = 0` 就已经是 0.0
    pub fn progress_out(&self, dt: f64) -> f32 {
        if self.is_instant() {
            return if dt >= 0.0 { 0.0 } else { 1.0 };
        }
        if !dt.is_finite() {
            return if dt > 0.0 { 0.0 } else { 1.0 };
        }
        (1.0 - dt / self.secs()).clamp(0.0, 1.0) as f32
    }
}

/// 元素的**空间**描述。时间维度一律由 `TimelineEvent` 承担。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Element {
    pub id: ElementId,
    pub kind: ElementKind,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// 层级：数值越大越靠上。命中测试按 (z, 数组顺序) 取最上面的。
    #[serde(default)]
    pub z: i32,
    #[serde(default)]
    pub style: ElementStyle,
    /// 录制开始时是否默认隐藏。`true` 表示"必须按快捷键才会出现"。
    #[serde(default)]
    pub hidden_by_default: bool,
    /// 出现 / 消失的动效。旧项目文件没有这个字段 → 默认「淡入 0.35s」。
    #[serde(default)]
    pub animation: AnimationSpec,
}

impl Element {
    pub fn text(id: impl Into<String>, x: f64, y: f64, w: f64, h: f64, text: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: ElementKind::Text { text: text.into() },
            x,
            y,
            w,
            h,
            z: 0,
            style: ElementStyle::default(),
            hidden_by_default: true,
            animation: AnimationSpec::default(),
        }
    }

    pub fn image(
        id: impl Into<String>,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        asset: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            kind: ElementKind::Image { asset: asset.into() },
            x,
            y,
            w,
            h,
            z: 0,
            style: ElementStyle::default(),
            hidden_by_default: true,
            animation: AnimationSpec::default(),
        }
    }

    /// 元素文本（仅 Text 有）。用于日志 / 命中提示。
    pub fn text_content(&self) -> Option<&str> {
        match &self.kind {
            ElementKind::Text { text } => Some(text),
            _ => None,
        }
    }

    /// 图片元素引用的 asset 名称（相对 `assets/`，或绝对路径）。
    pub fn asset_name(&self) -> Option<&str> {
        match &self.kind {
            ElementKind::Image { asset } => Some(asset),
            _ => None,
        }
    }

    pub fn set_text(&mut self, new_text: impl Into<String>) {
        if let ElementKind::Text { text } = &mut self.kind {
            *text = new_text.into();
        }
    }

    /// 点是否落在元素矩形内（坐标系为页面坐标系）。
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }

    pub fn rect(&self) -> (f64, f64, f64, f64) {
        (self.x, self.y, self.w, self.h)
    }

    /// 归一化：宽度/高度不允许为负，避免拖动时出现"反向矩形"。
    pub fn clamp_size(&mut self, min_w: f64, min_h: f64) {
        self.w = self.w.max(min_w);
        self.h = self.h.max(min_h);
    }

    /// 该元素出现 / 消失时使用的动效参数。
    pub fn animation(&self) -> AnimationSpec {
        self.animation
    }

    pub fn set_animation_kind(&mut self, kind: AnimationKind) {
        self.animation.kind = kind;
    }

    /// 设置动效时长并对上限做钳制（Inspector 的 ± 按钮不走任意输入）。
    pub fn set_animation_duration(&mut self, secs: f64) {
        self.animation.duration = clamp_animation_duration(secs);
    }
}

/// 动效时长的合法区间（秒）：太短看不见，太长会拖慢节奏。
pub const MIN_ANIMATION_DURATION: f64 = 0.0;
pub const MAX_ANIMATION_DURATION: f64 = 3.0;

/// 把任意时长钳到 `[0, 3]`，并对 NaN 兜底。
pub fn clamp_animation_duration(secs: f64) -> f64 {
    if !secs.is_finite() {
        return DEFAULT_ANIMATION_DURATION;
    }
    secs.clamp(MIN_ANIMATION_DURATION, MAX_ANIMATION_DURATION)
}

/// 元素类型。`Shape` 是 V1 预留的扩展位（SPEC §17 的 Temporal Visual Event 未来可覆盖箭头/高亮）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ElementKind {
    Text { text: String },
    Image { asset: String },
    /// V1 未实现渲染，仅保留数据位。（见 README「未实现项」）
    Shape { shape: ShapeKind },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShapeKind {
    Rect,
    Ellipse,
    Arrow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

impl Default for TextAlign {
    fn default() -> Self {
        TextAlign::Left
    }
}

/// 元素样式。颜色统一用 `#RRGGBB` 字符串，避免模型层依赖 slint 类型。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ElementStyle {
    pub color: String,
    pub font_size: f64,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub align: TextAlign,
    /// 背景色；`None` 表示透明。
    #[serde(default)]
    pub background: Option<String>,
}

impl Default for ElementStyle {
    fn default() -> Self {
        Self {
            color: "#1f2933".to_string(),
            font_size: 28.0,
            bold: false,
            align: TextAlign::Left,
            background: None,
        }
    }
}

/// 把 `#RRGGBB` / `#AARRGGBB` 解析成 (r, g, b, a)。
///
/// 自己解析而不是依赖 slint 的 `Color::from_str`，这样模型层保持无 UI 依赖。
pub fn parse_hex_color(s: &str) -> Option<(u8, u8, u8, u8)> {
    let h = s.strip_prefix('#')?;
    let hex = |i: usize, n: usize| u8::from_str_radix(&h[i..i + n], 16).ok();
    match h.len() {
        3 => {
            let r = hex(0, 1)?;
            let g = hex(1, 1)?;
            let b = hex(2, 1)?;
            // #abc → #aabbcc
            Some((r * 17, g * 17, b * 17, 255))
        }
        6 => Some((hex(0, 2)?, hex(2, 2)?, hex(4, 2)?, 255)),
        8 => Some((hex(2, 2)?, hex(4, 2)?, hex(6, 2)?, hex(0, 2)?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_colors_parse() {
        assert_eq!(parse_hex_color("#ff8800"), Some((255, 136, 0, 255)));
        assert_eq!(parse_hex_color("#f80"), Some((255, 136, 0, 255)));
        assert_eq!(parse_hex_color("#80ff8800"), Some((255, 136, 0, 128)));
        assert_eq!(parse_hex_color("nope"), None);
        assert_eq!(parse_hex_color("#12345"), None);
    }

    #[test]
    fn contains_and_clamp() {
        let mut e = Element::text("el1", 10.0, 20.0, 100.0, 50.0, "hi");
        assert!(e.contains(10.0, 20.0));
        assert!(e.contains(110.0, 70.0));
        assert!(!e.contains(111.0, 70.0));
        e.w = -5.0;
        e.h = 0.0;
        e.clamp_size(4.0, 4.0);
        assert_eq!((e.w, e.h), (4.0, 4.0));
    }

    // ---------- 动效（验收标准：出现进度插值含边界） ----------

    #[test]
    fn animation_default_is_fade_with_reasonable_duration() {
        let d = AnimationSpec::default();
        assert_eq!(d.kind, AnimationKind::Fade);
        assert_eq!(d.duration, DEFAULT_ANIMATION_DURATION);
        // 新建元素默认带上它，Inspector 与回放才有东西可用
        assert_eq!(Element::text("a", 0., 0., 1., 1., "x").animation(), d);
        assert_eq!(
            Element::image("b", 0., 0., 1., 1., "p.png").animation(),
            d
        );
    }

    #[test]
    fn animation_kind_string_roundtrip() {
        for k in AnimationKind::ALL {
            assert_eq!(AnimationKind::parse(k.as_str()), k);
            assert!(!k.label().is_empty());
        }
        // 未知字符串退化为默认值，而不是 panic（UI 传错也不会崩）
        assert_eq!(AnimationKind::parse("nope"), AnimationKind::Fade);
        assert_eq!(AnimationKind::parse(""), AnimationKind::Fade);
    }

    #[test]
    fn progress_in_boundaries() {
        let a = AnimationSpec::new(AnimationKind::Fade, 0.4);
        // 事件之前
        assert_eq!(a.progress_in(-1.0), 0.0);
        assert_eq!(a.progress_in(-1e-9), 0.0);
        // 事件瞬间：动效刚开始
        assert_eq!(a.progress_in(0.0), 0.0);
        // 中途：线性插值
        assert!((a.progress_in(0.2) - 0.5).abs() < 1e-6);
        assert!((a.progress_in(0.1) - 0.25).abs() < 1e-6);
        // 动效结束（含正好结束的那一刻）
        assert_eq!(a.progress_in(0.4), 1.0);
        assert_eq!(a.progress_in(10.0), 1.0);
        // 不会被插值到区间外
        assert!((0.0..=1.0).contains(&a.progress_in(0.3999)));
    }

    #[test]
    fn progress_out_boundaries() {
        let a = AnimationSpec::new(AnimationKind::Fade, 0.4);
        // 事件之前（还没开始消失）
        assert_eq!(a.progress_out(-1.0), 1.0);
        // Hide 瞬间：此刻还完全看得见，然后才开始退场
        assert_eq!(a.progress_out(0.0), 1.0);
        assert!((a.progress_out(0.2) - 0.5).abs() < 1e-6);
        assert_eq!(a.progress_out(0.4), 0.0);
        assert_eq!(a.progress_out(100.0), 0.0);
    }

    #[test]
    fn instant_animation_is_a_hard_cut() {
        for a in [
            AnimationSpec::new(AnimationKind::None, 0.35),
            AnimationSpec::new(AnimationKind::Fade, 0.0),
            AnimationSpec::new(AnimationKind::Fade, -1.0),
            AnimationSpec::new(AnimationKind::SlideUp, f64::NAN),
        ] {
            assert!(a.is_instant(), "{a:?} 应视为硬切");
            // 硬切：事件瞬间就已经完成，没有中间帧
            assert_eq!(a.progress_in(0.0), 1.0);
            assert_eq!(a.progress_in(0.001), 1.0);
            assert_eq!(a.progress_out(0.0), 0.0);
        }
        // 事件之前仍然是"没出现 / 还看得见"
        let none = AnimationSpec::new(AnimationKind::None, 0.35);
        assert_eq!(none.progress_in(-0.001), 0.0);
        assert_eq!(none.progress_out(-0.001), 1.0);
    }

    #[test]
    fn animation_duration_is_clamped() {
        assert_eq!(clamp_animation_duration(5.0), MAX_ANIMATION_DURATION);
        assert_eq!(clamp_animation_duration(-2.0), 0.0);
        assert_eq!(clamp_animation_duration(f64::NAN), DEFAULT_ANIMATION_DURATION);
        let mut e = Element::text("a", 0., 0., 1., 1., "x");
        e.set_animation_kind(AnimationKind::ZoomPop);
        e.set_animation_duration(99.0);
        assert_eq!(e.animation().kind, AnimationKind::ZoomPop);
        assert_eq!(e.animation().duration, MAX_ANIMATION_DURATION);
    }

    /// 回归：旧 project.json 里没有 `animation` 字段，必须仍然能读，且落到默认动效。
    #[test]
    fn legacy_element_json_without_animation_loads() {
        let legacy = r#"{
            "id": "el1",
            "kind": { "type": "text", "text": "旧文字" },
            "x": 10.0, "y": 20.0, "w": 100.0, "h": 40.0
        }"#;
        let el: Element = serde_json::from_str(legacy).expect("旧格式元素应能反序列化");
        assert_eq!(el.text_content(), Some("旧文字"));
        assert_eq!(el.z, 0);
        assert!(!el.hidden_by_default);
        assert_eq!(el.animation, AnimationSpec::default());

        // 显式写了但只写了 kind（缺少 duration）也要能读
        let partial = r#"{
            "id": "el2",
            "kind": { "type": "image", "asset": "a.png" },
            "x": 0.0, "y": 0.0, "w": 1.0, "h": 1.0,
            "animation": { "kind": "none" }
        }"#;
        let el2: Element = serde_json::from_str(partial).unwrap();
        assert_eq!(el2.animation.kind, AnimationKind::None);
        assert_eq!(el2.animation.duration, DEFAULT_ANIMATION_DURATION);
    }

    /// 动效参数也要能无损往返（否则存盘一次动效就丢了）。
    #[test]
    fn animation_survives_json_roundtrip() {
        let mut el = Element::text("el1", 0., 0., 10., 10., "x");
        el.set_animation_kind(AnimationKind::SlideUp);
        el.set_animation_duration(0.6);
        let text = serde_json::to_string(&el).unwrap();
        let back: Element = serde_json::from_str(&text).unwrap();
        assert_eq!(back, el);
        assert!(text.contains("slide_up"));
    }
}
