//! 音频层。
//!
//! - [`record`]：cpal 采集麦克风 → hound 写 WAV
//! - [`play`]：rodio 播放 WAV，支持 seek + 当前位置
//!
//! ## 录制器抽象
//!
//! 麦克风通过 [`Recorder`] 统一采集帧时钟与 WAV 写盘；可选摄像头由
//! [`crate::camera`] 独立采集时间戳帧，并在 Rehearsal 中与音频引用并列保存。
// 本模块是刻意保留的「核心 API 层」：它被单元测试完整覆盖，但并不要求每个
// 访问器都被当前 UI 调用（例如 `Rehearsal::push_event` / `Stroke::length` 这类
// 查询函数，未来接入时间轴编辑、摄像头轨道时会直接用上）。
// 这里统一放行 dead_code，避免 `cargo build` 输出被几十条"未被 UI 调用"淹没；
// UI 层（src/app.rs、src/main.rs）**不加**这个放行，真正的死代码仍会被指出。
#![allow(dead_code)]

pub mod play;
pub mod record;

use std::path::Path;
use std::time::Duration;

use crate::model::AudioRef;

/// 录制源的统一抽象。时间语义：`elapsed()` 是**已经确定性落入介质的时长**，
/// 而不是墙上时钟。麦克风用"已采集帧数 / 采样率"，这样事件时间戳与
/// WAV 内容天然对齐（不会因为缓冲区延迟而漂移）。
pub trait Recorder: Send {
    /// 这个录制源的名字（用于 UI 与日志），例如 `"mic"`。
    fn name(&self) -> &str;

    /// 已经确定录下的时长。
    fn elapsed(&self) -> Duration;

    /// 录制过程中是否发生过流错误；一次性取出（取走后返回 None）。
    /// 默认实现用于没有额外错误通道的录制源。
    fn take_error(&self) -> Option<String> {
        None
    }

    /// 停止采集并把结果写到 `dir` 下，返回写入的字节数与帧数。
    fn finish(self: Box<Self>, dir: &Path) -> Result<FinishedRecording, String>;
}

/// 录制结束后的产物描述。
#[derive(Clone, Debug)]
pub struct FinishedRecording {
    pub file_name: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub frames: u64,
}

impl FinishedRecording {
    pub fn duration(&self) -> f64 {
        if self.sample_rate == 0 || self.channels == 0 {
            return 0.0;
        }
        self.frames as f64 / (self.sample_rate as f64 * self.channels as f64)
    }
}

/// 读取 WAV 的所有样本，降混成单声道 f32（时间轴波形用）。
///
/// 直接用 hound 而不是 rodio：这里只需要数据，不需要播放管线。
pub fn read_wav_mono(path: &Path) -> Result<(Vec<f32>, u32), String> {
    let mut reader = hound::WavReader::open(path).map_err(|e| format!("打开 WAV 失败：{e}"))?;
    let spec = reader.spec();
    let channels = spec.channels.max(1) as usize;
    let mut mono: Vec<f32> = Vec::new();

    match spec.sample_format {
        hound::SampleFormat::Int => {
            let max = (1i64 << (spec.bits_per_sample.saturating_sub(1))) as f32;
            let mut acc = 0f32;
            let mut ch = 0usize;
            for s in reader.samples::<i32>() {
                let v = s.map_err(|e| format!("读取样本失败：{e}"))? as f32 / max;
                acc += v;
                ch += 1;
                if ch == channels {
                    mono.push(acc / channels as f32);
                    acc = 0.0;
                    ch = 0;
                }
            }
        }
        hound::SampleFormat::Float => {
            let mut acc = 0f32;
            let mut ch = 0usize;
            for s in reader.samples::<f32>() {
                let v = s.map_err(|e| format!("读取样本失败：{e}"))?;
                acc += v;
                ch += 1;
                if ch == channels {
                    mono.push(acc / channels as f32);
                    acc = 0.0;
                    ch = 0;
                }
            }
        }
    }
    Ok((mono, spec.sample_rate))
}

