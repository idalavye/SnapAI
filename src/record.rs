#![allow(non_snake_case)]
//! Screen recording via SCStream + SCRecordingOutput (H.264/HEVC MP4), with a
//! parallel frame tap that samples downscaled keyframes for the contact sheet.

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{define_class, msg_send, AllocAnyThread, DefinedClass};
use objc2_av_foundation::{AVFileTypeMPEG4, AVVideoCodecTypeH264, AVVideoCodecTypeHEVC};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_media::{CMSampleBuffer, CMTime, CMTimeFlags};
use objc2_core_video::{
    kCVPixelFormatType_32BGRA, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight,
    CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferUnlockBaseAddress,
};
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol, NSString, NSURL};
use objc2_screen_capture_kit::{
    SCContentFilter, SCRecordingOutput, SCRecordingOutputConfiguration, SCRecordingOutputDelegate,
    SCShareableContent, SCStream, SCStreamConfiguration, SCStreamDelegate, SCStreamOutput, SCStreamOutputType,
    SCWindow,
};

use crate::capture::find_display;
use crate::display::Display;
use crate::image::Rgba;
use crate::overlay::Selection;
use crate::util::{round_even, SendRetained};

pub struct RecordOptions {
    pub display: Display,
    pub region: Option<Selection>,
    pub fps: u32,
    pub scale: f64,
    pub codec: String,
    pub show_cursor: bool,
    pub keyframe_interval: f64,
    pub max_keyframes: usize,
    pub thumb_width: u32,
    pub output: PathBuf,
}

pub struct RecordResult {
    pub path: PathBuf,
    pub duration: f64,
    pub frames: Vec<(f64, Rgba)>,
}

#[derive(Default)]
struct Shared {
    first_pts: Option<f64>,
    next_t: f64,
    interval: f64,
    max: usize,
    thumb_w: u32,
    frames: Vec<(f64, Rgba)>,
    error: Option<String>,
    finished: bool,
    started: bool,
}

type State = Arc<(Mutex<Shared>, Condvar)>;

fn signal(state: &State, f: impl FnOnce(&mut Shared)) {
    let (m, cv) = &**state;
    let mut s = m.lock().unwrap();
    f(&mut s);
    cv.notify_all();
}

// ---------- delegates ----------

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "SnapAIStreamDelegate"]
    #[ivars = State]
    struct StreamDelegate;

    unsafe impl NSObjectProtocol for StreamDelegate {}

    unsafe impl SCStreamDelegate for StreamDelegate {
        #[unsafe(method(stream:didStopWithError:))]
        unsafe fn stream_didStopWithError(&self, _stream: &SCStream, error: &NSError) {
            let msg = error.localizedDescription().to_string();
            log::warn!("stream stopped: {msg}");
            signal(self.ivars(), |s| {
                if s.error.is_none() {
                    s.error = Some(msg);
                }
                s.finished = true;
            });
        }
    }
);

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "SnapAIRecordingDelegate"]
    #[ivars = State]
    struct RecordingDelegate;

    unsafe impl NSObjectProtocol for RecordingDelegate {}

    unsafe impl SCRecordingOutputDelegate for RecordingDelegate {
        #[unsafe(method(recordingOutputDidStartRecording:))]
        unsafe fn recordingOutputDidStartRecording(&self, _o: &SCRecordingOutput) {
            log::info!("recording started");
            signal(self.ivars(), |s| s.started = true);
        }

        #[unsafe(method(recordingOutputDidFinishRecording:))]
        unsafe fn recordingOutputDidFinishRecording(&self, _o: &SCRecordingOutput) {
            log::info!("recording finished");
            signal(self.ivars(), |s| s.finished = true);
        }

        #[unsafe(method(recordingOutput:didFailWithError:))]
        unsafe fn recordingOutput_didFailWithError(&self, _o: &SCRecordingOutput, error: &NSError) {
            let msg = error.localizedDescription().to_string();
            log::warn!("recording failed: {msg}");
            signal(self.ivars(), |s| {
                s.error = Some(msg);
                s.finished = true;
            });
        }
    }
);

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "SnapAIFrameTap"]
    #[ivars = State]
    struct FrameTap;

    unsafe impl NSObjectProtocol for FrameTap {}

    unsafe impl SCStreamOutput for FrameTap {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        unsafe fn stream_didOutputSampleBuffer_ofType(
            &self,
            _stream: &SCStream,
            sample_buffer: &CMSampleBuffer,
            kind: SCStreamOutputType,
        ) {
            if kind != SCStreamOutputType::Screen {
                return;
            }
            self.handle(sample_buffer);
        }
    }
);

