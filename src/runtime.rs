//! `VA01` compilation, inspection, rig evaluation, and multi-payload frame rendering.

use std::borrow::Cow;
use std::io::Read;
use std::path::PathBuf;

use nsh_core::element::{Color, JsError, JsObject, PropEnum, System, codes};
use nsh_core::image::AssetBase;
use serde::{Deserialize, Serialize};
use vecanim::{
    Pixmap, RenderOptions, RenderScratch, emit_svg, eval_asset_into,
    render_evaluated_subrange_tile_with_bounds, render_evaluated_tile_with_scratch,
    replace_current_color_fast,
};
use vecanim_ir::{
    AssetFlags, BAKED_COLOR_SLOT, CompiledAsset, EvaluatedScene, IrAnimHeader, IrGroup, IrNode, IrPayload,
    PlaybackMode, Rgb, secs_to_ms_round,
};
use vecanim_mesh::{RigRenderOptions, RigRenderScratch, render_rig_asset, render_rig_asset_tile};
use vecanim_rig::{
    EvaluatedRig, RigRuntime, VectorSceneScratch, eval_vector_scene_into, is_pure_simple_vector_rig,
};

use crate::error::VecAnimError;

pub(crate) const MAX_RIG_SUBSTEP_SECS: f32 = 0.1;
pub(crate) const MAX_RIG_SUBSTEPS_PER_FRAME: u32 = 128;
pub(crate) const MAX_RIG_STEP_SECS: f32 = 12.8;
const MAX_RENDER_PIXELS: usize = 4096 * 4096;
const MAX_RENDER_RGBA_BYTES: usize = MAX_RENDER_PIXELS * 4;
/// Single-axis limit of `vecanim`'s 24.8 fixed-point scanline rasterizer (`rasterize_banded`).
const MAX_RASTER_SURFACE_DIM: u32 = (i32::MAX >> 9) as u32;
/// Maximum virtual canvas dimension for vector-only rigs.
const MAX_RIG_VECTOR_VIRTUAL_DIM: f64 = 16_777_216.0;
/// Maximum virtual canvas dimension for rigs containing `IrRigNodeKind::Mesh` parts
/// (`vecanim-mesh`'s `to_subpixel` discards vertices with `|p * 16.0| > 1e8`, i.e. `6_250_000.0`).
const MAX_RIG_MESH_VIRTUAL_DIM: f64 = 6_250_000.0;
const FILL_TILE_MAX_DIM: u32 = 1024;
const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";

#[cfg(all(
    any(target_os = "linux", target_os = "android"),
    any(
        target_arch = "x86_64",
        target_arch = "aarch64",
        target_arch = "x86",
        target_arch = "arm",
        target_arch = "riscv64"
    )
))]
const UNIX_O_NONBLOCK: Option<i32> = Some(0o4000);
#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly"
))]
const UNIX_O_NONBLOCK: Option<i32> = Some(0x0004);
#[cfg(all(
    unix,
    not(any(
        all(
            any(target_os = "linux", target_os = "android"),
            any(
                target_arch = "x86_64",
                target_arch = "aarch64",
                target_arch = "x86",
                target_arch = "arm",
                target_arch = "riscv64"
            )
        ),
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
    ))
))]
const UNIX_O_NONBLOCK: Option<i32> = None;

/// Source format hint for loading vector animations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, PropEnum)]
#[serde(rename_all = "camelCase")]
pub enum VecAnimSourceKind {
    /// Detect automatically from props or file contents.
    #[default]
    Auto,
    /// Precompiled `VA01` binary asset.
    Va,
    /// Lottie (Bodymovin) JSON document.
    Lottie,
    /// SVG / SMIL / CSS document.
    Svg,
}

/// Box-fitting behavior matching `nsh-lottie` / CSS `object-fit`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, PropEnum)]
#[serde(rename_all = "camelCase")]
pub enum VecAnimFit {
    /// Scale uniformly to fit within bounds (`xMidYMid meet`).
    #[default]
    Contain,
    /// Scale uniformly to cover bounds (`xMidYMid slice`).
    Cover,
    /// Stretch to fill bounds.
    Fill,
}

/// Metadata summary extracted from a decoded `VA01` [`CompiledAsset`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsObject)]
pub struct VecAnimInfo {
    /// Intrinsic width in user units.
    pub width: f32,
    /// Intrinsic height in user units.
    pub height: f32,
    /// Total cycle duration in milliseconds (`0` for static assets).
    pub duration_ms: u32,
    /// Derived frame rate when `duration_ms > 0` and `frame_count > 1`.
    pub fps: Option<f32>,
    /// Whether the asset's default playback loops continuously.
    pub loops: bool,
    /// Payload kind (`"vector"`, `"bakedFrames"`, or `"rigged"`).
    pub payload_kind: String,
    /// Number of nodes (or baked frames) contained in the payload.
    pub node_count: u32,
    /// Number of animation tracks (or rig parameters) in the payload.
    pub track_count: u32,
}

/// Output of rendering one animation frame across all [`IrPayload`] variants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenderedVecFrame {
    /// Straight (unpremultiplied) 8-bit RGBA pixels (`width * height * 4` bytes).
    Rgba {
        /// Frame width in pixels.
        width: u32,
        /// Frame height in pixels.
        height: u32,
        /// Straight RGBA8 pixel buffer.
        pixels: Vec<u8>,
    },
    /// Canonical SVG document markup emitted for `IrPayload::BakedFrames`.
    SvgMarkup(String),
}

/// Holds mutable runtime state for `IrPayload::Rigged` assets plus reusable scratch buffers.
#[derive(Debug)]
pub struct VecAnimPlaybackState {
    /// Reusable vector compositor scratch.
    pub vector_scratch: RenderScratch,
    /// Reusable evaluated vector scene nodes scratch.
    pub eval_nodes: Vec<IrNode>,
    /// Reusable evaluated Route A vector-rig scene scratch.
    pub rig_vector_scratch: VectorSceneScratch,
    /// Reusable rig mesh/vector compositor scratch.
    pub rig_scratch: RigRenderScratch,
    /// Live rig parameters, controllers, and physics state (present for `IrPayload::Rigged`).
    pub rig_runtime: Option<RigRuntime>,
    /// Last evaluated rig pose.
    pub rig_eval: EvaluatedRig,
}

impl VecAnimPlaybackState {
    /// Creates playback state sized for `asset`.
    pub fn for_asset(asset: &CompiledAsset) -> Self {
        let rig_runtime = match &asset.payload {
            IrPayload::Rigged(rig) => Some(RigRuntime::new(rig)),
            _ => None,
        };
        Self {
            vector_scratch: RenderScratch::default(),
            eval_nodes: Vec::new(),
            rig_vector_scratch: VectorSceneScratch::new(),
            rig_scratch: RigRenderScratch::new(),
            rig_runtime,
            rig_eval: EvaluatedRig::new(),
        }
    }
}

/// Converts an NSH [`Color`] (`0xRRGGBBAA`) into a `vecanim` [`Rgb`].
pub fn color_to_rgb(color: Color) -> Rgb {
    let r = (color.0 >> 24) as u8;
    let g = ((color.0 >> 16) & 0xff) as u8;
    let b = ((color.0 >> 8) & 0xff) as u8;
    Rgb::new(r, g, b)
}

/// Compiles a Lottie JSON string into a `VA01` [`CompiledAsset`].
#[cfg(feature = "compiler")]
pub fn compile_lottie_asset(json: &str, loops: bool) -> Result<CompiledAsset, VecAnimError> {
    let clean = json.strip_prefix('\u{feff}').unwrap_or(json);
    let opts = vecanim_compiler::LottieOptions {
        loops,
        static_pose_secs: None,
    };
    vecanim_compiler::compile_lottie(clean, opts).map_err(|err| VecAnimError::Compile(err.to_string()))
}

/// Compiles a Lottie JSON string into a `VA01` [`CompiledAsset`] using an explicitly provided
/// [`vecanim_compiler::JsExprEngineFactory`] for Lottie `"x"` expressions.
#[cfg(feature = "compiler")]
pub fn compile_lottie_asset_with_expr_engine(
    json: &str,
    loops: bool,
    expr_engine: Option<&dyn vecanim_compiler::JsExprEngineFactory>,
) -> Result<CompiledAsset, VecAnimError> {
    let clean = json.strip_prefix('\u{feff}').unwrap_or(json);
    let opts = vecanim_compiler::LottieOptions {
        loops,
        static_pose_secs: None,
    };
    vecanim_compiler::compile_lottie_with_expr_engine(clean, opts, expr_engine)
        .map_err(|err| VecAnimError::Compile(err.to_string()))
}

/// Stub when `compiler` feature is disabled.
#[cfg(not(feature = "compiler"))]
pub fn compile_lottie_asset(_json: &str, _loops: bool) -> Result<CompiledAsset, VecAnimError> {
    Err(VecAnimError::FeatureUnavailable(
        "Lottie compilation requires the `compiler` feature".to_owned(),
    ))
}

