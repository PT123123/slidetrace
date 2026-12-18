//! `--selftest`：用真实的应用状态机跑一遍 V1 核心闭环，并逐条断言。
//!
//! 这不是单元测试的替代品（`cargo test` 覆盖的是纯函数与存储层），而是
//! **端到端冒烟**：它真的创建 Slint 组件、真的把数据推进 Slint 模型、
//! 真的写 project.json 与 rehearsal.json、真的去 seek 音频时钟，
//! 因此能验证「UI ↔ 状态机 ↔ 存储 ↔ 时间轴」之间的接线没有断。
//!
//! 覆盖的链路（对应 SPEC §25）：
//! ```text
//! 进入演练 → 开始录制 → 快捷键 Reveal（写入时间戳）→ 鼠标画笔迹（逐点带时间）
//! → 空格触发下一个 → 翻页 → 停止录制（落盘为 Rehearsal）
//! → 回放：seek / 点击元素跳回讲话时间 / 点击笔迹跳回写字时间 / 点击讲稿跳转
//! → 演讲模式：不录音的触发
//! ```
//!
//! 借用约定：`AppState` 装在 `RefCell` 里，所以下面每一段都用**短生命周期的
//! 独立 borrow**，绝不在持有一个 borrow 的同时再借一次。

use std::cell::RefCell;
use std::rc::Rc;

use slint::{ComponentHandle, Model};

use crate::app::{AppMode, AppState, AppWindow, Mode, Theme};
use crate::model::element::AnimationKind;
use crate::settings::Settings;
use crate::storage::{ProjectHandle, Store};
use crate::timeline::{
    hit_test_appeared_element, nearest_stroke_time, reveal_time, TimelineEvent,
};

struct Check {
    passed: usize,
    failed: usize,
}

impl Check {
    fn new() -> Self {
        Self {
            passed: 0,
            failed: 0,
        }
    }

    fn ok(&mut self, cond: bool, label: &str, detail: impl std::fmt::Display) {
        if cond {
            self.passed += 1;
        } else {
            self.failed += 1;
        }
        println!("  [{}] {label}  ({detail})", if cond { "PASS" } else { "FAIL" });
    }

    fn near(&mut self, got: f64, want: f64, tol: f64, label: &str) {
        let good = (got - want).abs() <= tol;
        self.ok(good, label, format!("got={got:.3} want={want:.3}"));
    }
}

/// 某个元素中心的页面坐标。
fn element_center(s: &AppState, id: &str) -> (f64, f64) {
    s.project()
        .find_element(id)
        .map(|(_, e)| (e.x + e.w / 2.0, e.y + e.h / 2.0))
        .unwrap_or((0.0, 0.0))
}

/// 在画布上"画"一条笔迹：按下 → 若干次移动 → 抬起。
fn draw_stroke(state: &Rc<RefCell<AppState>>, pts: &[(f64, f64)]) {
    let mut s = state.borrow_mut();
    s.canvas_pointer("down", pts[0].0, pts[0].1);
    drop(s);
    for p in &pts[1..] {
        state.borrow_mut().canvas_pointer("move", p.0, p.1);
        std::thread::sleep(std::time::Duration::from_millis(14));
    }
    let last = *pts.last().unwrap();
    state.borrow_mut().canvas_pointer("up", last.0, last.1);
}

/// 模拟一次"点击"（按下与抬起在同一点 → 无位移 → 判定为点击）。
fn click(state: &Rc<RefCell<AppState>>, x: f64, y: f64) {
    let mut s = state.borrow_mut();
    s.canvas_pointer("down", x, y);
    s.canvas_pointer("up", x, y);
}