impl FrameTap {
    fn handle(&self, sb: &CMSampleBuffer) {
        let t = unsafe { sb.presentation_time_stamp().seconds() };
        if !t.is_finite() {
            return;
        }
        let (m, _) = &**self.ivars();
        let (rel, thumb_w) = {
            let mut s = m.lock().unwrap();
            let first = *s.first_pts.get_or_insert(t);
            let rel = t - first;
            if rel < s.next_t {
                return;
            }
            s.next_t = rel + s.interval;
            (rel, s.thumb_w)
        };

        let Some(buf) = (unsafe { sb.image_buffer() }) else { return };
        let thumb = unsafe {
            if CVPixelBufferGetPixelFormatType(&buf) != kCVPixelFormatType_32BGRA {
                return;
            }
            if CVPixelBufferLockBaseAddress(&buf, CVPixelBufferLockFlags::ReadOnly) != 0 {
                return;
            }
            let base = CVPixelBufferGetBaseAddress(&buf) as *const u8;
            let w = CVPixelBufferGetWidth(&buf);
            let h = CVPixelBufferGetHeight(&buf);
            let stride = CVPixelBufferGetBytesPerRow(&buf);
            let img = if base.is_null() { None } else { Some(Rgba::from_bgra(base, w, h, stride)) };
            CVPixelBufferUnlockBaseAddress(&buf, CVPixelBufferLockFlags::ReadOnly);
            img
        };
        let Some(img) = thumb else { return };
        let Ok(thumb) = img.fit_width(thumb_w, fast_image_resize::FilterType::Box) else { return };

        let mut s = m.lock().unwrap();
        s.frames.push((rel, thumb));
        if s.frames.len() > s.max * 2 {
            // Thin out: keep every other frame and double the sampling interval.
            let kept: Vec<_> = s.frames.iter().step_by(2).cloned().collect();
            s.frames = kept;
            s.interval *= 2.0;
            let last = s.frames.last().map(|f| f.0).unwrap_or(rel);
            s.next_t = last + s.interval;
        }
    }
}

// ---------- recorder ----------

pub struct Recorder {
    stream: SendRetained<SCStream>,
    state: State,
    started_at: Instant,
    path: PathBuf,
    _delegate: SendRetained<StreamDelegate>,
    _tap: SendRetained<FrameTap>,
    _rec_delegate: SendRetained<RecordingDelegate>,
    _rec_output: SendRetained<SCRecordingOutput>,
}

fn err_string(err: *mut NSError) -> String {
    if err.is_null() {
        "unknown error".into()
    } else {
        unsafe { (*err).localizedDescription().to_string() }
    }
}

impl Recorder {
    pub fn start(
        content: &SCShareableContent,
        opts: RecordOptions,
        on_started: impl FnOnce(Result<(), String>) + Send + 'static,
    ) -> Result<Recorder, String> {
        let sc_display = find_display(content, opts.display.id).ok_or("display not shareable")?;
        let d = &opts.display;
        let (sx, sy, sw, sh) = match opts.region {
            Some(r) => (r.x, r.y, r.w, r.h),
            None => (0.0, 0.0, d.bounds.size.width, d.bounds.size.height),
        };
        let px = d.scale * opts.scale;
        let out_w = round_even(sw * px).max(2);
        let out_h = round_even(sh * px).max(2);

        let state: State = Arc::new((
            Mutex::new(Shared {
                interval: opts.keyframe_interval.max(0.2),
                max: opts.max_keyframes.max(1),
                thumb_w: opts.thumb_width.max(64),
                ..Default::default()
            }),
            Condvar::new(),
        ));

        let stream = unsafe {
            let filter = SCContentFilter::initWithDisplay_excludingWindows(
                SCContentFilter::alloc(),
                &sc_display,
                &NSArray::<SCWindow>::new(),
            );
            let cfg = SCStreamConfiguration::new();
            if opts.region.is_some() {
                cfg.setSourceRect(CGRect::new(CGPoint::new(sx, sy), CGSize::new(sw, sh)));
            }
            cfg.setWidth(out_w);
            cfg.setHeight(out_h);
            cfg.setScalesToFit(false);
            cfg.setMinimumFrameInterval(CMTime {
                value: 1,
                timescale: opts.fps.max(1) as i32,
                flags: CMTimeFlags::Valid,
                epoch: 0,
            });
            cfg.setPixelFormat(kCVPixelFormatType_32BGRA);
            cfg.setShowsCursor(opts.show_cursor);
            cfg.setQueueDepth(6);
            cfg.setCapturesAudio(false);

            let delegate = StreamDelegate::alloc().set_ivars(state.clone());
            let delegate: Retained<StreamDelegate> = msg_send![super(delegate), init];
            let stream = SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filter,
                &cfg,
                Some(ProtocolObject::from_ref(&*delegate)),
            );

            let tap = FrameTap::alloc().set_ivars(state.clone());
            let tap: Retained<FrameTap> = msg_send![super(tap), init];
            let queue = dispatch2::DispatchQueue::new("snapai.frames", None);
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    ProtocolObject::from_ref(&*tap),
                    SCStreamOutputType::Screen,
                    Some(&queue),
                )
                .map_err(|e| e.localizedDescription().to_string())?;