/// Compiles an SVG/SMIL/CSS string into a `VA01` [`CompiledAsset`].
#[cfg(feature = "compiler")]
pub fn compile_svg_asset(svg: &str) -> Result<CompiledAsset, VecAnimError> {
    let clean = svg.strip_prefix('\u{feff}').unwrap_or(svg);
    vecanim_compiler::compile_svg(clean, vecanim_compiler::CompileOptions::default())
        .map_err(|err| VecAnimError::Compile(err.to_string()))
}

/// Stub when `compiler` feature is disabled.
#[cfg(not(feature = "compiler"))]
pub fn compile_svg_asset(_svg: &str) -> Result<CompiledAsset, VecAnimError> {
    Err(VecAnimError::FeatureUnavailable(
        "SVG compilation requires the `compiler` feature".to_owned(),
    ))
}

/// Decodes `VA01` binary bytes into a [`CompiledAsset`].
pub fn decode_va_bytes(bytes: &[u8]) -> Result<CompiledAsset, VecAnimError> {
    CompiledAsset::decode(bytes).map_err(VecAnimError::from)
}

/// Extracts [`VecAnimInfo`] from a decoded [`CompiledAsset`].
pub fn inspect_compiled_asset(asset: &CompiledAsset) -> VecAnimInfo {
    let positive_or_fallback = |v: f32| if v.is_finite() && v > 0.0 { v } else { 1.0 };
    let width = positive_or_fallback(asset.width.unwrap_or(asset.view_box[2]));
    let height = positive_or_fallback(asset.height.unwrap_or(asset.view_box[3]));
    let mut duration_ms = asset.anim.map_or(0, compute_asset_duration_ms);
    let fps = asset.anim.and_then(compute_asset_fps);
    let loops = asset.flags.contains(AssetFlags::LOOPS) || asset.anim.is_some_and(|anim| anim.spec.loops());

    let (payload_kind, node_count, track_count) = match &asset.payload {
        IrPayload::Vector(scene) => {
            ("vector".to_owned(), scene.nodes.len() as u32, scene.tracks.len() as u32)
        },
        IrPayload::BakedFrames { anim_frames, .. } => {
            if duration_ms == 0 {
                duration_ms = anim_frames.iter().map(|(t_ms, _)| *t_ms).max().unwrap_or(0);
            }
            ("bakedFrames".to_owned(), anim_frames.len().max(1) as u32, 0)
        },
        IrPayload::Rigged(rig) => ("rigged".to_owned(), rig.nodes.len() as u32, rig.params.len() as u32),
    };

    VecAnimInfo {
        width,
        height,
        duration_ms,
        fps,
        loops,
        payload_kind,
        node_count,
        track_count,
    }
}

/// Renders one frame of `asset` at `(width, height)` and `time_ms` across all [`IrPayload`] variants.
///
/// Never silently produces blank pixels for unsupported payloads; returns [`RenderedVecFrame::SvgMarkup`]
/// for [`IrPayload::BakedFrames`], or straight RGBA8 for [`IrPayload::Vector`] and [`IrPayload::Rigged`].
pub fn render_compiled_frame(
    asset: &CompiledAsset,
    width: u32,
    height: u32,
    time_ms: u32,
    dt_secs: f32,
    color: Option<Rgb>,
    state: &mut VecAnimPlaybackState,
) -> Result<RenderedVecFrame, VecAnimError> {
    render_compiled_frame_fitted(asset, width, height, time_ms, dt_secs, color, VecAnimFit::Contain, state)
}

/// Renders one animation frame using the requested [`VecAnimFit`] strategy.
#[allow(clippy::too_many_arguments)]
pub fn render_compiled_frame_fitted(
    asset: &CompiledAsset,
    width: u32,
    height: u32,
    time_ms: u32,
    dt_secs: f32,
    color: Option<Rgb>,
    fit: VecAnimFit,
    state: &mut VecAnimPlaybackState,
) -> Result<RenderedVecFrame, VecAnimError> {
    if width == 0 || height == 0 {
        return Err(VecAnimError::InvalidInput(format!(
            "render dimensions must be non-zero, got {width}x{height}"
        )));
    }

    match &asset.payload {
        IrPayload::Vector(_) => {
            checked_raster_surface_len(width, height)?;
            let opts = RenderOptions {
                time_ms: Some(time_ms),
                color,
                apply_bleed: true,
                ..Default::default()
            };
            state.eval_nodes.clear();
            let mut eval = eval_asset_into(asset, opts, &mut state.eval_nodes).ok_or_else(|| {
                VecAnimError::UnsupportedPayload("vector renderer rejected asset payload".to_owned())
            })?;
            let pixels = match fit {
                VecAnimFit::Contain => {
                    let mut pixmap = Pixmap::new(width, height).ok_or_else(|| {
                        VecAnimError::InvalidInput(format!("failed to allocate pixmap for {width}x{height}"))
                    })?;
                    if !render_evaluated_tile_with_scratch(
                        asset,
                        &eval,
                        width,
                        height,
                        0,
                        0,
                        opts,
                        &mut pixmap,
                        &mut state.vector_scratch,
                    ) {
                        return Err(VecAnimError::UnsupportedPayload(
                            "vector renderer rejected asset payload".to_owned(),
                        ));
                    }
                    pixmap.into_straight_rgba()
                },
                VecAnimFit::Cover => {
                    eval.view_box = compute_cover_view_box(eval.view_box, width, height)?;
                    let mut pixmap = Pixmap::new(width, height).ok_or_else(|| {
                        VecAnimError::InvalidInput(format!("failed to allocate pixmap for {width}x{height}"))
                    })?;
                    if !render_evaluated_tile_with_scratch(
                        asset,
                        &eval,
                        width,
                        height,
                        0,
                        0,
                        opts,
                        &mut pixmap,
                        &mut state.vector_scratch,
                    ) {
                        return Err(VecAnimError::UnsupportedPayload(
                            "vector renderer rejected asset payload".to_owned(),
                        ));
                    }
                    pixmap.into_straight_rgba()
                },
                VecAnimFit::Fill => {
                    let fill_xform = compute_fill_transform(eval.view_box, width, height)?;
                    render_evaluated_scene_fill(
                        asset,
                        &mut eval,
                        width,
                        height,
                        fill_xform,
                        opts,
                        &mut state.vector_scratch,
                    )?
                },
            };
            Ok(RenderedVecFrame::Rgba {
                width,
                height,
                pixels,
            })
        },
        IrPayload::Rigged(rig) => {
            let out_len = checked_raster_surface_len(width, height)?;
            validate_rig_view_box(asset.view_box)?;
            enum PreparedRigPlan {
                Contain,
                Cover((u32, u32, i32, i32)),
                FillVector([f32; 6]),
                FillStretch((u32, u32)),
            }
            let rig_max_dim = rig_virtual_dim_limit(rig);
            let plan = match fit {
                VecAnimFit::Contain => PreparedRigPlan::Contain,
                VecAnimFit::Cover => PreparedRigPlan::Cover(compute_rig_cover_tile(
                    asset.view_box,
                    width,
                    height,
                    rig_max_dim,
                )?),
                VecAnimFit::Fill => {
                    if is_pure_simple_vector_rig(rig) {
                        PreparedRigPlan::FillVector(compute_fill_transform(asset.view_box, width, height)?)
                    } else {
                        let (full_w, full_h) =
                            compute_rig_fill_virtual_size(asset.view_box, width, height, rig_max_dim)?;
                        PreparedRigPlan::FillStretch((full_w, full_h))
                    }
                },
            };
            step_rig_runtime(asset, dt_secs, state)?;
            let opts = RigRenderOptions {
                color,
                ..Default::default()
            };
            let pixels = match plan {
                PreparedRigPlan::Contain => {
                    let mut pixmap = Pixmap::new(width, height).ok_or_else(|| {
                        VecAnimError::InvalidInput(format!("failed to allocate pixmap for {width}x{height}"))
                    })?;
                    if !render_rig_asset(asset, &state.rig_eval, opts, &mut pixmap, &mut state.rig_scratch) {
                        return Err(VecAnimError::UnsupportedPayload(
                            "rigged puppet renderer rejected asset payload".to_owned(),
                        ));
                    }
                    pixmap.into_straight_rgba()
                },
                PreparedRigPlan::Cover((full_w, full_h, tile_x, tile_y)) => {
                    let mut pixmap = Pixmap::new(width, height).ok_or_else(|| {
                        VecAnimError::InvalidInput(format!("failed to allocate pixmap for {width}x{height}"))
                    })?;
                    if !render_rig_asset_tile(
                        asset,
                        &state.rig_eval,
                        full_w,
                        full_h,
                        tile_x,
                        tile_y,
                        opts,
                        &mut pixmap,
                        &mut state.rig_scratch,
                    ) {
                        return Err(VecAnimError::UnsupportedPayload(
                            "rigged puppet renderer rejected asset payload".to_owned(),
                        ));
                    }
                    pixmap.into_straight_rgba()
                },
                PreparedRigPlan::FillVector(fill_xform) => {
                    if let Some(mut eval) = eval_vector_scene_into(
                        rig,
                        &state.rig_eval,
                        asset.view_box,
                        true,
                        &mut state.rig_vector_scratch,
                    ) {
                        let vopts = RenderOptions {
                            color,
                            ..Default::default()
                        };
                        render_evaluated_scene_fill(
                            asset,
                            &mut eval,
                            width,
                            height,
                            fill_xform,
                            vopts,
                            &mut state.vector_scratch,
                        )?
                    } else {
                        vec![0u8; out_len]
                    }
                },
                PreparedRigPlan::FillStretch((full_w, full_h)) => {
                    render_rig_fill_stretch(asset, full_w, full_h, width, height, opts, state)?
                },
            };
            Ok(RenderedVecFrame::Rgba {
                width,
                height,
                pixels,
            })
        },
        IrPayload::BakedFrames { anim_frames, .. } => {
            let markup = if let Some(header) = asset.anim
                && let PlaybackMode::IntroLoop {
                    intro_ms,
                    loop_ms,
                    intro_frames: 0,
                } = header.spec.mode
                && !anim_frames.is_empty()
            {
                emit_zero_intro_baked_svg(asset, anim_frames, header, intro_ms, loop_ms, time_ms, color)
            } else {
                let opts = RenderOptions {
                    time_ms: Some(time_ms),
                    color,
                    apply_bleed: true,
                    ..Default::default()
                };
                emit_svg(asset, opts)
            };
            if markup.is_empty() {
                return Err(VecAnimError::UnsupportedPayload(
                    "baked frame emitted empty SVG markup".to_owned(),
                ));
            }
            let out = if asset.is_no_derivatives() {
                markup
            } else {
                apply_svg_viewport_and_preserve_aspect(&markup, width, height, fit)
            };
            Ok(RenderedVecFrame::SvgMarkup(out))
        },
    }
}