pub fn run(store: Store, handle: ProjectHandle) -> Result<(), String> {
    let ui = AppWindow::new().map_err(|e| e.to_string())?;
    let state = Rc::new(RefCell::new(AppState::new(
        ui.clone_strong(),
        store.clone(),
        handle,
    )));
    state.borrow().bind_models();
    crate::app::wire(&ui, &state);

    let mut c = Check::new();

    println!("== 1. 演示项目 ==");
    {
        let s = state.borrow();
        let p = s.project();
        c.ok(p.pages.len() == 3, "3 页", p.pages.len());
        c.ok(p.script.sections.len() == 5, "5 段讲稿", p.script.sections.len());
        c.ok(p.rehearsals.len() == 1, "自带 1 次演练", p.rehearsals.len());
        c.ok(
            p.pages.iter().all(|pg| (2..=3).contains(&pg.elements.len())),
            "每页 2-3 个元素",
            p.pages
                .iter()
                .map(|pg| pg.elements.len())
                .collect::<Vec<_>>()
                .len(),
        );
        c.ok(p.assets.len() == 2, "2 张占位图片", p.assets.len());
    }

    println!("== 2. 制作模式：新建文字 / 编辑 / 删除 ==");
    let created_id;
    {
        let mut s = state.borrow_mut();
        s.set_mode(Mode::Create);
        let (rows, _) = s.model_row_count();
        c.ok(rows == 3, "当前页 3 个元素全部可见", rows);
        s.toolbar("tool-text");
        s.canvas_pointer("down", 200.0, 600.0);
        created_id = s.ui().get_editing_id().to_string();
        c.ok(!created_id.is_empty(), "文字工具新建并进入编辑", &created_id);
        s.commit_edit(created_id.clone(), "自检写入的文字".into());
        let written = s
            .project()
            .find_element(&created_id)
            .and_then(|(_, e)| e.text_content().map(|t| t.to_string()))
            .unwrap_or_default();
        c.ok(written == "自检写入的文字", "文字写入模型", written);
        s.delete_selected();
        c.ok(
            s.project().find_element(&created_id).is_none(),
            "删除选中元素",
            "removed",
        );
    }

    println!("== 3. 演练：录制 + 快捷键触发 + 手写 ==");
    {
        let mut s = state.borrow_mut();
        s.set_mode(Mode::Rehearse);
        c.ok(
            s.ui().get_mode() == AppMode::Rehearse,
            "模式切到演练",
            "rehearse",
        );
        let (rows, strokes) = s.model_row_count();
        c.ok(rows == 3, "未出现的元素显示为带数字键的提示框", rows);
        c.ok(strokes == 0, "录制前没有笔迹", strokes);
        s.toggle_recording();
        c.ok(s.is_recording(), "进入录制状态", s.is_recording());
        println!("  [info] 音频：{}", s.audio_note());
    }

    // 1) 数字键 2 → 触发第 2 个元素
    {
        let mut s = state.borrow_mut();
        s.key_action("2", false, false);
    }
    std::thread::sleep(std::time::Duration::from_millis(40));
    {
        let s = state.borrow();
        let (rows, _) = s.model_row_count();
        c.ok(rows == 3, "触发后元素数不变（提示框变成真内容）", rows);
    }

    // 2) 手写一条折线（逐点带时间戳）
    draw_stroke(
        &state,
        &[
            (100.0, 500.0),
            (160.0, 512.0),
            (220.0, 545.0),
            (280.0, 562.0),
            (340.0, 585.0),
            (400.0, 600.0),
        ],
    );
    {
        let s = state.borrow();
        let (_, strokes) = s.model_row_count();
        c.ok(strokes == 1, "实时笔迹已画到画布", strokes);
    }

    // 3) 空格 → 触发下一个隐藏元素
    {
        let mut s = state.borrow_mut();
        s.key_action("\u{20}", false, false);
    }
    std::thread::sleep(std::time::Duration::from_millis(30));

    // 4) 翻到第 2 页，触发一个元素，再画一条笔迹
    {
        let mut s = state.borrow_mut();
        s.key_action("\u{F703}", false, false); // →
    }
    std::thread::sleep(std::time::Duration::from_millis(30));
    {
        let mut s = state.borrow_mut();
        c.ok(s.project().current_page == 1, "→ 翻到第 2 页", s.project().current_page);
        s.key_action("2", false, false);
    }
    std::thread::sleep(std::time::Duration::from_millis(30));
    draw_stroke(&state, &[(300.0, 300.0), (340.0, 330.0), (380.0, 360.0), (420.0, 400.0)]);
    {
        let mut s = state.borrow_mut();
        s.key_action("\u{F702}", false, false); // ←
    }
    std::thread::sleep(std::time::Duration::from_millis(30));
    {
        let s = state.borrow();
        let (rows, strokes) = s.model_row_count();
        c.ok(s.project().current_page == 0, "← 回到第 1 页", s.project().current_page);
        c.ok(rows == 3, "第 1 页元素数正确", rows);
        c.ok(strokes == 1, "第 1 页的笔迹只显示属于本页的", strokes);
    }

    println!("== 4. 停止录制 → 落盘为 Rehearsal ==");
    let rehearsal_id;
    {
        // 停之前多录一会儿：动效需要一段"出现之后还在继续"的时间轴
        // （动效时长比整段演练还长的录制，元素永远处于"没出现完"的状态）。
        std::thread::sleep(std::time::Duration::from_millis(800));
        let mut s = state.borrow_mut();
        s.toggle_recording();
        c.ok(!s.is_recording(), "已停止录制", "-");
        c.ok(
            s.ui().get_mode() == AppMode::Review,
            "停止后自动进入回放",
            "review",
        );
        let r = s
            .rehearsal()
            .cloned()
            .ok_or_else(|| "停止录制后没有加载到演练".to_string())?;
        rehearsal_id = r.id.clone();
        c.ok(r.events.len() >= 4, "事件数 >= 4", r.events.len());
        c.ok(r.strokes.len() == 2, "笔迹数 == 2", r.strokes.len());
        c.ok(
            r.strokes.iter().all(|st| st.points.len() >= 4),
            "每条笔迹都有多个带时间的点",
            r.strokes
                .iter()
                .map(|st| st.points.len())
                .collect::<Vec<_>>()
                .len(),
        );
        c.ok(
            r.strokes
                .iter()
                .all(|st| st.points.windows(2).all(|w| w[0].t <= w[1].t)),
            "笔迹点时间单调递增",
            "-",
        );
        c.ok(
            r.strokes.iter().any(|st| st.page_id == "p1") && r.strokes.iter().any(|st| st.page_id == "p2"),
            "笔迹记录了所属页面",
            "-",
        );
        c.ok(r.duration > 0.05, "演练时长 > 0.05s", format!("{:.3}", r.duration));
        let reloaded = s
            .load_rehearsal_by_id(&rehearsal_id)
            .ok_or_else(|| "无法从磁盘读回演练".to_string())?;
        c.ok(
            reloaded.events.len() == r.events.len() && reloaded.strokes.len() == r.strokes.len(),
            "rehearsal.json 存盘/读盘往返一致",
            format!(
                "{} events / {} strokes",
                reloaded.events.len(),
                reloaded.strokes.len()
            ),
        );
        let audio = match &reloaded.audio {
            Some(a) => format!("{}Hz/{}ch/{} 帧", a.sample_rate, a.channels, a.frames),
            None => "无".into(),
        };
        println!("  [info] 音频轨道：{audio}");
    }

    println!("== 5. 回放：时间轴 / 空间→时间反查 ==");
    {
        // (a) 拖动时间轴（自检里的录制很短，所以取实际时长的一半）
        let d = state.borrow().rehearsal().map(|r| r.duration).unwrap_or(0.0);
        let target = d * 0.5;
        state.borrow_mut().seek(target);
        let pos = state.borrow().player_position();
        c.near(pos, target, 1e-3, "拖动时间轴定位准确");
    }
    // (b) 点击元素 → 跳回它出现的时间
    let el2_want = {
        let s = state.borrow();
        let events: Vec<TimelineEvent> = s.rehearsal().map(|r| r.events.clone()).unwrap_or_default();
        let want = reveal_time(&events, "el2", f64::INFINITY);
        let (cx, cy) = element_center(&s, "el2");
        drop(s);
        if let Some(want) = want {
            // 先把播放头放到元素已出现之后，否则它不在可见集合里
            state.borrow_mut().seek(want + 0.5);
            click(&state, cx, cy);
            let got = state.borrow().player_position();
            c.near(got, want, 0.02, "点击元素 → 跳到它的 Reveal 时间");
            Some(want)
        } else {
            c.ok(false, "点击元素 → 找不到 Reveal 时间", "-");
            None
        }
    };
    let _ = el2_want;
    // (c) 点击笔迹 → 跳到"当时正在写这一笔"的时间
    {
        let s = state.borrow();
        let r = s.rehearsal().cloned().unwrap_or_else(|| {
            // 理论上不会发生
            crate::model::Rehearsal::new("none", "none", "p1")
        });
        drop(s);
        if let Some(st) = r.strokes.iter().find(|st| st.page_id == "p1").cloned() {
            let mid = st.points[st.points.len() / 2];
            let want_t = nearest_stroke_time(&st, mid.x, mid.y);
            let enter = st.start_time + (st.end_time - st.start_time) * 0.6;
            state.borrow_mut().seek(enter);
            click(&state, mid.x + 1.0, mid.y + 1.0);
            let got = state.borrow().player_position();
            c.near(got, want_t, 0.03, "点击笔迹 → 跳到几何最近点的时间戳");
        } else {
            c.ok(false, "找不到第 1 页的笔迹", "-");
        }
    }
    // (d) 播放 / 暂停 / 回到开头
    {
        let before = state.borrow().player_position();
        state.borrow_mut().play_toggle();
        c.ok(state.borrow().player_is_playing(), "播放已开始", "-");
        std::thread::sleep(std::time::Duration::from_millis(150));
        let after = state.borrow().player_position();
        c.ok(after > before, "播放头在推进", format!("{before:.3} → {after:.3}"));
        state.borrow_mut().play_toggle();
        c.ok(!state.borrow().player_is_playing(), "暂停生效", "-");
        state.borrow_mut().stop_playback();
        let p = state.borrow().player_position();
        c.near(p, 0.0, 1e-6, "回到开头");
    }

    println!("== 6. 讲稿：三档 + 按时间反查段落 ==");
    {
        let (s2_id, level0) = {
            let s = state.borrow();
            (s.project().script.sections[1].id.clone(), s.script_level())
        };
        let want = {
            let s = state.borrow();
            s.rehearsal().and_then(|r| {
                r.events.iter().find_map(|e| match e {
                    TimelineEvent::ScriptMark { section_id, t } if section_id == &s2_id => Some(*t),
                    _ => None,
                })
            })
        };
        {
            let mut s = state.borrow_mut();
            s.ui().set_script_level(2);
            s.script_row_click(1);
        }
        let pos = state.borrow().player_position();
        match want {
            Some(t) => c.near(pos, t, 0.02, "点击讲稿某句 → 跳到该句时间"),
            None => c.ok(false, "第 2 段讲稿应有自动锚点", "-"),
        }
        let lvl = state.borrow().script_level();
        c.ok(lvl == 2 && lvl != level0, "讲稿档位可切换", lvl);
    }

    println!("== 7. 演讲模式（不录音） ==");
    {
        state.borrow_mut().set_mode(Mode::Present);
        c.ok(!state.borrow().is_recording(), "演讲模式不录音", "-");
        let r0 = state.borrow().model_row_count().0;
        c.ok(r0 == 1, "只显示已出现的元素（无提示框）", r0);
        state.borrow_mut().key_action("\u{20}", false, false);
        let r1 = state.borrow().model_row_count().0;
        c.ok(r1 == 2, "空格让下一个元素出现", r1);
        state.borrow_mut().key_action("3", false, false);
        let r2 = state.borrow().model_row_count().0;
        c.ok(r2 == 3, "数字键让元素出现", r2);
        state.borrow_mut().next_page(1);
        c.ok(
            state.borrow().project().current_page == 1,
            "演讲模式可以翻页",
            state.borrow().project().current_page,
        );
    }

    println!("== 8. 保存 / 重新打开项目 ==");
    {
        state.borrow_mut().handle_save();
        let slug = state.borrow().project().id.clone();
        let reopened = store
            .open_project(&slug)
            .map_err(|e| format!("重新打开项目失败：{e}"))?;
        c.ok(
            reopened.project().rehearsals.len() == 2,
            "project.json 记录了 2 次演练",
            reopened.project().rehearsals.len(),
        );
        c.ok(
            reopened.project().script.sections[0].reveal_time.is_some(),
            "讲稿锚点已回写到 project.json",
            format!("{:?}", reopened.project().script.sections[0].reveal_time),
        );
        let latest = reopened
            .load_latest_rehearsal()
            .ok_or_else(|| "无法读回最新演练".to_string())?;
        c.ok(
            latest.id == rehearsal_id,
            "最新演练就是刚才录的那次",
            latest.id.clone(),
        );
    }

    println!("== 9. 出现动效：state_at 给出 appearance（SPEC §17） ==");
    {
        // 这一段刻意切回**演示项目自带的那次演练**（36.5s、事件时间固定），
        // 因为动效需要一个足够长的时间轴：刚录的那次只有几百毫秒，
        // 动效还没走完时间轴就结束了，"动效中途/结束"两个边界根本摆不出来。
        state.borrow_mut().set_mode(Mode::Review);
        state.borrow_mut().select_rehearsal(0);
        let (el_id, t_reveal, kind, dur) = {
            let s = state.borrow();
            let el_id = "el2".to_string();
            let (_, el) = s.project().find_element(&el_id).ok_or("演示项目没有 el2")?;
            let r = s.rehearsal().cloned().ok_or("没有载入演示演练")?;
            let t = r.element_reveal_time(&el_id).ok_or("演示演练里 el2 没有 Reveal")?;
            (el_id, t, el.animation.kind, el.animation.secs())
        };
        c.ok(
            (t_reveal - 4.2).abs() < 1e-6 && kind == AnimationKind::SlideUp,
            "演示演练：el2 在 4.2s 出现、动效为上移 0.5s",
            format!("t={t_reveal} {kind:?}/{dur}s"),
        );

        // 事件之前 / 瞬间 / 中途 / 结束，四个边界的 appearance
        let before = state.borrow().state_at_time(t_reveal - 0.05).appearance(&el_id);
        let at = state.borrow().state_at_time(t_reveal).appearance(&el_id);
        let mid = state
            .borrow()
            .state_at_time(t_reveal + dur * 0.5)
            .appearance(&el_id);
        let after = state
            .borrow()
            .state_at_time(t_reveal + dur + 0.05)
            .appearance(&el_id);
        c.ok(before == 0.0, "动效：事件之前 appearance == 0", before);
        c.near(at as f64, 0.0, 1e-6, "动效：事件瞬间 appearance == 0（刚开始）");
        c.near(mid as f64, 0.5, 0.02, "动效：中途线性插值到 50%");
        c.ok(after == 1.0, "动效：动效结束后 appearance == 1", after);
        // 事件语义没有被动效改掉：事件瞬间 is_visible 就已经是 true
        c.ok(
            state.borrow().state_at_time(t_reveal).is_visible(&el_id),
            "动效：事件瞬间 is_visible 已为 true（appearance 与可见性是两回事）",
            "-",
        );
        // 硬切元素（el8 配置为 None）在事件瞬间就是 1.0
        let (el8_t, el8_at) = {
            let s = state.borrow();
            let t = s
                .rehearsal()
                .and_then(|r| r.element_reveal_time("el8"))
                .ok_or("演示演练里 el8 没有 Reveal")?;
            (t, s.state_at_time(t).appearance("el8"))
        };
        c.ok(
            el8_at == 1.0,
            "动效：硬切元素在事件瞬间 appearance == 1",
            format!("el8 @ {el8_t}s"),
        );

        // 命中测试：动效中途不抢命中，完成后成为命中目标
        let (cx, cy) = element_center(&state.borrow(), &el_id);
        let (hit_mid, hit_done) = {
            let s = state.borrow();
            let st_mid = s.state_at_time(t_reveal + dur * 0.4);
            let st_done = s.state_at_time(t_reveal + dur + 0.2);
            let page = s
                .project()
                .pages
                .get(st_mid.page_index)
                .ok_or("当前页不存在")?;
            (
                hit_test_appeared_element(page, &st_mid, cx, cy),
                hit_test_appeared_element(page, &st_done, cx, cy),
            )
        };
        c.ok(
            hit_mid.is_none(),
            "命中测试：动效未完成时不抢命中（点击穿透）",
            format!("{hit_mid:?}"),
        );
        c.ok(
            hit_done.as_deref() == Some(el_id.as_str()),
            "命中测试：动效完成后成为命中目标",
            format!("{hit_done:?}"),
        );

        // UI 侧真的拿到了 appearance（不是只算出来放着）
        state.borrow_mut().seek(t_reveal + dur * 0.5);
        let vis_mid = state
            .borrow()
            .element_visual(&el_id)
            .map(|v| v.appearance)
            .unwrap_or(-1.0);
        c.ok(
            (0.0..1.0).contains(&vis_mid),
            "渲染模型带着动效中间帧（appearance ∈ (0,1)）",
            format!("{vis_mid:.3}"),
        );
        c.ok(
            state
                .borrow()
                .element_visual(&el_id)
                .map(|v| v.anim.as_str() == "slide_up")
                .unwrap_or(false),
            "渲染模型把动效类型交给了 UI",
            "-",
        );
        state.borrow_mut().seek(t_reveal + dur + 0.2);
        let vis_done = state
            .borrow()
            .element_visual(&el_id)
            .map(|v| v.appearance)
            .unwrap_or(-1.0);
        c.ok(vis_done == 1.0, "动效结束后渲染模型 appearance == 1", vis_done);
    }

    println!("== 10. 时间轴事件编辑：拖动 / 删除 / 撤销重做 / 存盘 ==");
    {
        // 同样用演示演练：事件时间确定（el5 在 25.2s 出现），便于精确断言
        state.borrow_mut().set_mode(Mode::Review);
        state.borrow_mut().select_rehearsal(0);
        let loaded_id = state
            .borrow()
            .rehearsal()
            .map(|r| r.id.clone())
            .ok_or("没有载入演练")?;
        let el_id = "el5".to_string();
        let (t0, duration, pristine, pristine_len) = {
            let s = state.borrow();
            let r = s.rehearsal().ok_or("没有演练")?;
            (
                r.element_reveal_time(&el_id).ok_or("el5 没有 Reveal")?,
                r.duration,
                r.events.clone(),
                r.events.len(),
            )
        };
        // 模拟真实鼠标：轨道宽 1000px，按下 → 右移 → 抬起
        let track_w = 1000.0;
        let x_at = |t: f64| (t / duration) * track_w;
        let t_at = |x: f64| (x / track_w).clamp(0.0, 1.0) * duration;
        let snap = |t: f64| (t.clamp(0.0, duration) / 0.01).round() * 0.01;

        state.borrow_mut().track_pointer("down", x_at(t0), track_w);
        let selected = state.borrow().selected_event();
        c.ok(
            selected.and_then(|i| state.borrow().events().get(i).map(|e| e.label()))
                == Some(format!("出现 {el_id}")),
            "按下刻度即选中该事件（命中判定在 Rust 里）",
            format!("{selected:?}"),
        );
        // 拖动中：画面立刻按新时间求值
        state.borrow_mut().track_pointer("move", x_at(t0 + 1.0), track_w);
        let mid_state = state.borrow().state_at_time(t0 + 0.001);
        c.ok(
            !mid_state.is_visible(&el_id),
            "拖动中 state_at 立刻反映新时间（画面不再提前出现）",
            format!("visible={}", mid_state.is_visible(&el_id)),
        );
        // 抖动检查：拖动中不 seek，播放头不动
        let pos_before = state.borrow().player_position();
        let x_up = x_at(t0) + 40.0;
        state.borrow_mut().track_pointer("move", x_up, track_w);
        c.near(
            state.borrow().player_position(),
            pos_before,
            1e-9,
            "拖动中不 seek（音频不抖）",
        );
        state.borrow_mut().track_pointer("up", x_up, track_w);
        let want_t = snap(t_at(x_up));

        let moved_t = {
            let s = state.borrow();
            let r = s.rehearsal().cloned().ok_or("没有演练")?;
            c.ok(
                crate::timeline::is_sorted(&r.events),
                "松手后事件序列仍然有序",
                "-",
            );
            r.element_reveal_time(&el_id).unwrap_or(-1.0)
        };
        c.near(moved_t, want_t, 0.011, "松手后事件时间 = 拖动到的时间（0.01s 步进）");
        c.ok(
            (moved_t - t0).abs() > 0.5,
            "确实移动了一段距离",
            format!("{t0:.2}s → {moved_t:.2}s"),
        );
        // 松手才 seek：播放头应该落到新时间上
        c.near(
            state.borrow().player_position(),
            moved_t,
            0.02,
            "松手后才 seek 到新时间",
        );
        c.ok(
            state.borrow().history_depth().0 == 1,
            "移动事件进入撤销栈",
            format!("{:?}", state.borrow().history_depth()),
        );
        // 画面/时间轴一致：新时间点该出现，旧时间点不该出现
        state.borrow_mut().seek(moved_t + 0.6);
        c.ok(
            state.borrow().state_at_time(moved_t + 0.6).is_visible(&el_id),
            "按新时间回放：元素在拖后的时间出现",
            "-",
        );
        c.ok(
            !state.borrow().state_at_time(t0 + 0.6).is_visible(&el_id),
            "旧时间点不再出现该元素（没有两套时间）",
            "-",
        );

        // ---- 撤销 / 重做 ----
        let events_after_move = state.borrow().events();
        state.borrow_mut().undo();
        let after_undo = state.borrow().events();
        c.ok(
            after_undo != events_after_move
                && after_undo.iter().any(|e| {
                    matches!(e, TimelineEvent::Reveal { element_id, t }
                        if element_id == &el_id && (t - t0).abs() < 0.011)
                }),
            "撤销把时间轴恢复到编辑前的等价状态",
            format!("{} 个事件", after_undo.len()),
        );
        c.ok(
            state.borrow().history_depth() == (0, 1),
            "撤销后可重做（栈对称）",
            format!("{:?}", state.borrow().history_depth()),
        );
        state.borrow_mut().redo();
        c.ok(
            state.borrow().events() == events_after_move,
            "重做把时间轴恢复到编辑后的状态",
            format!("{} 个事件", state.borrow().events().len()),
        );

        // ---- 删除事件 ----
        let before_len = state.borrow().events().len();
        state.borrow_mut().track_pointer("down", x_at(moved_t), track_w);
        c.ok(
            state.borrow()
                .selected_event()
                .and_then(|i| state.borrow().events().get(i).map(|e| matches!(e, TimelineEvent::Reveal { element_id, .. } if element_id == &el_id)))
                .unwrap_or(false),
            "选中了要删的那个 Reveal",
            format!("{:?}", state.borrow().selected_event()),
        );
        state.borrow_mut().key_action("\u{7f}", false, false); // Delete
        let after_del = state.borrow().events();
        c.ok(
            after_del.len() == before_len - 1,
            "Delete 删掉了一个事件",
            format!("{} → {}", before_len, after_del.len()),
        );
        c.ok(
            after_del.iter().all(
                |e| !matches!(e, TimelineEvent::Reveal { element_id, .. } if element_id == &el_id)
            ),
            "被删的 Reveal 不在时间轴上了",
            "-",
        );
        c.ok(
            !state.borrow().state_at_time(moved_t + 0.6).is_visible(&el_id),
            "删除 Reveal 后该元素在回放里不再出现",
            "-",
        );
        c.ok(
            state
                .borrow()
                .state_at_time(moved_t + 0.6)
                .appearance(&el_id)
                == 0.0,
            "删除后 appearance 恒为 0",
            "-",
        );
        c.ok(
            state.borrow().state_at_time(moved_t + 0.6).is_visible("el6"),
            "同一时刻别的元素不受影响（没有误删）",
            "-",
        );

        // ---- 编辑 → 存盘 → 重载 ----
        let expected = state.borrow().events();
        let reloaded = state
            .borrow()
            .load_rehearsal_by_id(&loaded_id)
            .ok_or("重载演练失败")?;
        c.ok(
            reloaded.events == expected,
            "编辑后的事件序列与 rehearsal.json 完全一致",
            format!("{} 条", reloaded.events.len()),
        );
        // 撤销删除 → 时间轴回到编辑前，磁盘也同步
        state.borrow_mut().undo();
        c.ok(
            state.borrow().events().len() == before_len,
            "撤销删除事件",
            format!("{} 条", state.borrow().events().len()),
        );
        let reloaded2 = state
            .borrow()
            .load_rehearsal_by_id(&loaded_id)
            .ok_or("重载演练失败")?;
        c.ok(
            reloaded2.events == state.borrow().events(),
            "撤销之后磁盘上的时间轴也同步（撤销即存盘）",
            format!("{} 条", reloaded2.events.len()),
        );
        // 编辑不改动时间轴长度（音频才是长度基准）
        c.ok(
            (reloaded2.duration - duration).abs() < 1e-9,
            "编辑事件不改动演练总时长",
            format!("{:.1}s", reloaded2.duration),
        );
        // 把剩下的编辑也撤销掉：时间轴（含磁盘）应回到演示演练的原始状态
        while state.borrow().history_depth().0 > 0 {
            state.borrow_mut().undo();
        }
        let restored = state
            .borrow()
            .load_rehearsal_by_id(&loaded_id)
            .ok_or("重载演练失败")?;
        c.ok(
            restored.element_reveal_time(&el_id) == Some(t0)
                && restored.events.len() == pristine_len
                && restored.events == pristine,
            "全部撤销后时间轴与磁盘都回到初始状态",
            format!("el5 @ {:?} · {} 条", restored.element_reveal_time(&el_id), restored.events.len()),
        );
    }

    println!("== 11. 元素动效配置（Create）+ 讲稿自动滚动 ==");
    {
        // ---- 动效配置 ----
        state.borrow_mut().set_mode(Mode::Create);
        let el_id = state
            .borrow()
            .project()
            .pages
            .first()
            .and_then(|p| p.elements.first())
            .map(|e| e.id.clone())
            .ok_or("演示项目第一页没有元素")?;
        // 走"选中元素 → Inspector 改动效"的真实入口
        state.borrow_mut().select_element(&el_id);
        {
            let mut s = state.borrow_mut();
            s.set_animation_kind("zoom_pop");
            s.nudge_animation_duration(0.05);
        }
        let (kind, dur) = {
            let s = state.borrow();
            s.project()
                .find_element(&el_id)
                .map(|(_, e)| (e.animation.kind, e.animation.secs()))
                .ok_or("找不到元素")?
        };
        c.ok(
            kind == AnimationKind::ZoomPop,
            "Inspector 能改元素动效类型",
            format!("{kind:?}"),
        );
        c.ok(
            (dur - 0.40).abs() < 1e-6,
            "Inspector 能改动效时长（0.35 + 0.05）",
            format!("{dur:.2}s"),
        );
        // UI 侧同步：检查器里的动效选项要指向当前元素
        c.ok(
            state.borrow().ui().get_anim_kind().as_str() == "zoom_pop"
                && state.borrow().ui().get_has_element(),
            "检查器显示的是该元素的动效",
            state.borrow().ui().get_anim_kind().to_string(),
        );
        // 存盘 → 重载：动效配置要能持久化
        state.borrow_mut().set_animation_kind("slide_up");
        let slug = state.borrow().project().id.clone();
        let reopened = store.open_project(&slug).map_err(|e| e.to_string())?;
        let persisted = reopened
            .project()
            .find_element(&el_id)
            .map(|(_, e)| e.animation.kind);
        c.ok(
            persisted == Some(AnimationKind::SlideUp),
            "动效配置写回 project.json 并可重载",
            format!("{persisted:?}"),
        );

        // ---- 讲稿自动滚动 ----
        state.borrow_mut().set_mode(Mode::Review);
        let rows = state.borrow().project().script.sections.len();
        state.borrow_mut().set_script_font_level(2);
        c.ok(
            state.borrow().ui().get_script_font_level() == 2,
            "讲稿字号档位可切换（大）",
            format!("rows={rows}"),
        );
        // 找时间最晚的那个讲稿锚点：它对应的段落一定不靠前，滚动目标应当 > 0
        let anchor = {
            let s = state.borrow();
            let r = s.rehearsal().cloned().ok_or("没有演练")?;
            let mut anchors: Vec<(String, f64)> = r.script_anchors();
            anchors.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
            anchors.last().cloned()
        };
        let anchor = anchor.ok_or("这次演练没有任何讲稿锚点")?;
        let anchor_index = state
            .borrow()
            .project()
            .script
            .section_index(&anchor.0)
            .unwrap_or(0);
        state.borrow_mut().seek(anchor.1 + 0.1);
        state.borrow_mut().set_script_autoscroll(true);
        // 逐帧推进：滚动应当是"逼近"而不是瞬移
        let start = state.borrow().scroll_state().0;
        for _ in 0..120 {
            state.borrow_mut().tick();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let (cur, target, manual) = state.borrow().scroll_state();
        if anchor_index > 0 {
            c.ok(
                target > 0.0,
                "自动滚动：当前段落被顶到面板顶部（目标偏移 > 0）",
                format!(
                    "anchor={} @ {:.1}s target={tail:.1}px",
                    anchor.0,
                    anchor.1,
                    tail = target
                ),
            );
            c.ok(
                start < cur && (cur - target).abs() < 1.0 && !manual,
                "自动滚动：位置平滑收敛到目标（不是瞬移）",
                format!("start={start:.1} cur={cur:.1} target={target:.1}"),
            );
        } else {
            c.ok(
                target == 0.0 && cur == 0.0,
                "自动滚动：停在第一段时不滚动",
                format!("cur={cur:.1}"),
            );
        }
        // 滚回第一段 → 目标回到 0
        state.borrow_mut().seek(0.05);
        for _ in 0..120 {
            state.borrow_mut().tick();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let (cur0, target0, _) = state.borrow().scroll_state();
        c.ok(
            target0 == 0.0 && cur0 <= 1.0,
            "自动滚动：回到第一段时滚回顶部",
            format!("cur={cur0:.1} target={target0:.1}"),
        );
        // 关掉之后不再改动滚动位置（手动浏览优先）
        state.borrow_mut().set_script_autoscroll(false);
        state.borrow_mut().seek(anchor.1 + 0.2);
        let pos_before = state.borrow().scroll_state().0;
        for _ in 0..10 {
            state.borrow_mut().tick();
        }
        c.near(
            state.borrow().scroll_state().0,
            pos_before,
            1e-9,
            "自动滚动关闭后不再滚动（Review 默认不抢滚动条）",
        );

        // ---- 提词器 ----
        state.borrow_mut().set_mode(Mode::Present);
        state.borrow_mut().toggle_teleprompter();
        c.ok(
            state.borrow().teleprompter_open() && state.borrow().ui().get_teleprompter_open(),
            "演讲模式可展开提词器（大字 + 自动滚动）",
            "-",
        );
        state.borrow_mut().toggle_teleprompter();
        c.ok(
            !state.borrow().teleprompter_open(),
            "提词器可再次收起",
            "-",
        );
    }

    println!("\n== 12. 应用级设置（settings.json）与窗口几何 ==");
    {
        let root = store.root().to_path_buf();
        // 记下当前项目，收尾时切回去（本段会新建一个临时项目来验"默认页面尺寸"）
        let original_slug = state
            .borrow()
            .project_json_path()
            .parent()
            .and_then(|d| d.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();

        // ---- 强调色：写进 Theme 全局 → 全应用即时生效 ----
        state.borrow_mut().set_accent_setting("#22c55e");
        let got = state.borrow().ui().global::<Theme>().get_accent();
        c.ok(
            got == slint::Color::from_argb_u8(255, 0x22, 0xc5, 0x5e),
            "强调色写入 Theme 全局（不重启即全局刷新）",
            format!("{got:?}"),
        );
        let reloaded = Settings::load(&root);
        c.ok(
            reloaded.accent == "#22c55e",
            "强调色落盘到 settings.json",
            reloaded.accent.clone(),
        );

        // ---- 设置对话框：打开时把当前设置 + 录音设备列表填进去 ----
        state.borrow_mut().open_settings();
        let (vis, devs) = {
            let s = state.borrow();
            (
                s.ui().get_settings_visible(),
                s.ui().get_settings_audio_devices().row_count(),
            )
        };
        c.ok(vis, "设置对话框可以打开", format!("visible={vis}"));
        c.ok(
            devs >= 1,
            "录音设备列表至少含「默认设备」一项",
            format!("{devs} 项"),
        );
        state.borrow_mut().close_settings();
        c.ok(
            !state.borrow().ui().get_settings_visible(),
            "设置对话框可以关闭",
            "-",
        );

        // ---- 默认页面尺寸：新建项目套用；也能一键应用到当前项目 ----
        state.borrow_mut().set_default_page_size(1920, 1080);
        state.borrow_mut().new_project();
        // 这个临时项目只是为了验证"新建项目套用默认尺寸"，收尾要删掉：
        // 否则它会被下一次启动当成"最近项目"打开，把自检前几段全带偏。
        let temp_dir = state
            .borrow()
            .project_json_path()
            .parent()
            .map(|d| d.to_path_buf());
        let (pw, ph) = {
            let s = state.borrow();
            (s.project().page_size.w, s.project().page_size.h)
        };
        c.ok(
            pw == 1920.0 && ph == 1080.0,
            "新建项目套用设置里的默认页面尺寸",
            format!("{pw:.0} × {ph:.0}"),
        );
        state.borrow_mut().set_default_page_size(1024, 768);
        state.borrow_mut().apply_default_page_to_current();
        let (aw, ah) = {
            let s = state.borrow();
            (s.project().page_size.w, s.project().page_size.h)
        };
        c.ok(
            aw == 1024.0 && ah == 768.0,
            "「应用到当前项目」改掉当前项目页面尺寸",
            format!("{aw:.0} × {ah:.0}"),
        );

        // ---- 默认动效 / 时长：新元素创建时就带上 ----
        state.borrow_mut().set_mode(Mode::Create);
        state.borrow_mut().set_default_anim("none");
        state.borrow_mut().nudge_default_anim_duration(0.05); // 0.35 → 0.40
        state.borrow_mut().toolbar("tool-text");
        click(&state, 120.0, 120.0);
        state.borrow_mut().end_edit();
        let anim = {
            let s = state.borrow();
            let p = s.project();
            p.pages[p.current_page]
                .elements
                .last()
                .map(|e| (e.animation.kind, e.animation.duration))
        };
        c.ok(
            matches!(anim, Some((AnimationKind::None, d)) if (d - 0.40).abs() < 1e-6),
            "新元素套用设置里的默认动效与时长",
            format!("{anim:?}"),
        );

        // ---- 讲稿默认字号（注意：`script_level` 是"完整/提示/关键词"档位，
        //      字号档位是另一个属性 `script_font_level`）----
        state.borrow_mut().set_default_script_font(2);
        c.ok(
            state.borrow().ui().get_script_font_level() == 2,
            "讲稿默认字号可设为「大」，并立刻套用到当前会话",
            state.borrow().ui().get_script_font_level(),
        );

        // ---- 录音设备 ----
        state.borrow_mut().set_audio_device("");
        c.ok(
            state.borrow().settings().audio_input_device.is_empty(),
            "录音设备可切回「默认设备」",
            "-",
        );

        // ---- 自动保存：关掉后制作改动不落盘，Ctrl+S 是唯一出口 ----
        state.borrow_mut().set_mode(Mode::Create);
        if !state.borrow().settings().autosave {
            state.borrow_mut().toggle_autosave();
        }
        state.borrow_mut().handle_save(); // 先写一次作为基准
        let json_path = state.borrow().project_json_path();
        let before = std::fs::read_to_string(&json_path).unwrap_or_default();
        state.borrow_mut().toggle_autosave(); // → 关
        state.borrow_mut().toolbar("tool-text");
        click(&state, 300.0, 300.0);
        state.borrow_mut().end_edit();
        let after = std::fs::read_to_string(&json_path).unwrap_or_default();
        c.ok(
            !before.is_empty() && after == before,
            "关掉自动保存后，制作改动不落盘",
            format!("磁盘仍为 {} 字节", after.len()),
        );
        state.borrow_mut().key_action("s", true, false);
        let forced = std::fs::read_to_string(&json_path).unwrap_or_default();
        c.ok(
            forced != before,
            "Ctrl+S 仍可强制保存（关掉自动保存时的出口）",
            format!("{} → {} 字节", before.len(), forced.len()),
        );
        state.borrow_mut().toggle_autosave();
        c.ok(state.borrow().settings().autosave, "自动保存可以重新打开", "-");

        // ---- 最大化 / 还原：状态与几何都要被记住 ----
        let was = state.borrow().settings().window_maximized;
        state.borrow_mut().toggle_maximize();
        let mid = state.borrow().settings().window_maximized;
        c.ok(
            mid != was,
            "点「最大化」切到最大化态，并记录还原尺寸",
            format!("{was} → {mid}"),
        );
        state.borrow_mut().toggle_maximize();
        let back = state.borrow().settings().window_maximized;
        c.ok(back == was, "再点一次还原", format!("{mid} → {back}"));
        let reloaded2 = Settings::load(&root);
        c.ok(
            reloaded2.window_maximized == back,
            "窗口最大化态落盘（下次启动恢复）",
            format!("maximized={}", reloaded2.window_maximized),
        );
        c.ok(
            reloaded2.window_w > 0 && reloaded2.window_h > 0,
            "窗口尺寸落盘（下次启动恢复尺寸）",
            format!("{}×{}", reloaded2.window_w, reloaded2.window_h),
        );

        // ---- 数据目录：设置里展示的就是真实落盘位置 ----
        // （只断言属性内容：open_data_dir() 会真的拉起资源管理器窗口，自检里不调。）
        {
            let shown = state.borrow().ui().get_settings_data_dir().to_string();
            let actual = state.borrow().data_dir();
            c.ok(
                !shown.is_empty() && shown == actual,
                "设置里展示的数据目录 == 实际落盘位置",
                shown.clone(),
            );
            c.ok(
                shown == root.display().to_string(),
                "数据目录指向 store 根（projects / assets / settings.json 都在这里）",
                shown,
            );
        }

        // ---- 收尾：设置恢复默认 + 切回原项目，别给下一次运行留脏状态 ----
        state.borrow_mut().set_accent_setting("#4c8dff");
        state.borrow_mut().set_default_page_size(1280, 720);
        state.borrow_mut().set_default_anim("fade");
        state.borrow_mut().nudge_default_anim_duration(-0.05);
        state.borrow_mut().set_default_script_font(1);
        if !original_slug.is_empty() {
            state.borrow_mut().open_project(&original_slug);
        }
        if let Some(d) = temp_dir {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    println!("\n== 结果：{} 项通过 / {} 项失败 ==", c.passed, c.failed);
    if c.failed == 0 {
        Ok(())
    } else {
        Err(format!("自检有 {} 项失败", c.failed))
    }
}