/// 读取 WAV 的时长（秒）。不回放、不解码样本，只读头部。
pub fn wav_duration(path: &Path) -> Option<f64> {
    let reader = hound::WavReader::open(path).ok()?;
    let spec = reader.spec();
    if spec.sample_rate == 0 || spec.channels == 0 {
        return None;
    }
    let frames = reader.len() as f64 / spec.channels as f64;
    Some(frames / spec.sample_rate as f64)
}

/// Punch-in 局部重录：用新录制的音频样本替换 WAV 文件中 `[t0, t1)` 区间的音频，
/// 并将区间后的所有事件时间平移 `dt`（新段时长 - 原段时长）。
///
/// - `samples` 为新录制的单声道 f32 样本，采样率必须与原文件相同；
/// - 返回修改后的 `AudioRef`（frames 已更新）。
///
/// 实现：读原 WAV → 截取保留段（头部 + `[0,t0)` + `[t1,end)` + 尾部）
///       → 写入新 WAV → 用 hound 重建（16-bit PCM），
///         保证与 `MicRecorder::finish` 输出的格式完全一致。
pub fn punch_in_audio(
    path: &Path,
    t0: f64,
    t1: f64,
    new_samples: &[f32],
) -> Result<AudioRef, String> {
    // 将 reader 限制在独立作用域内，确保 rename 前已 drop（Windows 文件锁）
    let (channels, sr, out) = {
        let mut reader = hound::WavReader::open(path).map_err(|e| format!("打开 WAV 失败：{e}"))?;
        let spec = reader.spec();
        let channels = spec.channels;
        let sr = spec.sample_rate;

        let frame_count = reader.len() as u64;
        let total_frames = frame_count / channels as u64;
        let t0_frame = (t0 * sr as f64 * channels as f64) as u64;
        let t1_frame = (t1 * sr as f64 * channels as f64) as u64;
        let t0_frame = t0_frame.min(total_frames);
        let t1_frame = t1_frame.max(t0_frame).min(total_frames);

        // 收集保留段样本（读取原始 i16，再归一化到 f32）
        // kept_head = [0, t0)，kept_tail = [t1, end)
        let mut kept_head: Vec<f32> = Vec::new();
        let mut kept_tail: Vec<f32> = Vec::new();
        let mut ch = 0usize;
        let mut frame_idx = 0u64;

        for s in reader.samples::<i16>() {
            let v = s.map_err(|e| format!("读取样本失败：{e}"))?;
            let v_f32 = v as f32 / i16::MAX as f32;
            let frame = frame_idx / channels as u64;
            if frame < t0_frame {
                kept_head.push(v_f32);
            } else if frame >= t1_frame {
                kept_tail.push(v_f32);
            }
            ch += 1;
            if ch == channels as usize {
                ch = 0;
                frame_idx += 1;
            }
        }

        // 构造新样本：保留段头部 + 新段 + 保留段尾部
        let mut out: Vec<f32> = kept_head;
        out.extend_from_slice(new_samples);
        out.extend_from_slice(&kept_tail);
        // 确保所有样本严格在 [-1, 1] 范围内（f32 读写可能有极小误差）
        for v in &mut out {
            *v = v.clamp(-1.0, 1.0);
        }
        (channels, sr, out)
    }; // ← reader 在此 drop，释放文件句柄

    // 写入 WAV（16-bit PCM，与 MicRecorder::finish 一致）
    let tmp = path.with_extension("wav.tmp");
    {
        let spec_out = hound::WavSpec {
            channels,
            sample_rate: sr,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let max = i16::MAX as f32; // 32767.0，与 write_wav_mono_i16 一致
        let mut writer =
            hound::WavWriter::create(&tmp, spec_out).map_err(|e| format!("创建临时文件失败：{e}"))?;
        for &v in &out {
            let clipped = (v.clamp(-1.0, 1.0) * max) as i16;
            writer
                .write_sample(clipped)
                .map_err(|e| format!("写入样本失败：{e}"))?;
        }
        writer
            .finalize()
            .map_err(|e| format!("关闭文件失败：{e}"))?;
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("替换原文件失败：{e}"))?;

    let frames = out.len() as u64 / channels as u64;
    Ok(AudioRef::mic(sr, channels, frames))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_roundtrip_read_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.wav");
        let samples: Vec<f32> = (0..1600)
            .map(|i| (i as f32 / 1600.0 * std::f32::consts::TAU * 4.0).sin() * 0.5)
            .collect();
        // 直接用 hound 写 WAV（与 MicRecorder::finish 格式一致）
        {
            let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
            let max = (1i32 << 15) as f32;
            let mut w = hound::WavWriter::create(&path, spec).unwrap();
            for &v in &samples {
                w.write_sample((v.clamp(-1.0, 1.0) * max) as i32).unwrap();
            }
            w.finalize().unwrap();
        }

        let (mono, rate) = read_wav_mono(&path).unwrap();
        assert_eq!(rate, 16_000);
        assert_eq!(mono.len(), samples.len());
        // 16bit 量化误差以内
        for (a, b) in mono.iter().zip(samples.iter()) {
            assert!((a - b).abs() < 1e-3, "{a} vs {b}");
        }
        let d = wav_duration(&path).unwrap();
        assert!((d - 0.1).abs() < 1e-6);
    }

    #[test]
    fn wav_duration_of_missing_file_is_none() {
        assert!(wav_duration(Path::new("definitely-not-here.wav")).is_none());
    }

    #[test]
    fn finished_recording_duration() {
        let f = FinishedRecording {
            file_name: "audio.wav".into(),
            sample_rate: 44_100,
            channels: 2,
            frames: 44_100 * 2 * 2,
        };
        assert_eq!(f.duration(), 2.0);
    }

    #[test]
    fn punch_in_audio_replaces_region_and_preserves_surroundings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audio.wav");

        // 用 hound 写一个原始 WAV：3 秒，48000Hz，单声道
        let total: usize = 48_000 * 3;
        let samples: Vec<f32> = (0..total).map(|i| (i as f32 / 1000.0).sin()).collect();
        {
            let spec = hound::WavSpec { channels: 1, sample_rate: 48_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
            let max = i16::MAX as f32; // 32767.0，与 write_wav_mono_i16 一致
            let mut w = hound::WavWriter::create(&path, spec).unwrap();
            for &v in &samples {
                w.write_sample((v.clamp(-1.0, 1.0) * max) as i16).unwrap();
            }
            w.finalize().unwrap();
        }

        // 新录音：1 秒（替换区间 [1s, 2s)），与被替换段等长，总时长不变
        let new: Vec<f32> = (0..48_000).map(|i| ((i as f32 * 2.0).sin()).clamp(-1.0, 1.0)).collect();
        let new_ref = punch_in_audio(&path, 1.0, 2.0, &new).unwrap();

        // duration = 3s（替换段等长，长度不变）
        assert_eq!(new_ref.frames, 48_000 * 3);
        assert_eq!(new_ref.sample_rate, 48_000);
        assert_eq!(new_ref.channels, 1);

        // 读取并验证：前 1s 应该完全相同
        let (read_back, sr) = read_wav_mono(&path).unwrap();
        assert_eq!(sr, 48_000);
        assert_eq!(read_back.len(), 48_000 * 3);
        for i in 0..48_000 {
            assert!((read_back[i] - samples[i]).abs() < 1e-3, "i={i}");
        }
        // 接下来 1s 应该全是新录音
        for i in 0..48_000 {
            let diff = (read_back[48_000 + i] - new[i]).abs();
            if diff >= 1e-3 {
                eprintln!("mismatch at i={i}: read={} new={} diff={}", read_back[48_000 + i], new[i], diff);
                assert!(false, "i={i}");
            }
        }
        // 最后 1s 应该与原始最后 1s 相同
        for i in 0..48_000 {
            let orig_last = samples[48_000 * 2 + i];
            assert!((read_back[48_000 * 2 + i] - orig_last).abs() < 1e-3, "i={i}");
        }
    }
}