fn compute_asset_duration_ms(anim: IrAnimHeader) -> u32 {
    match anim.spec.mode {
        PlaybackMode::Phased { .. } => {
            let n = anim.spec.frame_count.max(2);
            anim.sample_time_ms_for_frame(n - 1, n)
        },
        PlaybackMode::IntroLoop {
            loop_ms,
            intro_frames: 0,
            ..
        } => loop_ms.max(0.0).round() as u32,
        _ => anim.spec.duration_ms().max(0.0).round() as u32,
    }
}

fn compute_asset_fps(anim: IrAnimHeader) -> Option<f32> {
    let frames = anim.spec.frame_count;
    if frames <= 1 {
        return None;
    }
    match anim.spec.mode {
        PlaybackMode::Loop { duration_ms } => {
            (duration_ms > 0.0).then_some((frames as f32 * 1000.0) / duration_ms)
        },
        PlaybackMode::IntroLoop {
            intro_ms,
            loop_ms,
            intro_frames,
        } => {
            let dur = if intro_frames == 0 {
                loop_ms
            } else {
                intro_ms + loop_ms
            };
            (dur > 0.0).then_some((frames as f32 * 1000.0) / dur)
        },
        PlaybackMode::Phased {
            forward_ms,
            reverse_ms,
            forward_count,
        } => {
            let fwd_n = forward_count.clamp(1, frames);
            let rev_n = frames - fwd_n;
            let dur = if rev_n == 0 {
                forward_ms
            } else if fwd_n == 1 {
                reverse_ms
            } else {
                forward_ms + reverse_ms
            };
            (dur > 0.0).then(|| ((frames - 1) as f32 * 1000.0) / dur)
        },
        PlaybackMode::OneShot { duration_ms, .. }
        | PlaybackMode::Reversible {
            forward_ms: duration_ms,
            ..
        } => (duration_ms > 0.0).then(|| ((frames - 1) as f32 * 1000.0) / duration_ms),
    }
}

pub(crate) fn step_rig_runtime(
    asset: &CompiledAsset,
    dt_secs: f32,
    state: &mut VecAnimPlaybackState,
) -> Result<(), VecAnimError> {
    let IrPayload::Rigged(rig) = &asset.payload else {
        return Ok(());
    };
    if !dt_secs.is_finite() || dt_secs < 0.0 {
        return Err(VecAnimError::InvalidInput(format!(
            "rig dt_secs must be finite and non-negative, got {dt_secs}"
        )));
    }
    if dt_secs > MAX_RIG_STEP_SECS {
        return Err(VecAnimError::InvalidInput(format!(
            "rig dt_secs ({dt_secs}s) exceeds maximum single-call simulation step ({MAX_RIG_STEP_SECS}s)"
        )));
    }
    let runtime = state.rig_runtime.get_or_insert_with(|| RigRuntime::new(rig));
    if dt_secs == 0.0 {
        runtime.eval_only(rig, &mut state.rig_eval);
    } else if dt_secs <= MAX_RIG_SUBSTEP_SECS {
        runtime.step_and_eval(rig, dt_secs, &mut state.rig_eval);
    } else {
        let full_steps = ((f64::from(dt_secs) / f64::from(MAX_RIG_SUBSTEP_SECS)).floor() as u32)
            .min(MAX_RIG_SUBSTEPS_PER_FRAME);
        for _ in 0..full_steps {
            runtime.step_and_eval(rig, MAX_RIG_SUBSTEP_SECS, &mut state.rig_eval);
        }
        let remainder = (f64::from(dt_secs) - f64::from(full_steps) * f64::from(MAX_RIG_SUBSTEP_SECS)) as f32;
        if remainder > f32::EPSILON * dt_secs * 2.0 {
            runtime.step_and_eval(rig, remainder, &mut state.rig_eval);
        }
    }
    Ok(())
}

fn compute_fill_transform(view_box: [f32; 4], width: u32, height: u32) -> Result<[f32; 6], VecAnimError> {
    let [vx, vy, vw, vh] = view_box;
    if !(vx.is_finite() && vy.is_finite() && vw.is_finite() && vh.is_finite() && vw > 0.0 && vh > 0.0) {
        return Err(VecAnimError::InvalidInput(format!(
            "invalid asset viewBox for Fill fit: {view_box:?}"
        )));
    }
    let sx = width as f32 / vw;
    let sy = height as f32 / vh;
    let tx = (-f64::from(vx) * f64::from(sx)) as f32;
    let ty = (-f64::from(vy) * f64::from(sy)) as f32;
    if !(sx.is_finite() && sy.is_finite() && sx > 0.0 && sy > 0.0 && tx.is_finite() && ty.is_finite()) {
        return Err(VecAnimError::InvalidInput(format!(
            "Fill transform is not representable for {view_box:?} into {width}x{height}"
        )));
    }
    Ok([sx, 0.0, 0.0, sy, tx, ty])
}

#[allow(clippy::too_many_arguments)]
fn render_evaluated_scene_fill(
    asset: &CompiledAsset,
    eval: &mut EvaluatedScene<'_>,
    width: u32,
    height: u32,
    fill_transform: [f32; 6],
    opts: RenderOptions,
    vector_scratch: &mut RenderScratch,
) -> Result<Vec<u8>, VecAnimError> {
    let mut pixmap = Pixmap::new(width, height).ok_or_else(|| {
        VecAnimError::InvalidInput(format!("failed to allocate pixmap for {width}x{height}"))
    })?;
    let nodes = eval.nodes.to_mut();
    let wrapper_idx = u32::try_from(nodes.len())
        .map_err(|_| VecAnimError::InvalidAsset("scene node count exceeds u32::MAX".to_owned()))?;
    nodes.push(IrNode::Group(IrGroup {
        transform: fill_transform,
        opacity: 1.0,
        visible: true,
        clip_id: None,
        mask_id: None,
        children: eval.scene.root_children.clone(),
    }));
    eval.view_box = [0.0, 0.0, width as f32, height as f32];
    if !render_evaluated_subrange_tile_with_bounds(
        asset,
        eval,
        wrapper_idx..(wrapper_idx + 1),
        1.0,
        None,
        width,
        height,
        0,
        0,
        opts,
        &mut pixmap,
        vector_scratch,
    ) {
        return Err(VecAnimError::UnsupportedPayload(
            "vector renderer rejected asset payload".to_owned(),
        ));
    }
    Ok(pixmap.into_straight_rgba())
}

fn emit_zero_intro_baked_svg(
    asset: &CompiledAsset,
    anim_frames: &[(u32, String)],
    header: IrAnimHeader,
    intro_ms: f32,
    loop_ms: f32,
    time_ms: u32,
    color: Option<Rgb>,
) -> String {
    let intro_dur = u64::from(secs_to_ms_round((f64::from(intro_ms) / 1000.0).max(0.0)));
    let dur = u64::from(secs_to_ms_round((f64::from(loop_ms) / 1000.0).max(0.0))).max(1);
    let offset = u64::from(header.loop_steady_offset_ms).max(intro_dur);
    let t = u64::from(time_ms);
    let rem = if t >= offset {
        (t - offset) % dur
    } else {
        (dur - ((offset - t) % dur)) % dur
    };
    let query = offset.saturating_add(rem);

    let mut best_idx = 0usize;
    let mut best_dist = u64::MAX;
    for (i, (ft, _)) in anim_frames.iter().enumerate() {
        let mut d = u64::from(*ft).abs_diff(query);
        let wrap_d = dur.abs_diff(d);
        if wrap_d < d {
            d = wrap_d;
        }
        if d < best_dist {
            best_dist = d;
            best_idx = i;
        }
    }

    let base = anim_frames[best_idx].1.as_str();
    let effective_color = if asset.is_no_derivatives() { None } else { color };
    if base.contains(BAKED_COLOR_SLOT) {
        let replacement = match effective_color {
            Some(rgb) if asset.supports_color() => Some(rgb.hex()),
            _ => None,
        };
        let token = replacement.as_deref().unwrap_or("currentColor");
        base.replace(BAKED_COLOR_SLOT, token)
    } else if !asset.flags.contains(AssetFlags::BAKED_COLOR_SLOTS)
        && let Some(rgb) = effective_color
        && asset.supports_color()
    {
        replace_current_color_fast(base, rgb)
    } else {
        base.to_owned()
    }
}

