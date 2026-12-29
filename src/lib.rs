//! High-speed `VA01` vector, Lottie JSON, SVG/SMIL, and rigged 2D puppet animation
//! runtime and [`VecAnim`] component for Native Shell (`nsh`).

pub mod error;
pub mod runtime;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

pub use error::VecAnimError;
use nsh_core::ResizeMode;
use nsh_core::access::{Access, TrustedPaths};
use nsh_core::element::{
    Bounds, Event, ImageSrc, Interactive, IntoElement, JsError, ParentElement, Points, Prop, Props, Quotas,
    Registry, Scope, Signal, Styled, System, access as ambient_access, component, computed,
    data_dir as ambient_data_dir, effect, engine_context, fetch, image, methods, module, native_module,
    next_frame, signal, spawn, view,
};
#[cfg(feature = "compiler")]
pub use runtime::compile_lottie_asset_with_expr_engine;
use runtime::{
    MAX_RIG_STEP_SECS, decode_or_compile_asset_bytes, load_asset_from_src_with_lottie,
    normalize_svg_root_for_nsh_image, step_rig_runtime, strip_asset_uri_prefix,
};
pub use runtime::{
    RenderedVecFrame, VecAnimFit, VecAnimInfo, VecAnimPlaybackState, VecAnimSourceKind, color_to_rgb,
    compile_lottie_asset, compile_svg_asset, decode_va_bytes, inspect_compiled_asset, load_asset_from_src,
    render_compiled_frame, render_compiled_frame_fitted, render_compiled_frame_rgba,
};
#[cfg(feature = "compiler")]
pub use vecanim_compiler::{JsExprEngine, JsExprEngineFactory};
use vecanim_ir::{CompiledAsset, IrAnimHeader, IrPayload, PlaybackMode, secs_to_ms_round};

const DEFAULT_RENDER_SIZE: u32 = 256;
const MAX_PLAYBACK_SPEED: f32 = 64.0;

#[native_module("nsh-vecanim")]
fn native(registry: &mut Registry) {
    registry.register::<VecAnim>();
    registry.module::<VecAnimCompiler>();
}

/// Props for the [`VecAnim`] vector animation component (`nsh-lottie` parity + `VA01` extensions).
#[derive(Clone, Debug, PartialEq, Props)]
pub struct VecAnimProps {
    /// Inline Lottie (Bodymovin) JSON document.
    pub lottie_json: Prop<Option<String>>,
    /// Inline SVG / SMIL / CSS document.
    pub svg: Prop<Option<String>>,
    /// Precompiled `VA01` binary bytes.
    pub va_bytes: Prop<Option<Vec<u8>>>,
    /// Local file path (authorized via `capabilities.fs.read`) or `asset:/` URI.
    pub src: Prop<Option<String>>,
    /// Controlled play/pause state.
    #[prop(default = true)]
    pub playing: Prop<bool>,
    /// Starts playback automatically when the source loads.
    #[prop(default = true)]
    pub autoplay: Prop<bool>,
    /// Loops continuously (`loop` in TSX/JS).
    #[prop(default = true, rename = "loop")]
    pub loop_playback: Prop<bool>,
    /// Playback speed multiplier (`1.0` = real time).
    #[prop(default = 1.0)]
    pub speed: Prop<f32>,
    /// Playback direction (`1` = forward, `-1` = reverse).
    #[prop(default = 1)]
    pub direction: Prop<i32>,
    /// Optional controlled normalized scrub position in `0.0..=1.0`.
    pub progress: Prop<Option<f32>>,
    /// Optional adaptive `currentColor` tint override.
    pub color: Prop<Option<nsh_core::element::Color>>,
    /// Box-fit mode (`"contain"`, `"cover"`, `"fill"`).
    #[prop(default = VecAnimFit::Contain)]
    pub fit: Prop<VecAnimFit>,
    /// Explicit raster width in pixels when layout size is not yet known.
    pub render_width: Prop<Option<u32>>,
    /// Explicit raster height in pixels when layout size is not yet known.
    pub render_height: Prop<Option<u32>>,
}

/// Lifecycle and playback events emitted by [`VecAnim`].
#[derive(Clone, Debug, PartialEq, Event)]
pub enum VecAnimEvent {
    /// Emitted once a source is compiled/decoded and ready to render.
    Ready {
        /// Parsed asset metadata.
        info: VecAnimInfo,
    },
    /// Emitted on frame advancement when listeners are attached.
    Frame {
        /// Current timeline timestamp in milliseconds.
        time_ms: u32,
        /// Normalized timeline progress in `0.0..=1.0`.
        progress: f32,
    },
    /// Emitted when a non-looping animation reaches its end.
    Complete,
    /// Emitted when loading, compilation, or rendering fails.
    Error {
        /// Diagnostic message.
        message: String,
    },
}

#[derive(Clone, Copy, Debug)]
enum PendingSeek {
    Ms(f64),
    Progress(f64),
}

fn normalize_speed(raw: f32) -> Option<f32> {
    raw.is_finite().then(|| raw.clamp(0.0, MAX_PLAYBACK_SPEED))
}

fn normalize_direction(raw: i32) -> i32 {
    if raw < 0 { -1 } else { 1 }
}

#[derive(Clone)]
struct PlaybackClock {
    asset: Signal<Option<Arc<CompiledAsset>>>,
    playback_state: Rc<RefCell<Option<VecAnimPlaybackState>>>,
    duration_ms: Signal<u32>,
    time_ms: Signal<u32>,
    frac_ms: Rc<Cell<f64>>,
    playing: Signal<bool>,
    speed: Signal<f32>,
    direction: Signal<i32>,
    clock_reset_gen: Signal<u64>,
    rig_dirty: Signal<u64>,
    last_tick: Rc<Cell<Option<nsh_core::time::Instant>>>,
    loop_prop: Prop<bool>,
    progress_prop: Prop<Option<f32>>,
    cx: Scope<VecAnimEvent>,
}

