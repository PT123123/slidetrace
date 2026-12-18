//! Optional webcam capture, stored as timestamped JPEG frames.
//! The camera runs on its own thread so microphone, canvas and input events keep running.
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use nokhwa::pixel_format::RgbFormat;
use nokhwa::utils::{ApiBackend, RequestedFormat, RequestedFormatType};
use nokhwa::{query, Camera};

use crate::model::{CameraFileStatus, VideoRef};

pub const CAMERA_FILE_NAME: &str = "camera/manifest.json";
const FRAME_DIR: &str = "camera/frames";
const INDEX_FILE: &str = "camera/frames.csv";
pub struct CameraTrack;

#[derive(Clone, Debug, PartialEq)]
pub struct CameraDeviceInfo {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub fps: f32,
}

#[derive(Default)]
struct CaptureStats {
    frames: u64,
    dropped: u64,
    duration: f64,
    error: Option<String>,
}

/// A live camera recorder. `elapsed` is based on captured frame timestamps.
pub struct CameraRecorder {
    stop: Arc<AtomicBool>,
    stats: Arc<Mutex<CaptureStats>>,
    worker: Option<JoinHandle<()>>,
    dir: PathBuf,
    device: CameraDeviceInfo,
    finalized: bool,
}

impl CameraRecorder {
    pub fn start(rehearsal_dir: &Path, record_origin: Instant) -> Result<Self, String> {
        let dir = rehearsal_dir.join("camera");
        let frame_dir = rehearsal_dir.join(FRAME_DIR);
        let camera_index = query(ApiBackend::Auto)
            .map_err(|e| format!("枚举摄像头失败：{e}"))?
            .into_iter()
            .next()
            .ok_or_else(|| "没有可用的摄像头".to_string())?
            .index().clone();
        let manifest_dir = dir.clone();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let record_dir = rehearsal_dir.to_path_buf();

        let stop = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(Mutex::new(CaptureStats::default()));
        let worker_stop = Arc::clone(&stop);
        let worker_stats = Arc::clone(&stats);
        let worker = thread::Builder::new()
            .name("slidetrace-camera-capture".into())
            .spawn(move || {
                let setup = (|| -> Result<(Camera, CameraDeviceInfo, BufWriter<File>), String> {
                    let mut camera = Camera::new(
                        camera_index,
                        RequestedFormat::new::<RgbFormat>(RequestedFormatType::AbsoluteHighestFrameRate),
                    ).map_err(|e| format!("打开摄像头失败（可能未授权或设备被占用）：{e}"))?;
                    camera.open_stream().map_err(|e| format!("启动摄像头失败（请检查系统相机权限）：{e}"))?;
                    fs::create_dir_all(&frame_dir).map_err(|e| format!("创建摄像头媒体目录失败：{e}"))?;
                    let device_info = query(ApiBackend::Auto).map_err(|e| format!("读取摄像头信息失败：{e}"))?
                        .into_iter().next().ok_or_else(|| "摄像头设备已不可用".to_string())?;
                    let device = CameraDeviceInfo {
                        name: device_info.human_name(), width: camera.resolution().width(),
                        height: camera.resolution().height(), fps: camera.frame_rate() as f32,
                    };
                    write_manifest(&manifest_dir, &VideoRef {
                        file: CAMERA_FILE_NAME.to_string(), frame_count: 0, duration: 0.0,
                        dropped_frames: 0, status: CameraFileStatus::Capturing, error: None,
                    })?;
                    let mut index = BufWriter::new(File::create(record_dir.join(INDEX_FILE))
                        .map_err(|e| format!("创建帧索引失败：{e}"))?);
                    writeln!(index, "t_ms,file").map_err(|e| format!("写入帧索引失败：{e}"))?;
                    index.flush().map_err(|e| format!("刷新帧索引失败：{e}"))?;
                    Ok((camera, device, index))
                })();
                let (mut camera, device, mut index) = match setup {
                    Ok(values) => values,
                    Err(error) => { let _ = ready_tx.send(Err(error)); return; }
                };
                let fps = device.fps;
                if ready_tx.send(Ok(device.clone())).is_err() { return; }
                let started = Instant::now();
                let origin_offset = started.duration_since(record_origin).as_secs_f64();
                let mut previous_t: Option<f64> = None;
                let mut device_timestamp_origin: Option<f64> = None;
                let mut last_manifest_write = Instant::now();
                while !worker_stop.load(Ordering::Acquire) {
                    let frame = match camera.frame() {
                        Ok(frame) => frame,
                        Err(e) => {
                            if let Ok(mut s) = worker_stats.lock() {
                                s.error = Some(format!("摄像头采集停止：{e}"));
                            }
                            break;
                        }
                    };
                    let raw_t = frame.capture_timestamp().map(|d| d.as_secs_f64());
                    let t = if let Some(raw) = raw_t {
                        let origin = *device_timestamp_origin.get_or_insert(raw);
                        (raw - origin).max(0.0) + origin_offset
                    } else {
                        started.elapsed().as_secs_f64() + origin_offset
                    };
                    let t = previous_t.map(|p| t.max(p)).unwrap_or(t);
                    if let Some(prev) = previous_t {
                        let period = if fps > 0.0 { 1.0 / fps as f64 } else { 1.0 / 30.0 };
                        let missing = ((t - prev) / period).round().max(1.0) as u64 - 1;
                        if missing > 0 {
                            if let Ok(mut s) = worker_stats.lock() { s.dropped += missing; }
                        }
                    }
                    previous_t = Some(t);
                    let decoded = match frame.decode_image::<RgbFormat>() {
                        Ok(image) => image,
                        Err(e) => {
                            if let Ok(mut s) = worker_stats.lock() { s.error = Some(format!("解码摄像头画面失败：{e}")); }
                            break;
                        }
                    };
                    let frame_no = worker_stats.lock().map(|s| s.frames + 1).unwrap_or(1);
                    let filename = format!("frame-{frame_no:06}.jpg");
                    let path = frame_dir.join(&filename);
                    let result = (|| -> Result<(), String> {
                        let file = File::create(&path).map_err(|e| format!("写入摄像头帧失败：{e}"))?;
                        let mut writer = BufWriter::new(file);
                        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut writer, 82)
                            .encode(decoded.as_raw(), decoded.width(), decoded.height(), image::ExtendedColorType::Rgb8)
                            .map_err(|e| format!("编码摄像头帧失败：{e}"))?;
                        writer.flush().map_err(|e| format!("刷新摄像头帧失败：{e}"))?;
                        writeln!(index, "{:.3},{filename}", t * 1000.0).map_err(|e| format!("写入摄像头时间戳失败：{e}"))?;
                        index.flush().map_err(|e| format!("刷新摄像头时间戳失败：{e}"))?;
                        Ok(())
                    })();
                    if let Err(e) = result {
                        if let Ok(mut s) = worker_stats.lock() { s.error = Some(e); }
                        break;
                    }
                    if let Ok(mut s) = worker_stats.lock() {
                        s.frames += 1;
                        s.duration = t;
                    }
                    if last_manifest_write.elapsed() >= Duration::from_secs(1) {
                        let current = worker_stats.lock().map(|s| VideoRef {
                            file: CAMERA_FILE_NAME.to_string(), frame_count: s.frames,
                            duration: s.duration, dropped_frames: s.dropped,
                            status: CameraFileStatus::Capturing, error: s.error.clone(),
                        });
                        if let Ok(current) = current {
                            if let Err(error) = write_manifest(&manifest_dir, &current) {
                                if let Ok(mut s) = worker_stats.lock() { s.error = Some(error); }
                                break;
                            }
                        }
                        last_manifest_write = Instant::now();
                    }
                }
            })
            .map_err(|e| format!("启动摄像头采集线程失败：{e}"))?;
        let device = match ready_rx.recv_timeout(Duration::from_secs(15)) {
            Ok(Ok(device)) => device,
            Ok(Err(error)) => { let _ = worker.join(); return Err(error); }
            Err(error) => { stop.store(true, Ordering::Release); let _ = worker.join(); return Err(format!("摄像头启动超时：{error}")); }
        };
        Ok(Self { stop, stats, worker: Some(worker), dir, device, finalized: false })
    }

    pub fn device(&self) -> &CameraDeviceInfo { &self.device }

    pub fn progress_ref(&self) -> VideoRef {
        let (frames, duration, dropped) = self.stats.lock()
            .map(|s| (s.frames, s.duration, s.dropped))
            .unwrap_or_default();
        VideoRef {
            file: CAMERA_FILE_NAME.to_string(), frame_count: frames, duration,
            dropped_frames: dropped, status: CameraFileStatus::Capturing, error: None,
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.stats.lock().map(|s| Duration::from_secs_f64(s.duration.max(0.0))).unwrap_or_default()
    }

    pub fn finish(mut self) -> Result<VideoRef, String> {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.join().map_err(|_| "摄像头采集线程异常退出".to_string())?;
        }
        let stats = self.stats.lock().map_err(|_| "摄像头状态锁异常".to_string())?;
        let status = if stats.error.is_some() { CameraFileStatus::Partial } else { CameraFileStatus::Stopped };
        let video = VideoRef {
            file: CAMERA_FILE_NAME.to_string(),
            frame_count: stats.frames,
            duration: stats.duration,
            dropped_frames: stats.dropped,
            status,
            error: stats.error.clone(),
        };
        write_manifest(&self.dir, &video)?;
        self.finalized = true;
        Ok(video)
    }
}