fn checked_raster_surface_len(width: u32, height: u32) -> Result<usize, VecAnimError> {
    if width > MAX_RASTER_SURFACE_DIM || height > MAX_RASTER_SURFACE_DIM {
        return Err(VecAnimError::InvalidInput(format!(
            "render dimensions exceed rasterizer single-axis limit ({MAX_RASTER_SURFACE_DIM}): {width}x{height}"
        )));
    }
    checked_rgba_len(width, height)
}

fn checked_rgba_len(width: u32, height: u32) -> Result<usize, VecAnimError> {
    let pixels = (width as usize).checked_mul(height as usize).ok_or_else(|| {
        VecAnimError::InvalidInput(format!("render dimensions overflow pixel count: {width}x{height}"))
    })?;
    if pixels > MAX_RENDER_PIXELS {
        return Err(VecAnimError::InvalidInput(format!(
            "render dimensions exceed maximum pixel budget ({MAX_RENDER_PIXELS}): {width}x{height}"
        )));
    }
    let len = pixels.checked_mul(4).ok_or_else(|| {
        VecAnimError::InvalidInput(format!("render dimensions overflow RGBA buffer size: {width}x{height}"))
    })?;
    if len > MAX_RENDER_RGBA_BYTES || len > isize::MAX as usize {
        return Err(VecAnimError::InvalidInput(format!(
            "render dimensions exceed maximum RGBA buffer budget ({MAX_RENDER_RGBA_BYTES} bytes): {width}x{height}"
        )));
    }
    Ok(len)
}

fn compute_cover_view_box(
    view_box: [f32; 4],
    target_w: u32,
    target_h: u32,
) -> Result<[f32; 4], VecAnimError> {
    let [vx, vy, vw, vh] = view_box.map(f64::from);
    if !(vx.is_finite() && vy.is_finite() && vw.is_finite() && vh.is_finite() && vw > 0.0 && vh > 0.0) {
        return Err(VecAnimError::InvalidInput(format!(
            "invalid asset viewBox for Cover fit: {view_box:?}"
        )));
    }
    let tw = f64::from(target_w);
    let th = f64::from(target_h);
    let scale = (tw / vw).max(th / vh);
    let crop_w = (tw / scale) as f32;
    let crop_h = (th / scale) as f32;
    let crop_x = (vx + (vw - f64::from(crop_w)) * 0.5) as f32;
    let crop_y = (vy + (vh - f64::from(crop_h)) * 0.5) as f32;
    if !(crop_w.is_finite()
        && crop_h.is_finite()
        && crop_w > 0.0
        && crop_h > 0.0
        && crop_x.is_finite()
        && crop_y.is_finite())
    {
        return Err(VecAnimError::InvalidInput(format!(
            "Cover crop viewBox is not representable for {view_box:?} into {target_w}x{target_h}"
        )));
    }
    Ok([crop_x, crop_y, crop_w, crop_h])
}

fn validate_rig_view_box(view_box: [f32; 4]) -> Result<(), VecAnimError> {
    let [vx, vy, vw, vh] = view_box;
    if vx.is_finite() && vy.is_finite() && vw.is_finite() && vh.is_finite() && vw > 0.0 && vh > 0.0 {
        Ok(())
    } else {
        Err(VecAnimError::InvalidInput(format!("invalid rig viewBox: {view_box:?}")))
    }
}

fn rig_virtual_dim_limit(rig: &vecanim_ir::IrRigScene) -> f64 {
    if rig
        .nodes
        .iter()
        .any(|node| matches!(node.kind, vecanim_ir::IrRigNodeKind::Mesh(_)))
    {
        MAX_RIG_MESH_VIRTUAL_DIM
    } else {
        MAX_RIG_VECTOR_VIRTUAL_DIM
    }
}

fn compute_rig_cover_tile(
    view_box: [f32; 4],
    target_w: u32,
    target_h: u32,
    max_dim: f64,
) -> Result<(u32, u32, i32, i32), VecAnimError> {
    let (full_w, full_h) = compute_rig_virtual_size(view_box, target_w, target_h, max_dim, "Cover")?;
    let tile_x = (full_w.saturating_sub(target_w) / 2) as i32;
    let tile_y = (full_h.saturating_sub(target_h) / 2) as i32;
    Ok((full_w, full_h, tile_x, tile_y))
}

fn compute_rig_fill_virtual_size(
    view_box: [f32; 4],
    target_w: u32,
    target_h: u32,
    max_dim: f64,
) -> Result<(u32, u32), VecAnimError> {
    validate_rig_view_box(view_box)?;
    let vw = f64::from(view_box[2]);
    let vh = f64::from(view_box[3]);
    let tw = f64::from(target_w);
    let th = f64::from(target_h);
    let base_scale = (tw / vw).max(th / vh);
    let min_axis_px = 4.0_f64;
    let boosted_scale = base_scale.max(min_axis_px / vw).max(min_axis_px / vh);
    let scale = if (vw * boosted_scale).ceil() <= max_dim && (vh * boosted_scale).ceil() <= max_dim {
        boosted_scale
    } else {
        base_scale
    };
    let full_w_f = (vw * scale).ceil().max(tw);
    let full_h_f = (vh * scale).ceil().max(th);
    if !full_w_f.is_finite() || !full_h_f.is_finite() || full_w_f > max_dim || full_h_f > max_dim {
        return Err(VecAnimError::InvalidInput(format!(
            "rig Fill virtual dimensions exceed renderer limit for {view_box:?} into {target_w}x{target_h}"
        )));
    }
    Ok((full_w_f as u32, full_h_f as u32))
}

fn compute_rig_virtual_size(
    view_box: [f32; 4],
    target_w: u32,
    target_h: u32,
    max_dim: f64,
    fit_label: &str,
) -> Result<(u32, u32), VecAnimError> {
    validate_rig_view_box(view_box)?;
    let vw = f64::from(view_box[2]);
    let vh = f64::from(view_box[3]);
    let tw = f64::from(target_w);
    let th = f64::from(target_h);
    let scale = (tw / vw).max(th / vh);
    let full_w_f = (vw * scale).ceil().max(tw);
    let full_h_f = (vh * scale).ceil().max(th);
    if !full_w_f.is_finite() || !full_h_f.is_finite() || full_w_f > max_dim || full_h_f > max_dim {
        return Err(VecAnimError::InvalidInput(format!(
            "rig {fit_label} virtual dimensions exceed renderer limit for {view_box:?} into {target_w}x{target_h}"
        )));
    }
    Ok((full_w_f as u32, full_h_f as u32))
}

fn compute_rig_content_subrect(view_box: [f32; 4], full_w: u32, full_h: u32) -> (f64, f64, f64, f64) {
    const SNAP_EPS: f64 = 1e-9;
    let vw = f64::from(view_box[2]);
    let vh = f64::from(view_box[3]);
    let fw = f64::from(full_w);
    let fh = f64::from(full_h);
    let sx = fw / vw;
    let sy = fh / vh;
    let (content_w, content_h) = if sx <= sy {
        (fw, (vh * sx).min(fh))
    } else {
        ((vw * sy).min(fw), fh)
    };
    let raw_x0 = (fw - content_w) * 0.5;
    let raw_y0 = (fh - content_h) * 0.5;
    let raw_x1 = raw_x0 + content_w;
    let raw_y1 = raw_y0 + content_h;

    let snap_axis = |raw0: f64, raw1: f64, full: u32, full_f: f64| -> (f64, f64) {
        if full == 1 {
            return (0.0, 1.0);
        }
        let i0 = (raw0 - SNAP_EPS).ceil().clamp(0.0, full_f);
        let i1 = (raw1 + SNAP_EPS).floor().clamp(0.0, full_f);
        if i1 > i0 {
            (i0, i1)
        } else {
            let clamped0 = raw0.clamp(0.0, (full - 1) as f64);
            (clamped0, raw1.max(clamped0 + 1.0).min(full_f))
        }
    };

    let (x0, x1) = snap_axis(raw_x0, raw_x1, full_w, fw);
    let (y0, y1) = snap_axis(raw_y0, raw_y1, full_h, fh);
    (x0, y0, x1 - x0, y1 - y0)
}