            let rcfg = SCRecordingOutputConfiguration::new();
            rcfg.setOutputURL(&NSURL::fileURLWithPath(&NSString::from_str(&opts.output.display().to_string())));
            if let Some(t) = AVFileTypeMPEG4 {
                rcfg.setOutputFileType(t);
            }
            let codec = if opts.codec.eq_ignore_ascii_case("hevc") || opts.codec.eq_ignore_ascii_case("h265") {
                AVVideoCodecTypeHEVC
            } else {
                AVVideoCodecTypeH264
            };
            if let Some(c) = codec {
                rcfg.setVideoCodecType(c);
            }
            let rdel = RecordingDelegate::alloc().set_ivars(state.clone());
            let rdel: Retained<RecordingDelegate> = msg_send![super(rdel), init];
            let rout = SCRecordingOutput::initWithConfiguration_delegate(
                SCRecordingOutput::alloc(),
                &rcfg,
                ProtocolObject::from_ref(&*rdel),
            );
            stream
                .addRecordingOutput_error(&rout)
                .map_err(|e| e.localizedDescription().to_string())?;

            let cb = Mutex::new(Some(on_started));
            let block = RcBlock::new(move |err: *mut NSError| {
                let res = if err.is_null() { Ok(()) } else { Err(err_string(err)) };
                if let Some(cb) = cb.lock().unwrap().take() {
                    cb(res);
                }
            });
            stream.startCaptureWithCompletionHandler(Some(&block));

            Recorder {
                stream: SendRetained(stream),
                state,
                started_at: Instant::now(),
                path: opts.output,
                _delegate: SendRetained(delegate),
                _tap: SendRetained(tap),
                _rec_delegate: SendRetained(rdel),
                _rec_output: SendRetained(rout),
            }
        };
        Ok(stream)
    }

    pub fn elapsed(&self) -> Duration {
        self.started_at.elapsed()
    }

    pub fn path(&self) -> &PathBuf {
        &self.path
    }

    /// Stop capturing; `done` fires (on a background thread) once the MP4 is finalized.
    pub fn stop(self, done: impl FnOnce(Result<RecordResult, String>) + Send + 'static) {
        let stream = self.stream.clone();
        let holder = Mutex::new(Some((self, done)));
        let block = RcBlock::new(move |err: *mut NSError| {
            let stop_err = if err.is_null() { None } else { Some(err_string(err)) };
            let Some((rec, done)) = holder.lock().unwrap().take() else { return };
            std::thread::spawn(move || {
                let result = rec.finish(stop_err);
                done(result);
            });
        });
        unsafe { stream.0.stopCaptureWithCompletionHandler(Some(&block)) };
    }

    fn finish(self, stop_err: Option<String>) -> Result<RecordResult, String> {
        let duration = self.started_at.elapsed().as_secs_f64();
        let (m, cv) = &*self.state;
        let mut s = m.lock().unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        while !s.finished {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (guard, _) = cv.wait_timeout(s, deadline - now).unwrap();
            s = guard;
        }
        if !s.finished {
            log::warn!("recording finalize timed out; file may still be valid");
        }
        if let Some(e) = s.error.take() {
            if !self.path.exists() {
                return Err(e);
            }
            log::warn!("recording reported error but file exists: {e}");
        }
        if let Some(e) = stop_err {
            log::warn!("stopCapture error: {e}");
        }
        let frames = std::mem::take(&mut s.frames);
        drop(s);
        if !self.path.exists() {
            return Err("recording file was not written".into());
        }
        Ok(RecordResult { path: self.path.clone(), duration, frames })
    }
}