impl Drop for CameraRecorder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        if !self.finalized {
            if let Ok(stats) = self.stats.lock() {
                let _ = write_manifest(&self.dir, &VideoRef {
                    file: CAMERA_FILE_NAME.to_string(),
                    frame_count: stats.frames,
                    duration: stats.duration,
                    dropped_frames: stats.dropped,
                    status: CameraFileStatus::Interrupted,
                    error: stats.error.clone().or_else(|| Some("应用退出前未正常停止摄像头采集".into())),
                });
            }
        }
    }
}

fn write_manifest(dir: &Path, video: &VideoRef) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("创建摄像头清单目录失败：{e}"))?;
    let path = dir.join("manifest.json");
    let tmp = dir.join("manifest.json.tmp");
    let bytes = serde_json::to_vec_pretty(video).map_err(|e| format!("编码摄像头清单失败：{e}"))?;
    fs::write(&tmp, bytes).map_err(|e| format!("写入摄像头清单失败：{e}"))?;
    fs::rename(&tmp, &path).map_err(|e| format!("提交摄像头清单失败：{e}"))?;
    Ok(())
}

impl CameraTrack {
    /// Return the first enumerated camera, if the platform backend can see one.
    pub fn probe(&self) -> Option<CameraDeviceInfo> {
        let info = query(ApiBackend::Auto).ok()?.into_iter().next()?;
        Some(CameraDeviceInfo {
            name: info.human_name(),
            width: 0,
            height: 0,
            fps: 0.0,
        })
    }
}