fn render_rig_fill_stretch(
    asset: &CompiledAsset,
    full_w: u32,
    full_h: u32,
    dst_w: u32,
    dst_h: u32,
    opts: RigRenderOptions,
    state: &mut VecAnimPlaybackState,
) -> Result<Vec<u8>, VecAnimError> {
    let (sub_x, sub_y, sub_w, sub_h) = compute_rig_content_subrect(asset.view_box, full_w, full_h);
    if checked_raster_surface_len(full_w, full_h).is_ok() {
        let mut pixmap = Pixmap::new(full_w, full_h).ok_or_else(|| {
            VecAnimError::InvalidInput(format!("failed to allocate pixmap for {full_w}x{full_h}"))
        })?;
        if !render_rig_asset(asset, &state.rig_eval, opts, &mut pixmap, &mut state.rig_scratch) {
            return Err(VecAnimError::UnsupportedPayload(
                "rigged puppet renderer rejected asset payload".to_owned(),
            ));
        }
        return stretch_straight_rgba_subrect(
            pixmap.into_straight_rgba(),
            full_w,
            full_h,
            sub_x,
            sub_y,
            sub_w,
            sub_h,
            dst_w,
            dst_h,
        );
    }

    // Virtual proportional surface exceeds single-pixmap budget: tile source strips on demand.
    let out_len = checked_rgba_len(dst_w, dst_h)?;
    let mut out = Vec::new();
    out.try_reserve_exact(out_len).map_err(|_| {
        VecAnimError::InvalidInput(format!("failed to allocate RGBA buffer for {dst_w}x{dst_h}"))
    })?;
    out.resize(out_len, 0);

    let x_chunks = build_resample_axis_chunks_subrect(sub_x, sub_w, full_w, dst_w, FILL_TILE_MAX_DIM);
    let y_chunks = build_resample_axis_chunks_subrect(sub_y, sub_h, full_h, dst_h, FILL_TILE_MAX_DIM);
    let dst_w_us = dst_w as usize;
    let min_y = sub_y.clamp(0.0, (full_h - 1) as f64);
    let max_y = (sub_y + sub_h - 1.0).clamp(min_y, (full_h - 1) as f64);
    let min_x = sub_x.clamp(0.0, (full_w - 1) as f64);
    let max_x = (sub_x + sub_w - 1.0).clamp(min_x, (full_w - 1) as f64);

    for &(dy_start, dy_end, src_y0, tile_h) in &y_chunks {
        for &(dx_start, dx_end, src_x0, tile_w) in &x_chunks {
            let mut tile_pixmap = Pixmap::new(tile_w, tile_h).ok_or_else(|| {
                VecAnimError::InvalidInput(format!("failed to allocate pixmap tile for {tile_w}x{tile_h}"))
            })?;
            if !render_rig_asset_tile(
                asset,
                &state.rig_eval,
                full_w,
                full_h,
                src_x0 as i32,
                src_y0 as i32,
                opts,
                &mut tile_pixmap,
                &mut state.rig_scratch,
            ) {
                return Err(VecAnimError::UnsupportedPayload(
                    "rigged puppet renderer rejected asset payload".to_owned(),
                ));
            }
            let src = tile_pixmap.into_straight_rgba();
            let tile_w_us = tile_w as usize;
            let max_y_idx = (max_y.ceil() as u32).min(full_h - 1);
            let max_x_idx = (max_x.ceil() as u32).min(full_w - 1);
            for dy in dy_start..dy_end {
                let sy =
                    (sub_y + ((f64::from(dy) + 0.5) / f64::from(dst_h)) * sub_h - 0.5).clamp(min_y, max_y);
                let y0 = sy.floor() as u32;
                let y1 = (y0 + 1).min(max_y_idx);
                let fy = (sy - f64::from(y0)) as f32;
                let ly0 = (y0 - src_y0) as usize;
                let ly1 = (y1 - src_y0) as usize;
                let src_row0 = ly0 * tile_w_us;
                let src_row1 = ly1 * tile_w_us;
                let dst_row = (dy as usize) * dst_w_us;
                for dx in dx_start..dx_end {
                    let sx = (sub_x + ((f64::from(dx) + 0.5) / f64::from(dst_w)) * sub_w - 0.5)
                        .clamp(min_x, max_x);
                    let x0 = sx.floor() as u32;
                    let x1 = (x0 + 1).min(max_x_idx);
                    let fx = (sx - f64::from(x0)) as f32;
                    let lx0 = (x0 - src_x0) as usize;
                    let lx1 = (x1 - src_x0) as usize;
                    let p00 = &src[(src_row0 + lx0) * 4..][..4];
                    let p10 = &src[(src_row0 + lx1) * 4..][..4];
                    let p01 = &src[(src_row1 + lx0) * 4..][..4];
                    let p11 = &src[(src_row1 + lx1) * 4..][..4];
                    blend_bilinear_straight(
                        p00,
                        p10,
                        p01,
                        p11,
                        fx,
                        fy,
                        &mut out[(dst_row + dx as usize) * 4..][..4],
                    );
                }
            }
        }
    }
    Ok(out)
}

fn build_resample_axis_chunks_subrect(
    sub_start: f64,
    sub_len: f64,
    full_len: u32,
    dst_len: u32,
    max_tile: u32,
) -> Vec<(u32, u32, u32, u32)> {
    let mut chunks = Vec::new();
    let min_coord = sub_start.clamp(0.0, (full_len - 1) as f64);
    let max_coord = (sub_start + sub_len - 1.0).clamp(min_coord, (full_len - 1) as f64);
    let max_idx = (max_coord.ceil() as u32).min(full_len - 1);
    let mut d_start = 0u32;
    while d_start < dst_len {
        let s_start = (sub_start + ((f64::from(d_start) + 0.5) / f64::from(dst_len)) * sub_len - 0.5)
            .clamp(min_coord, max_coord);
        let src_min = s_start.floor() as u32;
        let mut src_max = (src_min + 1).min(max_idx);
        let mut d_end = d_start + 1;
        while d_end < dst_len {
            let s_next = (sub_start + ((f64::from(d_end) + 0.5) / f64::from(dst_len)) * sub_len - 0.5)
                .clamp(min_coord, max_coord);
            let next_max = (s_next.floor() as u32 + 1).min(max_idx);
            if next_max - src_min + 1 > max_tile {
                break;
            }
            src_max = next_max;
            d_end += 1;
        }
        chunks.push((d_start, d_end, src_min, src_max - src_min + 1));
        d_start = d_end;
    }
    chunks
}

fn blend_bilinear_straight(p00: &[u8], p10: &[u8], p01: &[u8], p11: &[u8], fx: f32, fy: f32, dst: &mut [u8]) {
    let w00 = (1.0 - fx) * (1.0 - fy);
    let w10 = fx * (1.0 - fy);
    let w01 = (1.0 - fx) * fy;
    let w11 = fx * fy;

    let a00 = f32::from(p00[3]);
    let a10 = f32::from(p10[3]);
    let a01 = f32::from(p01[3]);
    let a11 = f32::from(p11[3]);
    let a = w00 * a00 + w10 * a10 + w01 * a01 + w11 * a11;

    if a <= 0.5 {
        dst[..4].fill(0);
    } else {
        for ch in 0..3 {
            let premul = w00 * f32::from(p00[ch]) * a00
                + w10 * f32::from(p10[ch]) * a10
                + w01 * f32::from(p01[ch]) * a01
                + w11 * f32::from(p11[ch]) * a11;
            dst[ch] = (premul / a).round().clamp(0.0, 255.0) as u8;
        }
        dst[3] = a.round().clamp(0.0, 255.0) as u8;
    }
}

#[allow(clippy::too_many_arguments)]
fn stretch_straight_rgba_subrect(
    src: Vec<u8>,
    src_w: u32,
    src_h: u32,
    sub_x: f64,
    sub_y: f64,
    sub_w: f64,
    sub_h: f64,
    dst_w: u32,
    dst_h: u32,
) -> Result<Vec<u8>, VecAnimError> {
    let out_len = checked_rgba_len(dst_w, dst_h)?;
    if src_w == dst_w
        && src_h == dst_h
        && sub_x == 0.0
        && sub_y == 0.0
        && (sub_w - f64::from(src_w)).abs() < 1e-6
        && (sub_h - f64::from(src_h)).abs() < 1e-6
    {
        return Ok(src);
    }
    let mut out = Vec::new();
    out.try_reserve_exact(out_len).map_err(|_| {
        VecAnimError::InvalidInput(format!("failed to allocate RGBA buffer for {dst_w}x{dst_h}"))
    })?;
    out.resize(out_len, 0);

    let src_w_us = src_w as usize;
    let dst_w_us = dst_w as usize;
    let min_y = sub_y.clamp(0.0, (src_h - 1) as f64);
    let max_y = (sub_y + sub_h - 1.0).clamp(min_y, (src_h - 1) as f64);
    let max_y_idx = (max_y.ceil() as usize).min((src_h - 1) as usize);
    let min_x = sub_x.clamp(0.0, (src_w - 1) as f64);
    let max_x = (sub_x + sub_w - 1.0).clamp(min_x, (src_w - 1) as f64);
    let max_x_idx = (max_x.ceil() as usize).min((src_w - 1) as usize);
    for y in 0..dst_h {
        let sy = (sub_y + ((f64::from(y) + 0.5) / f64::from(dst_h)) * sub_h - 0.5).clamp(min_y, max_y);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(max_y_idx);
        let fy = (sy - y0 as f64) as f32;
        let dst_row = (y as usize) * dst_w_us;
        let src_row0 = y0 * src_w_us;
        let src_row1 = y1 * src_w_us;
        for x in 0..dst_w {
            let sx = (sub_x + ((f64::from(x) + 0.5) / f64::from(dst_w)) * sub_w - 0.5).clamp(min_x, max_x);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(max_x_idx);
            let fx = (sx - x0 as f64) as f32;

            let p00 = &src[(src_row0 + x0) * 4..][..4];
            let p10 = &src[(src_row0 + x1) * 4..][..4];
            let p01 = &src[(src_row1 + x0) * 4..][..4];
            let p11 = &src[(src_row1 + x1) * 4..][..4];
            blend_bilinear_straight(p00, p10, p01, p11, fx, fy, &mut out[(dst_row + x as usize) * 4..][..4]);
        }
    }
    Ok(out)
}

