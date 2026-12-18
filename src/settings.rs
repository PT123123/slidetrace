//! 应用级设置（全局偏好），持久化到 `<root>/settings.json`。
//!
//! 与 `project.json`（项目级数据）分开：设置跨项目生效，例如窗口几何、
//! 默认页面尺寸、默认动效、讲稿字号、录音设备、自动保存、主题强调色等。
//! 读取失败（文件不存在 / 损坏）时回退到 [`Settings::default`]，不会让程序起不来。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

const MAX_DIM: f64 = 4096.0;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    // ---- 窗口几何（restore 态；最大化时记录的是最大化前的尺寸/位置） ----
    pub window_x: i32,
    pub window_y: i32,
    pub window_w: u32,
    pub window_h: u32,
    pub window_maximized: bool,

    // ---- 默认页面尺寸（新建项目时生效；也可用设置里的按钮应用到当前项目） ----
    pub page_w: f64,
    pub page_h: f64,

    // ---- 新元素默认动效 ----
    pub anim_kind: String, // "none" | "fade" | "slide_up" | "zoom_pop"
    pub anim_duration: f64,

    // ---- 讲稿默认字号档位 0/1/2 ----
    pub script_font_level: i32,

    // ---- 录音设备（"" = 默认输入设备） ----
    pub audio_input_device: String,

    // ---- optional webcam capture for new rehearsals ----
    pub camera_enabled: bool,

    // ---- 自动保存（制作模式改动后是否立刻落盘） ----
    pub autosave: bool,

    // ---- 主题强调色（#RRGGBB） ----
    pub accent: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            // i32::MAX 哨兵：表示"未设定"，启动时让窗口管理器自己定位
            window_x: i32::MAX,
            window_y: i32::MAX,
            window_w: 1440,
            window_h: 920,
            window_maximized: false,
            page_w: crate::model::DEFAULT_PAGE_WIDTH,
            page_h: crate::model::DEFAULT_PAGE_HEIGHT,
            anim_kind: "fade".into(),
            anim_duration: crate::model::element::DEFAULT_ANIMATION_DURATION,
            script_font_level: 1,
            audio_input_device: String::new(),
            camera_enabled: false,
            autosave: true,
            accent: "#4c8dff".into(),
        }
    }
}

impl Settings {
    pub fn load(root: &PathBuf) -> Self {
        let path = root.join("settings.json");
        match std::fs::read_to_string(&path) {
            Ok(s) => serde_json::from_str(&s).unwrap_or_else(|e| {
                eprintln!("[settings] 读取失败，使用默认：{e}");
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self, root: &PathBuf) {
        let _ = std::fs::create_dir_all(root);
        match serde_json::to_string_pretty(self) {
            Ok(text) => {
                let path = root.join("settings.json");
                let tmp = root.join("settings.json.tmp");
                if std::fs::write(&tmp, &text).is_ok() {
                    let _ = std::fs::rename(&tmp, &path);
                }
            }
            Err(e) => eprintln!("[settings] 序列化失败：{e}"),
        }
    }

    pub fn clamped_page(&self) -> (f64, f64) {
        let w = self.page_w.clamp(320.0, MAX_DIM);
        let h = self.page_h.clamp(240.0, MAX_DIM);
        (w, h)
    }

    pub fn clamped_anim_duration(&self) -> f64 {
        self.anim_duration.clamp(0.0, crate::model::element::MAX_ANIMATION_DURATION)
    }
}