impl PlaybackClock {
    fn advance_to(&self, now: nsh_core::time::Instant, emit_frame: bool) -> bool {
        let Some(prev) = self.last_tick.get() else {
            if emit_frame {
                self.last_tick.set(Some(now));
            }
            return false;
        };
        if now < prev {
            return false;
        }
        self.last_tick.set(Some(now));

        if !self.playing.get_untracked() || self.progress_prop.get_untracked().is_some_and(f32::is_finite) {
            return false;
        }
        let Some(current_asset) = self.asset.get_untracked() else {
            return false;
        };
        let dur = self.duration_ms.get_untracked();
        let is_rigged = matches!(current_asset.payload, IrPayload::Rigged(_));
        if dur == 0 && !is_rigged {
            return false;
        }

        let spd_f32 = self.speed.get_untracked();
        let spd = f64::from(spd_f32);
        if !spd.is_finite() || spd <= 0.0 {
            return false;
        }

        let raw_dt_ms = now.saturating_duration_since(prev).as_secs_f64() * 1000.0;
        if !raw_dt_ms.is_finite() || raw_dt_ms <= 0.0 {
            return false;
        }

        let cur_ms = self.time_ms.get_untracked();
        let step = step_playback_time(
            cur_ms,
            self.frac_ms.get(),
            raw_dt_ms,
            spd,
            self.direction.get_untracked(),
            self.loop_prop.get_untracked(),
            dur,
            current_asset.anim,
        );
        self.frac_ms.set(step.frac_ms);

        if is_rigged {
            let rig_dt_secs = ((raw_dt_ms / 1000.0) * spd).min(f64::from(MAX_RIG_STEP_SECS)) as f32;
            let rig_err = {
                let mut guard = self.playback_state.borrow_mut();
                let state = guard.get_or_insert_with(|| VecAnimPlaybackState::for_asset(&current_asset));
                step_rig_runtime(&current_asset, rig_dt_secs, state).err()
            };
            if let Some(err) = rig_err {
                self.cx.emit(VecAnimEvent::Error {
                    message: err.to_string(),
                });
            }
            self.rig_dirty.update(|v| *v = v.wrapping_add(1));
        }
        if dur > 0 && step.time_ms != cur_ms {
            self.time_ms.set(step.time_ms);
        }

        if self.cx.has_listeners()
            && ((emit_frame && (step.time_ms != cur_ms || is_rigged)) || step.completed)
        {
            let norm = if dur > 0 {
                (step.time_ms as f32 / dur as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            self.cx.emit(VecAnimEvent::Frame {
                time_ms: step.time_ms,
                progress: norm,
            });
        }

        if step.completed {
            self.playing.set(false);
            self.last_tick.set(None);
            self.cx.emit(VecAnimEvent::Complete);
            return !self.playing.get_untracked();
        }
        false
    }

    fn set_speed(&self, next_raw: f32) {
        let Some(next) = normalize_speed(next_raw) else {
            return;
        };
        let old = self.speed.get_untracked();
        if (next - old).abs() == 0.0 {
            return;
        }
        if old > 0.0 && self.last_tick.get().is_some() {
            let _ = self.advance_to(nsh_core::time::now(), false);
        }
        self.speed.set(next);
        if next <= 0.0 {
            self.last_tick.set(None);
            self.clock_reset_gen.update(|v| *v = v.wrapping_add(1));
        }
    }

    fn set_direction(&self, next_raw: i32) {
        let next = normalize_direction(next_raw);
        let old = self.direction.get_untracked();
        if next == old {
            return;
        }
        if self.speed.get_untracked() > 0.0 && self.last_tick.get().is_some() {
            let _ = self.advance_to(nsh_core::time::now(), false);
        }
        self.direction.set(next);
    }
}

/// Imperative ref API for [`VecAnim`] (`nsh-lottie` parity + rig parameters).
#[derive(Clone)]
pub struct VecAnimApi {
    playing: Signal<bool>,
    play_cmd_gen: Rc<Cell<u64>>,
    clock_reset_gen: Signal<u64>,
    load_gen: Rc<Cell<u64>>,
    pending_seek: Rc<Cell<Option<(u64, PendingSeek)>>>,
    time_ms: Signal<u32>,
    frac_ms: Rc<Cell<f64>>,
    duration_ms: Signal<u32>,
    asset: Signal<Option<Arc<CompiledAsset>>>,
    playback_state: Rc<RefCell<Option<VecAnimPlaybackState>>>,
    rig_dirty: Signal<u64>,
    clock: PlaybackClock,
}

#[methods]
impl VecAnimApi {
    /// Starts or resumes playback.
    pub fn play(&self) {
        self.play_cmd_gen.set(self.play_cmd_gen.get().wrapping_add(1));
        self.playing.set(true);
    }

    /// Pauses playback at the current timestamp.
    pub fn pause(&self) {
        self.play_cmd_gen.set(self.play_cmd_gen.get().wrapping_add(1));
        self.clock.last_tick.set(None);
        self.clock_reset_gen.update(|v| *v = v.wrapping_add(1));
        self.playing.set(false);
    }

    /// Stops playback and rewinds to `t = 0 ms`.
    pub fn stop(&self) {
        self.play_cmd_gen.set(self.play_cmd_gen.get().wrapping_add(1));
        let loaded = self.asset.get_untracked().is_some();
        let controlled = self
            .clock
            .progress_prop
            .get_untracked()
            .is_some_and(f32::is_finite);
        self.clock.last_tick.set(None);
        self.playing.set(false);
        if !controlled {
            if !loaded {
                self.pending_seek
                    .set(Some((self.load_gen.get(), PendingSeek::Ms(0.0))));
            } else {
                self.pending_seek.set(None);
            }
            self.frac_ms.set(0.0);
            self.time_ms.set(0);
        }
        if loaded {
            self.clock_reset_gen.update(|v| *v = v.wrapping_add(1));
        }
    }

    /// Seeks to normalized progress `0.0..=1.0`.
    pub fn seek(&self, progress: f32) {
        if self
            .clock
            .progress_prop
            .get_untracked()
            .is_some_and(f32::is_finite)
        {
            return;
        }
        let clamped = if progress.is_finite() {
            f64::from(progress.clamp(0.0, 1.0))
        } else {
            0.0
        };
        self.frac_ms.set(0.0);
        if self.asset.get_untracked().is_none() {
            self.pending_seek
                .set(Some((self.load_gen.get(), PendingSeek::Progress(clamped))));
            return;
        }
        self.pending_seek.set(None);
        self.clock.last_tick.set(None);
        let dur = self.duration_ms.get_untracked();
        self.time_ms.set((f64::from(dur) * clamped).round() as u32);
        self.clock_reset_gen.update(|v| *v = v.wrapping_add(1));
    }

    /// Seeks directly to `time_ms` clamped to the asset duration.
    pub fn seek_ms(&self, time_ms: u32) {
        if self
            .clock
            .progress_prop
            .get_untracked()
            .is_some_and(f32::is_finite)
        {
            return;
        }
        self.frac_ms.set(0.0);
        if self.asset.get_untracked().is_none() {
            self.pending_seek
                .set(Some((self.load_gen.get(), PendingSeek::Ms(f64::from(time_ms)))));
            return;
        }
        self.pending_seek.set(None);
        self.clock.last_tick.set(None);
        let dur = self.duration_ms.get_untracked();
        self.time_ms.set(if dur == 0 { 0 } else { time_ms.min(dur) });
        self.clock_reset_gen.update(|v| *v = v.wrapping_add(1));
    }

    /// Jumps to `frame_or_ms` (in milliseconds) and begins playing.
    pub fn go_to_and_play(&self, frame_or_ms: f32) {
        self.play_cmd_gen.set(self.play_cmd_gen.get().wrapping_add(1));
        if self
            .clock
            .progress_prop
            .get_untracked()
            .is_some_and(f32::is_finite)
        {
            self.clock.last_tick.set(None);
            self.clock_reset_gen.update(|v| *v = v.wrapping_add(1));
            self.playing.set(true);
            return;
        }
        let target_f = if frame_or_ms.is_finite() && frame_or_ms >= 0.0 {
            f64::from(frame_or_ms)
        } else {
            0.0
        };
        self.frac_ms.set(0.0);
        if self.asset.get_untracked().is_none() {
            self.pending_seek
                .set(Some((self.load_gen.get(), PendingSeek::Ms(target_f))));
            self.playing.set(true);
            return;
        }
        self.pending_seek.set(None);
        self.clock.last_tick.set(None);
        let dur = self.duration_ms.get_untracked();
        let target = target_f.round() as u32;
        self.time_ms.set(if dur == 0 { 0 } else { target.min(dur) });
        self.clock_reset_gen.update(|v| *v = v.wrapping_add(1));
        self.playing.set(true);
    }

    /// Jumps to `frame_or_ms` (in milliseconds) and pauses on that frame.
    pub fn go_to_and_stop(&self, frame_or_ms: f32) {
        self.play_cmd_gen.set(self.play_cmd_gen.get().wrapping_add(1));
        if self
            .clock
            .progress_prop
            .get_untracked()
            .is_some_and(f32::is_finite)
        {
            self.clock.last_tick.set(None);
            self.clock_reset_gen.update(|v| *v = v.wrapping_add(1));
            self.playing.set(false);
            return;
        }
        let target_f = if frame_or_ms.is_finite() && frame_or_ms >= 0.0 {
            f64::from(frame_or_ms)
        } else {
            0.0
        };
        self.frac_ms.set(0.0);
        if self.asset.get_untracked().is_none() {
            self.pending_seek
                .set(Some((self.load_gen.get(), PendingSeek::Ms(target_f))));
            self.playing.set(false);
            return;
        }
        self.pending_seek.set(None);
        self.clock.last_tick.set(None);
        let dur = self.duration_ms.get_untracked();
        let target = target_f.round() as u32;
        self.time_ms.set(if dur == 0 { 0 } else { target.min(dur) });
        self.clock_reset_gen.update(|v| *v = v.wrapping_add(1));
        self.playing.set(false);
    }

    /// Updates playback speed multiplier (`1.0` = normal speed, clamped to `0.0..=64.0`).
    pub fn set_speed(&self, speed: f32) {
        self.clock.set_speed(speed);
    }

    /// Updates a named parameter on an `IrPayload::Rigged` puppet asset.
    pub fn set_rig_param(&self, name: String, value: f32) {
        if !value.is_finite() {
            return;
        }
        let Some(asset) = self.asset.get_untracked() else {
            return;
        };
        let IrPayload::Rigged(rig) = &asset.payload else {
            return;
        };
        let updated = {
            let mut guard = self.playback_state.borrow_mut();
            let state = guard.get_or_insert_with(|| VecAnimPlaybackState::for_asset(&asset));
            if let Some(runtime) = state.rig_runtime.as_mut() {
                runtime.set_param_by_name(rig, &name, value, 0.0);
                true
            } else {
                false
            }
        };
        if updated {
            self.rig_dirty.update(|v| *v = v.wrapping_add(1));
        }
    }
}

fn compute_initial_time_ms(progress: Option<f32>, direction: i32, loops: bool, duration_ms: u32) -> u32 {
    if let Some(p) = progress
        && p.is_finite()
    {
        return (f64::from(duration_ms) * f64::from(p.clamp(0.0, 1.0))).round() as u32;
    }
    if direction < 0 && !loops && duration_ms > 0 {
        duration_ms
    } else {
        0
    }
}

struct PlaybackStep {
    time_ms: u32,
    frac_ms: f64,
    completed: bool,
}

#[allow(clippy::too_many_arguments)]
fn step_playback_time(
    cur_ms: u32,
    cur_frac_ms: f64,
    dt_ms: f64,
    speed: f64,
    direction: i32,
    loops: bool,
    duration_ms: u32,
    anim: Option<IrAnimHeader>,
) -> PlaybackStep {
    if duration_ms == 0 {
        return PlaybackStep {
            time_ms: 0,
            frac_ms: 0.0,
            completed: false,
        };
    }

    let dir = if direction < 0 { -1.0_f64 } else { 1.0_f64 };
    let exact_cur = f64::from(cur_ms) + cur_frac_ms;
    let raw_next = exact_cur + dt_ms * speed * dir;
    let dur_f = f64::from(duration_ms);

    if loops {
        let wrapped = match anim {
            Some(header) => match header.spec.mode {
                PlaybackMode::IntroLoop {
                    intro_ms,
                    loop_ms,
                    intro_frames,
                } => {
                    let intro_dur = secs_to_ms_round((f64::from(intro_ms) / 1000.0).max(0.0));
                    let loop_dur = secs_to_ms_round((f64::from(loop_ms) / 1000.0).max(0.0));
                    let intro_f = f64::from(intro_dur);
                    let loop_period = f64::from(loop_dur);
                    if intro_frames > 0 && loop_period > 0.0 {
                        let loop_end = intro_f + loop_period;
                        if dir > 0.0 {
                            if raw_next < loop_end {
                                raw_next.max(0.0)
                            } else {
                                intro_f + (raw_next - intro_f).rem_euclid(loop_period)
                            }
                        } else if exact_cur >= intro_f {
                            intro_f + (raw_next - intro_f).rem_euclid(loop_period)
                        } else if raw_next < 0.0 {
                            intro_f + raw_next.rem_euclid(loop_period)
                        } else {
                            raw_next
                        }
                    } else if loop_period > 0.0 {
                        raw_next.rem_euclid(loop_period)
                    } else {
                        raw_next.rem_euclid(dur_f)
                    }
                },
                _ => raw_next.rem_euclid(dur_f),
            },
            None => raw_next.rem_euclid(dur_f),
        };
        let whole = wrapped.floor() as u32;
        return PlaybackStep {
            time_ms: whole,
            frac_ms: wrapped - f64::from(whole),
            completed: false,
        };
    }

    if dir > 0.0 {
        if raw_next >= dur_f {
            let reset_on_end = matches!(
                anim.map(|h| h.spec.mode),
                Some(PlaybackMode::OneShot {
                    reset_on_end: true,
                    ..
                })
            );
            PlaybackStep {
                time_ms: if reset_on_end { 0 } else { duration_ms },
                frac_ms: 0.0,
                completed: true,
            }
        } else {
            let clamped = raw_next.max(0.0);
            let whole = clamped.floor() as u32;
            PlaybackStep {
                time_ms: whole,
                frac_ms: clamped - f64::from(whole),
                completed: false,
            }
        }
    } else if raw_next <= 0.0 {
        PlaybackStep {
            time_ms: 0,
            frac_ms: 0.0,
            completed: true,
        }
    } else {
        let clamped = raw_next.min(dur_f);
        let whole = clamped.floor() as u32;
        PlaybackStep {
            time_ms: whole,
            frac_ms: clamped - f64::from(whole),
            completed: false,
        }
    }
}

fn add_cyclic_offset_u32(offset_ms: u32, steady_logical_ms: u32, period_ms: u32) -> u32 {
    let sum = u64::from(offset_ms) + u64::from(steady_logical_ms);
    if let Ok(exact) = u32::try_from(sum) {
        return exact;
    }
    if period_ms > 0 {
        let reduced = u64::from(offset_ms) + (u64::from(steady_logical_ms) % u64::from(period_ms));
        if let Ok(exact) = u32::try_from(reduced) {
            return exact;
        }
        return u32::try_from(reduced % u64::from(period_ms)).unwrap_or(u32::MAX);
    }
    u32::MAX
}

fn asset_sample_time_ms(asset: &CompiledAsset, logical_time_ms: u32) -> u32 {
    let Some(header) = asset.anim else {
        return logical_time_ms;
    };
    match header.spec.mode {
        PlaybackMode::Loop { duration_ms } => {
            let period_ms = secs_to_ms_round((f64::from(duration_ms) / 1000.0).max(0.0));
            add_cyclic_offset_u32(header.loop_steady_offset_ms, logical_time_ms, period_ms)
        },
        PlaybackMode::IntroLoop {
            intro_ms,
            loop_ms,
            intro_frames,
        } => {
            let intro_dur = secs_to_ms_round((f64::from(intro_ms) / 1000.0).max(0.0));
            let loop_dur = secs_to_ms_round((f64::from(loop_ms) / 1000.0).max(0.0));
            let steady_base = header.loop_steady_offset_ms.max(intro_dur);
            if intro_frames == 0 {
                add_cyclic_offset_u32(steady_base, logical_time_ms, loop_dur)
            } else if logical_time_ms >= intro_dur {
                add_cyclic_offset_u32(steady_base, logical_time_ms - intro_dur, loop_dur)
            } else {
                logical_time_ms
            }
        },
        _ => logical_time_ms,
    }
}

fn canonical_trusted_dir(path: Option<std::path::PathBuf>) -> Option<std::path::PathBuf> {
    let path = path.filter(|p| p.is_absolute())?;
    nsh_core::access::canonicalize(&path).ok().filter(|p| p.is_dir())
}

fn ambient_trusted_paths() -> TrustedPaths {
    let mut paths = engine_context::<TrustedPaths>()
        .map(|p| (*p).clone())
        .unwrap_or_default();
    paths.plugin_dir = canonical_trusted_dir(paths.plugin_dir);
    paths.home_dir = canonical_trusted_dir(paths.home_dir).or_else(|| {
        ["HOME", "USERPROFILE"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(std::path::PathBuf::from)
            .find_map(|p| canonical_trusted_dir(Some(p)))
    });
    paths.cache_dir =
        canonical_trusted_dir(paths.cache_dir).or_else(|| canonical_trusted_dir(nsh_core::cache_dir()));
    paths
}

struct AssetLoadTarget {
    asset: Signal<Option<Arc<CompiledAsset>>>,
    asset_gen: Signal<u64>,
    playback_state: Rc<RefCell<Option<VecAnimPlaybackState>>>,
    loaded_lottie_json: Rc<RefCell<Option<String>>>,
    duration_ms: Signal<u32>,
    time_ms: Signal<u32>,
    frac_ms: Rc<Cell<f64>>,
    playing: Signal<bool>,
    play_cmd_gen: Rc<Cell<u64>>,
    pending_seek: Rc<Cell<Option<(u64, PendingSeek)>>>,
    last_tick: Rc<Cell<Option<nsh_core::time::Instant>>>,
    progress_prop: Prop<Option<f32>>,
    dir_prop: Prop<i32>,
    prop_playing: Prop<bool>,
    prop_autoplay: Prop<bool>,
    cx: Scope<VecAnimEvent>,
}

impl Clone for AssetLoadTarget {
    fn clone(&self) -> Self {
        Self {
            asset: self.asset,
            asset_gen: self.asset_gen,
            playback_state: Rc::clone(&self.playback_state),
            loaded_lottie_json: Rc::clone(&self.loaded_lottie_json),
            duration_ms: self.duration_ms,
            time_ms: self.time_ms,
            frac_ms: Rc::clone(&self.frac_ms),
            playing: self.playing,
            play_cmd_gen: Rc::clone(&self.play_cmd_gen),
            pending_seek: Rc::clone(&self.pending_seek),
            last_tick: Rc::clone(&self.last_tick),
            progress_prop: self.progress_prop,
            dir_prop: self.dir_prop,
            prop_playing: self.prop_playing,
            prop_autoplay: self.prop_autoplay,
            cx: self.cx,
        }
    }
}

impl AssetLoadTarget {
    fn clear(&self) {
        *self.playback_state.borrow_mut() = None;
        *self.loaded_lottie_json.borrow_mut() = None;
        self.pending_seek.set(None);
        self.last_tick.set(None);
        self.asset.set(None);
        self.duration_ms.set(0);
        self.frac_ms.set(0.0);
    }

    fn apply_result(
        &self,
        result: Result<(CompiledAsset, Option<String>), VecAnimError>,
        loops: bool,
        generation: u64,
        start_play_gen: u64,
        explicit_playing: Option<bool>,
    ) {
        match result {
            Ok((compiled, maybe_lottie)) => {
                let info = inspect_compiled_asset(&compiled);
                *self.playback_state.borrow_mut() = Some(VecAnimPlaybackState::for_asset(&compiled));
                *self.loaded_lottie_json.borrow_mut() = maybe_lottie;
                self.duration_ms.set(info.duration_ms);
                let pending = self.pending_seek.take();
                let initial_ms = if let Some(p) = self.progress_prop.get_untracked()
                    && p.is_finite()
                {
                    (f64::from(info.duration_ms) * f64::from(p.clamp(0.0, 1.0))).round() as u32
                } else if let Some((seek_gen, seek)) = pending
                    && seek_gen == generation
                {
                    match seek {
                        PendingSeek::Ms(ms) => {
                            if info.duration_ms == 0 {
                                0
                            } else {
                                (ms.max(0.0).round() as u32).min(info.duration_ms)
                            }
                        },
                        PendingSeek::Progress(p) => {
                            (f64::from(info.duration_ms) * p.clamp(0.0, 1.0)).round() as u32
                        },
                    }
                } else {
                    compute_initial_time_ms(None, self.dir_prop.get_untracked(), loops, info.duration_ms)
                };
                self.frac_ms.set(0.0);
                self.last_tick.set(None);
                self.time_ms.set(initial_ms);
                if self.play_cmd_gen.get() == start_play_gen {
                    let next_playing = explicit_playing.unwrap_or_else(|| {
                        self.prop_playing.get_untracked() && self.prop_autoplay.get_untracked()
                    });
                    self.playing.set(next_playing);
                }
                self.asset.set(Some(Arc::new(compiled)));
                self.asset_gen.update(|v| *v = v.wrapping_add(1));
                self.cx.emit(VecAnimEvent::Ready { info });
            },
            Err(err) => {
                self.clear();
                self.cx.emit(VecAnimEvent::Error {
                    message: err.to_string(),
                });
            },
        }
    }
}

/// Interactive vector, Lottie, SVG/SMIL, and rigged puppet animation component.
#[component(methods = VecAnimApi)]
pub fn VecAnim(props: VecAnimProps, cx: Scope<VecAnimEvent>) -> impl IntoElement {
    let asset: Signal<Option<Arc<CompiledAsset>>> = signal(None);
    let asset_gen = signal(0u64);
    let clock_reset_gen = signal(0u64);
    let playback_state: Rc<RefCell<Option<VecAnimPlaybackState>>> = Rc::new(RefCell::new(None));
    let loaded_lottie_json: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let duration_ms = signal(0u32);
    let time_ms = signal(0u32);
    let frac_ms: Rc<Cell<f64>> = Rc::new(Cell::new(0.0));
    let playing = signal(props.playing.get_untracked() && props.autoplay.get_untracked());
    let play_cmd_gen: Rc<Cell<u64>> = Rc::new(Cell::new(0));
    let pending_seek: Rc<Cell<Option<(u64, PendingSeek)>>> = Rc::new(Cell::new(None));
    let initial_speed = normalize_speed(props.speed.get_untracked()).unwrap_or(0.0);
    let speed = signal(initial_speed);
    let direction = signal(normalize_direction(props.direction.get_untracked()));
    let layout_size: Signal<Option<(u32, u32)>> = signal(None);
    let rig_dirty = signal(0u64);
    let load_gen: Rc<Cell<u64>> = Rc::new(Cell::new(0));
    let last_tick: Rc<Cell<Option<nsh_core::time::Instant>>> = Rc::new(Cell::new(None));

    let playback_clock = PlaybackClock {
        asset,
        playback_state: Rc::clone(&playback_state),
        duration_ms,
        time_ms,
        frac_ms: Rc::clone(&frac_ms),
        playing,
        speed,
        direction,
        clock_reset_gen,
        rig_dirty,
        last_tick: Rc::clone(&last_tick),
        loop_prop: props.loop_playback,
        progress_prop: props.progress,
        cx,
    };

    cx.methods(VecAnimApi {
        playing,
        play_cmd_gen: Rc::clone(&play_cmd_gen),
        clock_reset_gen,
        load_gen: Rc::clone(&load_gen),
        pending_seek: Rc::clone(&pending_seek),
        time_ms,
        frac_ms: Rc::clone(&frac_ms),
        duration_ms,
        asset,
        playback_state: Rc::clone(&playback_state),
        rig_dirty,
        clock: playback_clock.clone(),
    });

    {
        let prop_speed = props.speed;
        let clock = playback_clock.clone();
        let initialized = Cell::new(false);
        effect(move || {
            let raw = prop_speed.get();
            if initialized.replace(true) {
                clock.set_speed(raw);
            }
        });
    }
    {
        let prop_dir = props.direction;
        let clock = playback_clock.clone();
        let initialized = Cell::new(false);
        effect(move || {
            let raw = prop_dir.get();
            if initialized.replace(true) {
                clock.set_direction(raw);
            }
        });
    }

    // Reconcile source changes and `playing` prop changes together so same-batch updates
    // never depend on user-effect execution order (decoupled from `loop`), while keeping
    // async `fetch` tasks owned by a dedicated source-only effect so `playing` toggles
    // during an in-flight fetch never cancel the pending request.
    {
        #[derive(Clone, PartialEq)]
        enum EffectiveSource {
            VaBytes(Vec<u8>),
            LottieJson(String),
            Svg(String),
            Src(String),
            None,
        }
        #[derive(Clone, PartialEq)]
        struct LoadRequest {
            generation: u64,
            source: EffectiveSource,
            start_play_gen: u64,
            explicit_playing: Option<bool>,
        }

        let prop_playing = props.playing;
        let lottie_prop = props.lottie_json;
        let svg_prop = props.svg;
        let va_prop = props.va_bytes;
        let src_prop = props.src;
        let loop_prop = props.loop_playback;
        let load_target = AssetLoadTarget {
            asset,
            asset_gen,
            playback_state: Rc::clone(&playback_state),
            loaded_lottie_json: Rc::clone(&loaded_lottie_json),
            duration_ms,
            time_ms,
            frac_ms: Rc::clone(&frac_ms),
            playing,
            play_cmd_gen: Rc::clone(&play_cmd_gen),
            pending_seek: Rc::clone(&pending_seek),
            last_tick: Rc::clone(&last_tick),
            progress_prop: props.progress,
            dir_prop: props.direction,
            prop_playing: props.playing,
            prop_autoplay: props.autoplay,
            cx,
        };
        let load_request: Signal<Option<LoadRequest>> = signal(None);

        {
            let load_gen = Rc::clone(&load_gen);
            let play_cmd_gen = Rc::clone(&play_cmd_gen);
            let last_tick = Rc::clone(&last_tick);
            let prev_playing = Cell::new(props.playing.get_untracked());
            let prev_source: RefCell<Option<EffectiveSource>> = RefCell::new(None);

            effect(move || {
                let next_playing = prop_playing.get();
                // Resolve strictly by priority `vaBytes > lottieJson > svg > src` so updating
                // an inactive lower-priority source prop does not reload the active animation.
                let next_source = if let Some(bytes) = va_prop.get() {
                    EffectiveSource::VaBytes(bytes)
                } else if let Some(json) = lottie_prop.get() {
                    EffectiveSource::LottieJson(json)
                } else if let Some(svg) = svg_prop.get() {
                    EffectiveSource::Svg(svg)
                } else if let Some(src) = src_prop.get() {
                    EffectiveSource::Src(src)
                } else {
                    EffectiveSource::None
                };

                let initialized = prev_source.borrow().is_some();
                let playing_changed = initialized && next_playing != prev_playing.get();
                prev_playing.set(next_playing);

                let source_changed = prev_source
                    .borrow()
                    .as_ref()
                    .is_none_or(|prev| *prev != next_source);
                if source_changed {
                    *prev_source.borrow_mut() = Some(next_source.clone());
                }

                if playing_changed {
                    play_cmd_gen.set(play_cmd_gen.get().wrapping_add(1));
                    if !next_playing {
                        last_tick.set(None);
                        clock_reset_gen.update(|v| *v = v.wrapping_add(1));
                    }
                    playing.set(next_playing);
                }

                if !source_changed {
                    return;
                }

                let generation = load_gen.get().wrapping_add(1);
                load_gen.set(generation);
                load_request.set(Some(LoadRequest {
                    generation,
                    source: next_source,
                    start_play_gen: play_cmd_gen.get(),
                    explicit_playing: playing_changed.then_some(next_playing),
                }));
            });
        }

        {
            let load_gen = Rc::clone(&load_gen);
            effect(move || {
                let Some(req) = load_request.get() else {
                    return;
                };
                let LoadRequest {
                    generation,
                    source,
                    start_play_gen,
                    explicit_playing,
                } = req;

                let loops = loop_prop.get_untracked();
                let sync_result: Option<Result<(CompiledAsset, Option<String>), VecAnimError>> = match source
                {
                    EffectiveSource::VaBytes(bytes) => Some(decode_va_bytes(&bytes).map(|a| (a, None))),
                    EffectiveSource::LottieJson(json) => {
                        Some(compile_lottie_asset(&json, loops).map(|a| (a, Some(json))))
                    },
                    EffectiveSource::Svg(svg) => Some(compile_svg_asset(&svg).map(|a| (a, None))),
                    EffectiveSource::Src(src) => {
                        if strip_asset_uri_prefix(&src).is_some() {
                            load_target.clear();
                            let load_target = load_target.clone();
                            let load_gen = Rc::clone(&load_gen);
                            spawn(async move {
                                let fetched = fetch(src.as_str()).await;
                                if load_gen.get() != generation {
                                    return;
                                }
                                let current_loops = loop_prop.get_untracked();
                                let loaded = match fetched {
                                    Ok(resp) if resp.ok() => {
                                        decode_or_compile_asset_bytes(&resp.body, &src, current_loops)
                                    },
                                    Ok(resp) => Err(VecAnimError::NotFound(format!(
                                        "failed to fetch asset `{src}`: HTTP {}",
                                        resp.status()
                                    ))),
                                    Err(msg) => Err(VecAnimError::NotFound(format!(
                                        "failed to fetch asset `{src}`: {msg}"
                                    ))),
                                };
                                load_target.apply_result(
                                    loaded,
                                    current_loops,
                                    generation,
                                    start_play_gen,
                                    explicit_playing,
                                );
                            });
                            return;
                        }
                        let access = ambient_access().unwrap_or_else(|| Arc::new(Access::all()));
                        let data_dir = ambient_data_dir().or_else(nsh_core::data_dir);
                        let sys = System::new(access, data_dir, ambient_trusted_paths(), Quotas::default());
                        Some(load_asset_from_src_with_lottie(&src, loops, &sys))
                    },
                    EffectiveSource::None => None,
                };

                match sync_result {
                    Some(result) => {
                        load_target.apply_result(result, loops, generation, start_play_gen, explicit_playing)
                    },
                    None => load_target.clear(),
                }
            });
        }
    }

    // Recompile Lottie assets on dynamic `loop` toggles without losing playback position or emitting `Ready`.
    {
        let loop_prop = props.loop_playback;
        let loaded_lottie_json = Rc::clone(&loaded_lottie_json);
        let frac_ms = Rc::clone(&frac_ms);
        let initialized = Cell::new(false);
        effect(move || {
            let loops = loop_prop.get();
            if !initialized.replace(true) {
                return;
            }
            let maybe_lottie = loaded_lottie_json.borrow().clone();
            if let Some(json) = maybe_lottie {
                match compile_lottie_asset(&json, loops) {
                    Ok(compiled) => {
                        let info = inspect_compiled_asset(&compiled);
                        let prev_t = time_ms.get_untracked();
                        duration_ms.set(info.duration_ms);
                        let clamped_t = if info.duration_ms == 0 {
                            0
                        } else {
                            prev_t.min(info.duration_ms)
                        };
                        if clamped_t != prev_t {
                            frac_ms.set(0.0);
                            time_ms.set(clamped_t);
                        }
                        asset.set(Some(Arc::new(compiled)));
                    },
                    Err(err) => {
                        cx.emit(VecAnimEvent::Error {
                            message: err.to_string(),
                        });
                    },
                }
            }
        });
    }

    // Controlled progress scrub override.
    {
        let progress_prop = props.progress;
        let frac_ms = Rc::clone(&frac_ms);
        effect(move || {
            if let Some(p) = progress_prop.get()
                && p.is_finite()
            {
                let dur = duration_ms.get_untracked();
                frac_ms.set(0.0);
                time_ms.set((f64::from(dur) * f64::from(p.clamp(0.0, 1.0))).round() as u32);
            }
        });
    }

    // Only request display frames while playback actively needs to advance time.
    let should_tick = {
        let progress_prop = props.progress;
        computed(move || {
            if !playing.get() {
                return false;
            }
            if progress_prop.get().is_some_and(f32::is_finite) {
                return false;
            }
            let spd = speed.get();
            if !spd.is_finite() || spd <= 0.0 {
                return false;
            }
            let Some(current_asset) = asset.get() else {
                return false;
            };
            let is_rigged = matches!(current_asset.payload, IrPayload::Rigged(_));
            duration_ms.get() > 0 || is_rigged
        })
    };

    {
        let clock = playback_clock;
        effect(move || {
            let _asset_version = asset_gen.get();
            let _clock_reset = clock_reset_gen.get();
            if !should_tick.get() {
                clock.last_tick.set(None);
                return;
            }
            let clock = clock.clone();
            clock.last_tick.set(Some(nsh_core::time::now()));
            spawn(async move {
                loop {
                    let now = next_frame().await;
                    if !clock.playing.get_untracked()
                        || clock.progress_prop.get_untracked().is_some_and(f32::is_finite)
                    {
                        clock.last_tick.set(None);
                        break;
                    }
                    let Some(current_asset) = clock.asset.get_untracked() else {
                        clock.last_tick.set(None);
                        break;
                    };
                    let dur = clock.duration_ms.get_untracked();
                    let is_rigged = matches!(current_asset.payload, IrPayload::Rigged(_));
                    if dur == 0 && !is_rigged {
                        clock.last_tick.set(None);
                        break;
                    }
                    let spd = clock.speed.get_untracked();
                    if !spd.is_finite() || spd <= 0.0 {
                        clock.last_tick.set(None);
                        break;
                    }
                    if clock.advance_to(now, true) {
                        break;
                    }
                }
            });
        });
    }

    let color_prop = props.color;
    let fit_prop = props.fit;
    let progress_prop = props.progress;
    let rw_prop = props.render_width;
    let rh_prop = props.render_height;
    let render_state = Rc::clone(&playback_state);

    let frame_img = image(move || {
        let _asset_version = asset_gen.get();
        let _rig_tick = rig_dirty.get();
        let t_ms = if let Some(p) = progress_prop.get().filter(|p| p.is_finite()) {
            let dur = duration_ms.get();
            (f64::from(dur) * f64::from(p.clamp(0.0, 1.0))).round() as u32
        } else {
            time_ms.get()
        };
        let (w, h) = layout_size.get().unwrap_or_else(|| {
            (
                rw_prop.get().filter(|v| *v > 0).unwrap_or(DEFAULT_RENDER_SIZE),
                rh_prop.get().filter(|v| *v > 0).unwrap_or(DEFAULT_RENDER_SIZE),
            )
        });
        let fit = fit_prop.get();
        let tint = color_prop.get().map(color_to_rgb);
        let Some(current_asset) = asset.get() else {
            return ImageSrc::from("");
        };
        let sample_ms = asset_sample_time_ms(&current_asset, t_ms);
        let render_result = {
            let mut guard = render_state.borrow_mut();
            let state = guard.get_or_insert_with(|| VecAnimPlaybackState::for_asset(&current_asset));
            render_compiled_frame_fitted(&current_asset, w, h, sample_ms, 0.0, tint, fit, state)
        };
        match render_result {
            Ok(RenderedVecFrame::Rgba {
                width,
                height,
                pixels,
            }) => ImageSrc::rgba(width, height, pixels),
            Ok(RenderedVecFrame::SvgMarkup(markup)) => {
                let normalized = normalize_svg_root_for_nsh_image(&markup);
                ImageSrc::svg_markup(&normalized)
            },
            Err(err) => {
                cx.emit(VecAnimEvent::Error {
                    message: err.to_string(),
                });
                ImageSrc::from("")
            },
        }
    })
    .size_full()
    .object_fit(move || match fit_prop.get() {
        VecAnimFit::Contain => ResizeMode::Contain,
        VecAnimFit::Cover => ResizeMode::Cover,
        VecAnimFit::Fill => ResizeMode::Stretch,
    });

    view()
        .relative()
        .overflow_hidden()
        .on_layout(move |bounds: &Bounds<Points>| {
            let w = bounds.size.width.0.round() as u32;
            let h = bounds.size.height.0.round() as u32;
            if w > 0 && h > 0 && layout_size.get_untracked() != Some((w, h)) {
                layout_size.set(Some((w, h)));
            }
        })
        .child(frame_img)
}

/// Compiler, inspector, and headless rasterizer module exposed to TSX/JS.
#[module]
pub struct VecAnimCompiler;

#[module]
impl VecAnimCompiler {
    /// Compiles Lottie JSON into compact `VA01` binary bytes.
    pub fn compile_lottie(json: String, loops: Option<bool>) -> Result<Vec<u8>, JsError> {
        let asset = compile_lottie_asset(&json, loops.unwrap_or(true))?;
        Ok(asset.encode())
    }

    /// Compiles an SVG/SMIL/CSS document into compact `VA01` binary bytes.
    pub fn compile_svg(svg: String) -> Result<Vec<u8>, JsError> {
        let asset = compile_svg_asset(&svg)?;
        Ok(asset.encode())
    }

    /// Decodes `VA01` bytes and returns header & payload metadata.
    pub fn inspect(va_bytes: Vec<u8>) -> Result<VecAnimInfo, JsError> {
        let asset = decode_va_bytes(&va_bytes)?;
        Ok(inspect_compiled_asset(&asset))
    }

    /// Loads a local file (authorized via `capabilities.fs.read`) or `asset:/` URI using the VM's
    /// full [`System`] (including host [`TrustedPaths`]) and returns `VA01` bytes.
    pub fn load_file(src: String, loops: Option<bool>, sys: System) -> Result<Vec<u8>, JsError> {
        let asset = load_asset_from_src(&src, loops.unwrap_or(true), &sys)?;
        Ok(asset.encode())
    }

    /// Rasterizes a `VA01` asset at `(width, height)` and logical `time_ms` into straight RGBA8 bytes.
    pub fn render_frame_rgba(
        va_bytes: Vec<u8>,
        width: u32,
        height: u32,
        time_ms: Option<u32>,
    ) -> Result<Vec<u8>, JsError> {
        let asset = decode_va_bytes(&va_bytes)?;
        let sample_ms = asset_sample_time_ms(&asset, time_ms.unwrap_or(0));
        Ok(render_compiled_frame_rgba(&asset, width, height, sample_ms, None)?)
    }
}