fn find_tag_attr_value<'a>(
    markup: &'a str,
    attrs_start: usize,
    tag_end: usize,
    attr_name: &str,
) -> Option<&'a str> {
    let bytes = markup.as_bytes();
    let mut i = attrs_start;
    while i < tag_end {
        while i < tag_end && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        }
        if i >= tag_end || bytes[i] == b'/' {
            break;
        }
        let name_start = i;
        while i < tag_end && !matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n' | b'=' | b'/' | b'>') {
            i += 1;
        }
        let name = &markup[name_start..i];
        while i < tag_end && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        }
        if i >= tag_end || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < tag_end && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        }
        if i >= tag_end {
            break;
        }
        let quote = bytes[i];
        if quote != b'"' && quote != b'\'' {
            while i < tag_end && !matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>') {
                i += 1;
            }
            continue;
        }
        let val_start = i + 1;
        let rel_end = markup[val_start..tag_end].find(quote as char)?;
        let val_end = val_start + rel_end;
        if name == attr_name {
            return Some(&markup[val_start..val_end]);
        }
        i = val_end + 1;
    }
    None
}

struct RootSvgTag<'a> {
    tag_start: usize,
    name_end: usize,
    tag_end: usize,
    prefix: Option<&'a str>,
}

fn find_root_svg_tag(markup: &str) -> Option<RootSvgTag<'_>> {
    let bytes = markup.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let rel = markup[i..].find('<')?;
        let start = i + rel;
        let rest = &markup[start..];
        if rest.starts_with("<!--") {
            let end = rest.find("-->")?;
            i = start + end + 3;
            continue;
        }
        if rest.starts_with("<?") {
            let end = rest.find("?>")?;
            i = start + end + 2;
            continue;
        }
        if rest.starts_with("<![CDATA[") {
            let end = rest.find("]]>")?;
            i = start + end + 3;
            continue;
        }
        if rest.starts_with("<!") {
            let mut j = start + 2;
            let mut bracket_depth = 0u32;
            let mut quote: Option<u8> = None;
            while j < bytes.len() {
                let b = bytes[j];
                if quote.is_none() && bracket_depth > 0 && b == b'<' {
                    if markup[j..].starts_with("<!--") {
                        let end = markup[j + 4..].find("-->")?;
                        j += 4 + end + 3;
                        continue;
                    }
                    if markup[j..].starts_with("<?") {
                        let end = markup[j + 2..].find("?>")?;
                        j += 2 + end + 2;
                        continue;
                    }
                }
                if let Some(q) = quote {
                    if b == q {
                        quote = None;
                    }
                } else if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'[' {
                    bracket_depth = bracket_depth.saturating_add(1);
                } else if b == b']' {
                    bracket_depth = bracket_depth.saturating_sub(1);
                } else if b == b'>' && bracket_depth == 0 {
                    i = j + 1;
                    break;
                }
                j += 1;
            }
            if j >= bytes.len() {
                return None;
            }
            continue;
        }
        if rest.starts_with("</") {
            return None;
        }

        // First real element start tag is the XML root; never descend into child elements.
        let name_start = start + 1;
        let mut name_end = name_start;
        while name_end < bytes.len() && !matches!(bytes[name_end], b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>')
        {
            name_end += 1;
        }
        let qname = &markup[name_start..name_end];
        let mut j = name_end;
        let mut quote: Option<u8> = None;
        let mut tag_end = None;
        while j < bytes.len() {
            let b = bytes[j];
            if let Some(q) = quote {
                if b == q {
                    quote = None;
                }
            } else if b == b'"' || b == b'\'' {
                quote = Some(b);
            } else if b == b'>' {
                tag_end = Some(j);
                break;
            }
            j += 1;
        }
        let tag_end = tag_end?;
        if qname == "svg" {
            if find_tag_attr_value(markup, name_end, tag_end, "xmlns")
                .is_none_or(|ns| decode_xml_attr_value(ns) == SVG_NAMESPACE)
            {
                return Some(RootSvgTag {
                    tag_start: start,
                    name_end,
                    tag_end,
                    prefix: None,
                });
            }
            return None;
        }
        if let Some((prefix, "svg")) = qname.split_once(':')
            && !prefix.is_empty()
        {
            let xmlns_attr = format!("xmlns:{prefix}");
            if find_tag_attr_value(markup, name_end, tag_end, &xmlns_attr)
                .is_some_and(|ns| decode_xml_attr_value(ns) == SVG_NAMESPACE)
            {
                return Some(RootSvgTag {
                    tag_start: start,
                    name_end,
                    tag_end,
                    prefix: Some(prefix),
                });
            }
        }
        return None;
    }
    None
}

fn is_xml_char(code: u32) -> bool {
    matches!(
        code,
        0x9 | 0xA | 0xD | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
    )
}

fn decode_xml_attr_value(raw: &str) -> Cow<'_, str> {
    if !raw.contains('&') && !raw.bytes().any(|b| matches!(b, b'\r' | b'\n' | b'\t')) {
        return Cow::Borrowed(raw);
    }
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                    i += 2;
                } else {
                    i += 1;
                }
                out.push(' ');
            },
            b'\n' | b'\t' => {
                out.push(' ');
                i += 1;
            },
            b'&' => {
                if let Some(rel_semi) = raw[i + 1..].find(';') {
                    let entity = &raw[i + 1..i + 1 + rel_semi];
                    let decoded = match entity {
                        "amp" => Some('&'),
                        "lt" => Some('<'),
                        "gt" => Some('>'),
                        "quot" => Some('"'),
                        "apos" => Some('\''),
                        _ if entity.starts_with("#x") => {
                            let hex = &entity[2..];
                            if !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                                u32::from_str_radix(hex, 16)
                                    .ok()
                                    .filter(|&code| is_xml_char(code))
                                    .and_then(char::from_u32)
                            } else {
                                None
                            }
                        },
                        _ if entity.starts_with('#') => {
                            let dec = &entity[1..];
                            if !dec.is_empty() && dec.bytes().all(|b| b.is_ascii_digit()) {
                                dec.parse::<u32>()
                                    .ok()
                                    .filter(|&code| is_xml_char(code))
                                    .and_then(char::from_u32)
                            } else {
                                None
                            }
                        },
                        _ => None,
                    };
                    if let Some(ch) = decoded {
                        out.push(ch);
                        i += rel_semi + 2;
                        continue;
                    }
                }
                out.push('&');
                i += 1;
            },
            _ => {
                let ch = raw[i..].chars().next().unwrap_or_default();
                out.push(ch);
                i += ch.len_utf8();
            },
        }
    }
    Cow::Owned(out)
}

/// Normalizes a prefixed SVG root element (`<prefix:svg xmlns:prefix="http://www.w3.org/2000/svg">`)
/// to an unprefixed `<svg>` root at the NSH `ImageSrc` boundary so `nsh_core::svg::sniff()` accepts it,
/// preserving `xmlns:prefix` for prefixed descendants and propagating any replaced foreign default `xmlns`
/// onto unprefixed descendants so XML namespace bindings remain semantically identical.
pub(crate) fn normalize_svg_root_for_nsh_image(markup: &str) -> Cow<'_, str> {
    if nsh_core::svg::sniff(markup.as_bytes()) {
        return Cow::Borrowed(markup);
    }
    let Some(root) = find_root_svg_tag(markup) else {
        return Cow::Borrowed(markup);
    };
    let Some(prefix) = root.prefix else {
        return Cow::Borrowed(markup);
    };
    let default_ns = find_tag_attr_span(markup, root.name_end, root.tag_end, "xmlns");
    let foreign_default_ns = match default_ns.as_ref() {
        Some(span) if decode_xml_attr_value(&markup[span.val_start..span.val_end]) == SVG_NAMESPACE => None,
        Some(span) => Some((&markup[span.val_start..span.val_end], span.quote)),
        None => Some(("", b'"')),
    };
    let is_self_closing = markup[root.name_end..root.tag_end].trim_end().ends_with('/');

    let mut out = String::with_capacity(markup.len() + 64);
    out.push_str(&markup[..root.tag_start]);
    out.push_str("<svg");
    if let Some(span) = &default_ns {
        out.push_str(&markup[root.name_end..span.val_start]);
        out.push_str(SVG_NAMESPACE);
        out.push_str(&markup[span.val_end..=root.tag_end]);
    } else {
        out.push_str(" xmlns=\"");
        out.push_str(SVG_NAMESPACE);
        out.push('"');
        out.push_str(&markup[root.name_end..=root.tag_end]);
    }

    if is_self_closing {
        out.push_str(&markup[root.tag_end + 1..]);
        return Cow::Owned(out);
    }

    let closing_needle = format!("</{prefix}:svg");
    let Some(close_start) = find_root_closing_tag(markup, root.tag_end + 1, &closing_needle) else {
        return Cow::Borrowed(markup);
    };

    let body = &markup[root.tag_end + 1..close_start];
    if let Some((foreign_ns, quote_byte)) = foreign_default_ns {
        propagate_default_ns_into_body(body, foreign_ns, quote_byte as char, &mut out);
    } else {
        out.push_str(body);
    }
    out.push_str("</svg");
    out.push_str(&markup[close_start + closing_needle.len()..]);
    Cow::Owned(out)
}

fn propagate_default_ns_into_body(body: &str, foreign_ns: &str, quote: char, out: &mut String) {
    let bytes = body.as_bytes();
    let mut stack: Vec<bool> = vec![true];
    let mut cursor = 0usize;
    let mut i = 0usize;

    while i < bytes.len() {
        let Some(rel) = body[i..].find('<') else {
            break;
        };
        let start = i + rel;
        let rest = &body[start..];
        if rest.starts_with("<!--") {
            let Some(end) = rest.find("-->") else {
                break;
            };
            i = start + end + 3;
            continue;
        }
        if rest.starts_with("<?") {
            let Some(end) = rest.find("?>") else {
                break;
            };
            i = start + end + 2;
            continue;
        }
        if rest.starts_with("<![CDATA[") {
            let Some(end) = rest.find("]]>") else {
                break;
            };
            i = start + end + 3;
            continue;
        }
        if rest.starts_with("</") {
            let Some(end) = rest.find('>') else {
                break;
            };
            if stack.len() > 1 {
                stack.pop();
            }
            i = start + end + 1;
            continue;
        }
        if rest.starts_with("<!") {
            let Some(end) = rest.find('>') else {
                break;
            };
            i = start + end + 1;
            continue;
        }

        let name_start = start + 1;
        let mut name_end = name_start;
        while name_end < bytes.len() && !matches!(bytes[name_end], b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>')
        {
            name_end += 1;
        }
        let qname = &body[name_start..name_end];
        let mut j = name_end;
        let mut q: Option<u8> = None;
        let mut tag_end = None;
        while j < bytes.len() {
            let b = bytes[j];
            if let Some(active_q) = q {
                if b == active_q {
                    q = None;
                }
            } else if b == b'"' || b == b'\'' {
                q = Some(b);
            } else if b == b'>' {
                tag_end = Some(j);
                break;
            }
            j += 1;
        }
        let Some(tag_end) = tag_end else {
            break;
        };
        let self_closing = body[name_end..tag_end].trim_end().ends_with('/');
        let inherits_foreign = stack.last().copied().unwrap_or(false);
        let has_own_xmlns = find_tag_attr_span(body, name_end, tag_end, "xmlns").is_some();

        let next_inherits = if inherits_foreign {
            if has_own_xmlns {
                false
            } else if !qname.contains(':') {
                out.push_str(&body[cursor..name_end]);
                out.push_str(" xmlns=");
                out.push(quote);
                out.push_str(foreign_ns);
                out.push(quote);
                cursor = name_end;
                false
            } else {
                true
            }
        } else {
            false
        };
        if !self_closing {
            stack.push(next_inherits);
        }
        i = tag_end + 1;
    }
    out.push_str(&body[cursor..]);
}

struct TagAttrSpan {
    val_start: usize,
    val_end: usize,
    quote: u8,
}

fn find_tag_attr_span(
    markup: &str,
    attrs_start: usize,
    tag_end: usize,
    attr_name: &str,
) -> Option<TagAttrSpan> {
    let bytes = markup.as_bytes();
    let mut i = attrs_start;
    while i < tag_end {
        while i < tag_end && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        }
        if i >= tag_end || bytes[i] == b'/' {
            break;
        }
        let name_start = i;
        while i < tag_end && !matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n' | b'=' | b'/' | b'>') {
            i += 1;
        }
        let name = &markup[name_start..i];
        while i < tag_end && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        }
        if i >= tag_end || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < tag_end && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        }
        if i >= tag_end {
            break;
        }
        let quote = bytes[i];
        if quote != b'"' && quote != b'\'' {
            while i < tag_end && !matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>') {
                i += 1;
            }
            continue;
        }
        let val_start = i + 1;
        let rel_end = markup[val_start..tag_end].find(quote as char)?;
        let val_end = val_start + rel_end;
        if name == attr_name {
            return Some(TagAttrSpan {
                val_start,
                val_end,
                quote,
            });
        }
        i = val_end + 1;
    }
    None
}

fn find_root_closing_tag(markup: &str, after_open: usize, closing_needle: &str) -> Option<usize> {
    let tail = &markup[after_open..];
    let mut search_end = tail.len();
    while let Some(rel) = tail[..search_end].rfind(closing_needle) {
        let after_name = &tail[rel + closing_needle.len()..];
        let trimmed = after_name.trim_start();
        if let Some(after_close) = trimmed.strip_prefix('>')
            && only_xml_misc(after_close)
        {
            return Some(after_open + rel);
        }
        search_end = rel;
    }
    None
}

fn only_xml_misc(mut s: &str) -> bool {
    loop {
        s = s.trim_start();
        if s.is_empty() {
            return true;
        }
        if let Some(rest) = s.strip_prefix("<!--") {
            let Some(end) = rest.find("-->") else {
                return false;
            };
            s = &rest[end + 3..];
        } else if let Some(rest) = s.strip_prefix("<?") {
            let Some(end) = rest.find("?>") else {
                return false;
            };
            s = &rest[end + 2..];
        } else {
            return false;
        }
    }
}

fn set_root_svg_attr(markup: &str, attr_name: &str, value: &str) -> String {
    let Some(root) = find_root_svg_tag(markup) else {
        return markup.to_owned();
    };
    if let Some(span) = find_tag_attr_span(markup, root.name_end, root.tag_end, attr_name) {
        let mut out = String::with_capacity(markup.len() + value.len());
        out.push_str(&markup[..span.val_start]);
        out.push_str(value);
        out.push_str(&markup[span.val_end..]);
        return out;
    }
    let insert_at = root.name_end;
    let mut out = String::with_capacity(markup.len() + attr_name.len() + value.len() + 6);
    out.push_str(&markup[..insert_at]);
    out.push(' ');
    out.push_str(attr_name);
    out.push_str("=\"");
    out.push_str(value);
    out.push('"');
    out.push_str(&markup[insert_at..]);
    out
}

fn parse_svg_view_box(s: &str) -> Option<[f64; 4]> {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut vals = [0.0_f64; 4];
    for (idx, slot) in vals.iter_mut().enumerate() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if idx > 0 && i < bytes.len() && bytes[i] == b',' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b',' {
            i += 1;
        }
        if start == i {
            return None;
        }
        let v: f64 = s[start..i].parse().ok()?;
        if !v.is_finite() {
            return None;
        }
        *slot = v;
    }
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i != bytes.len() || vals[2] <= 0.0 || vals[3] <= 0.0 {
        return None;
    }
    Some(vals)
}

fn has_valid_root_view_box(markup: &str, root: &RootSvgTag<'_>) -> bool {
    let Some(raw) = find_tag_attr_value(markup, root.name_end, root.tag_end, "viewBox") else {
        return false;
    };
    let decoded = decode_xml_attr_value(raw);
    parse_svg_view_box(&decoded).is_some()
}

fn apply_svg_viewport_and_preserve_aspect(markup: &str, width: u32, height: u32, fit: VecAnimFit) -> String {
    let Some(root) = find_root_svg_tag(markup) else {
        return markup.to_owned();
    };
    let par = match fit {
        VecAnimFit::Contain => "xMidYMid meet",
        VecAnimFit::Cover => "xMidYMid slice",
        VecAnimFit::Fill => "none",
    };
    if !has_valid_root_view_box(markup, &root) {
        return set_root_svg_attr(markup, "preserveAspectRatio", par);
    }
    let w_str = width.to_string();
    let h_str = height.to_string();
    let s1 = set_root_svg_attr(markup, "height", &h_str);
    let s2 = set_root_svg_attr(&s1, "width", &w_str);
    set_root_svg_attr(&s2, "preserveAspectRatio", par)
}

/// Renders one frame strictly to straight RGBA8 pixels, returning [`VecAnimError::UnsupportedPayload`]
/// when the asset payload is [`IrPayload::BakedFrames`].
pub fn render_compiled_frame_rgba(
    asset: &CompiledAsset,
    width: u32,
    height: u32,
    time_ms: u32,
    color: Option<Rgb>,
) -> Result<Vec<u8>, VecAnimError> {
    let mut state = VecAnimPlaybackState::for_asset(asset);
    match render_compiled_frame(asset, width, height, time_ms, 0.0, color, &mut state)? {
        RenderedVecFrame::Rgba { pixels, .. } => Ok(pixels),
        RenderedVecFrame::SvgMarkup(_) => Err(VecAnimError::UnsupportedPayload(
            "BakedFrames payload emits SVG markup and cannot be rasterized as raw RGBA without an SVG rasterizer".to_owned(),
        )),
    }
}

/// Reads and compiles/decodes a local animation file or `asset:/` URI via `sys`.
pub fn load_asset_from_src(src: &str, loops: bool, sys: &System) -> Result<CompiledAsset, VecAnimError> {
    let (asset, _) = load_asset_from_src_with_lottie(src, loops, sys)?;
    Ok(asset)
}

pub(crate) fn load_asset_from_src_with_lottie(
    src: &str,
    loops: bool,
    sys: &System,
) -> Result<(CompiledAsset, Option<String>), VecAnimError> {
    let bytes = read_authorized_source_bytes(src, sys)?;
    decode_or_compile_asset_bytes(&bytes, src, loops)
}

pub(crate) fn decode_or_compile_asset_bytes(
    bytes: &[u8],
    src: &str,
    loops: bool,
) -> Result<(CompiledAsset, Option<String>), VecAnimError> {
    if CompiledAsset::is_va01(bytes) {
        return Ok((decode_va_bytes(bytes)?, None));
    }
    let raw_text = std::str::from_utf8(bytes).map_err(|_| {
        VecAnimError::InvalidAsset(format!("source `{src}` is neither VA01 binary nor UTF-8 text"))
    })?;
    let text = raw_text.strip_prefix('\u{feff}').unwrap_or(raw_text);
    let trimmed = text.trim_start();
    if trimmed.starts_with('{') {
        Ok((compile_lottie_asset(text, loops)?, Some(text.to_owned())))
    } else if trimmed.starts_with('<') {
        Ok((compile_svg_asset(text)?, None))
    } else {
        Err(VecAnimError::InvalidAsset(format!("unrecognized animation format in `{src}`")))
    }
}

pub(crate) fn strip_asset_uri_prefix(src: &str) -> Option<&str> {
    let (prefix, rest) = src.split_at_checked(7)?;
    prefix.eq_ignore_ascii_case("asset:/").then_some(rest)
}

fn strip_uri_query_fragment(uri: &str) -> &str {
    let without_frag = uri.split_once('#').map_or(uri, |(head, _)| head);
    without_frag
        .split_once('?')
        .map_or(without_frag, |(head, _)| head)
}

fn map_readable_file_error(src: &str, err: JsError) -> VecAnimError {
    match err.code() {
        Some("ENOENT") => VecAnimError::NotFound(err.message().to_owned()),
        Some("EACCES") => VecAnimError::Io(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            err.message().to_owned(),
        )),
        Some("EISDIR") => {
            VecAnimError::Io(std::io::Error::new(std::io::ErrorKind::IsADirectory, err.message().to_owned()))
        },
        Some("EINVAL") => VecAnimError::InvalidInput(err.message().to_owned()),
        Some(codes::UNAVAILABLE) => VecAnimError::FeatureUnavailable(err.message().to_owned()),
        Some(codes::ACCESS_DENIED) => VecAnimError::AccessDenied {
            resource: src.to_owned(),
            message: err.message().to_owned(),
        },
        _ if matches!(err, JsError::Type(_)) => VecAnimError::InvalidInput(err.message().to_owned()),
        _ => VecAnimError::Io(std::io::Error::other(err.message().to_owned())),
    }
}

fn read_authorized_source_bytes(src: &str, sys: &System) -> Result<Vec<u8>, VecAnimError> {
    if strip_asset_uri_prefix(src).is_some() {
        let asset_path = strip_uri_query_fragment(src);
        let asset_rel = strip_asset_uri_prefix(asset_path).unwrap_or("");
        if !nsh_core::access::is_inside_assets(asset_path) {
            return Err(VecAnimError::AccessDenied {
                resource: src.to_owned(),
                message: format!("asset URI escapes bundled directory: {src}"),
            });
        }
        let rel = asset_rel.trim_start_matches('/');
        if let Some(base) = &sys.asset_base {
            match base {
                AssetBase::Directory(dir) => return read_contained_asset(dir, rel, src),
                AssetBase::Directories(dirs) => {
                    for dir in dirs {
                        match read_contained_asset(dir, rel, src) {
                            Ok(bytes) => return Ok(bytes),
                            Err(VecAnimError::NotFound(_)) => continue,
                            Err(VecAnimError::Io(io)) if io.kind() == std::io::ErrorKind::NotADirectory => {
                                continue;
                            },
                            Err(err) => return Err(err),
                        }
                    }
                    return Err(VecAnimError::NotFound(format!("asset not found: {src}")));
                },
                AssetBase::Http(_) => {
                    return Err(VecAnimError::UnsupportedPayload(format!(
                        "HTTP asset base is not supported synchronously for `{src}`"
                    )));
                },
            }
        }
        return Err(VecAnimError::NotFound(format!("asset base unavailable for `{src}`")));
    }

    let resolved: PathBuf = sys
        .readable_file(src)
        .map_err(|err| map_readable_file_error(src, err))?;
    read_regular_file_nonblocking(&resolved, src)
}

fn read_contained_asset(base_dir: &std::path::Path, rel: &str, src: &str) -> Result<Vec<u8>, VecAnimError> {
    let canon_base = base_dir.canonicalize().map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            VecAnimError::NotFound(format!("asset base unavailable for `{src}`"))
        } else {
            VecAnimError::Io(err)
        }
    })?;
    let mut candidate = canon_base.clone();
    for segment in rel.split('/').filter(|part| !part.is_empty()) {
        candidate.push(segment);
    }
    let canon_candidate = candidate.canonicalize().map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            VecAnimError::NotFound(format!("asset not found: {src}"))
        } else {
            VecAnimError::Io(err)
        }
    })?;
    if !canon_candidate.starts_with(&canon_base) {
        return Err(VecAnimError::AccessDenied {
            resource: src.to_owned(),
            message: format!("asset path escapes base directory: {src}"),
        });
    }
    read_regular_file_contained(&canon_candidate, Some(&canon_base), src)
}

fn read_regular_file_nonblocking(path: &std::path::Path, src: &str) -> Result<Vec<u8>, VecAnimError> {
    read_regular_file_contained(path, None, src)
}

fn read_regular_file_contained(
    path: &std::path::Path,
    canon_base: Option<&std::path::Path>,
    src: &str,
) -> Result<Vec<u8>, VecAnimError> {
    let mut file = open_regular_file(path, src)?;
    let meta = file.metadata()?;
    if meta.is_dir() {
        return Err(VecAnimError::Io(std::io::Error::new(
            std::io::ErrorKind::IsADirectory,
            format!("asset path is a directory: {src}"),
        )));
    }
    if !meta.is_file() {
        return Err(VecAnimError::InvalidInput(format!("asset path is not a regular file: {src}")));
    }
    if let Some(base) = canon_base {
        let recheck = path.canonicalize().map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                VecAnimError::NotFound(format!("asset not found: {src}"))
            } else {
                VecAnimError::Io(err)
            }
        })?;
        if !recheck.starts_with(base) {
            return Err(VecAnimError::AccessDenied {
                resource: src.to_owned(),
                message: format!("asset path escapes base directory: {src}"),
            });
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let recheck_meta = std::fs::metadata(&recheck)?;
            if recheck_meta.dev() != meta.dev() || recheck_meta.ino() != meta.ino() {
                return Err(VecAnimError::AccessDenied {
                    resource: src.to_owned(),
                    message: format!("asset path changed while opening: {src}"),
                });
            }
        }
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(unix)]
fn open_regular_file(path: &std::path::Path, src: &str) -> Result<std::fs::File, VecAnimError> {
    use std::os::unix::fs::OpenOptionsExt;

    if let Some(flag) = UNIX_O_NONBLOCK {
        return Ok(std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(flag)
            .open(path)?);
    }
    let meta = std::fs::metadata(path)?;
    if meta.is_dir() {
        return Err(VecAnimError::Io(std::io::Error::new(
            std::io::ErrorKind::IsADirectory,
            format!("asset path is a directory: {src}"),
        )));
    }
    if !meta.is_file() {
        return Err(VecAnimError::InvalidInput(format!("asset path is not a regular file: {src}")));
    }
    Ok(std::fs::File::open(path)?)
}

#[cfg(not(unix))]
fn open_regular_file(path: &std::path::Path, src: &str) -> Result<std::fs::File, VecAnimError> {
    let meta = std::fs::metadata(path)?;
    if meta.is_dir() {
        return Err(VecAnimError::Io(std::io::Error::new(
            std::io::ErrorKind::IsADirectory,
            format!("asset path is a directory: {src}"),
        )));
    }
    if !meta.is_file() {
        return Err(VecAnimError::InvalidInput(format!("asset path is not a regular file: {src}")));
    }
    Ok(std::fs::File::open(path)?)
}
