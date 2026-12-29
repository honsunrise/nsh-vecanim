//! Integration and Headless E2E tests for `nsh-vecanim`.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime};

use nsh_core::access::{Access, Capabilities, TrustedPaths};
use nsh_core::element::{
    Component, ComponentBuilder, EngineContext, Interactive, JsError, NoEvent, ParentElement, Quotas, Root,
    Scope, Styled, System, codes, component_ref, declarations, px, signal, size, text, view,
};
use nsh_core::{ApproxTextEngine, Core, MountItem};
use nsh_engine::{Assets, Clock, EngineConfig};
use nsh_testing::DirectoryAssets;
use nsh_vecanim::{
    RenderedVecFrame, VecAnim, VecAnimApi, VecAnimCompiler, VecAnimError, VecAnimEvent, VecAnimFit,
    VecAnimPlaybackState, compile_lottie_asset, compile_svg_asset, decode_va_bytes, inspect_compiled_asset,
    load_asset_from_src, registry, render_compiled_frame, render_compiled_frame_fitted,
    render_compiled_frame_rgba, vec_anim,
};
use vecanim_ir::{
    AnimationSpec, AssetFlags, CompiledAsset, IDENTITY_TRANSFORM, IrAnimHeader, IrChannel, IrColor,
    IrDirection, IrGeom, IrKeyframe, IrLineCap, IrLineJoin, IrNode, IrPaint, IrPayload, IrScene, IrSegEasing,
    IrShape, IrTrack, IrTrackTiming, IrTrackValue, PlaybackMode, RestAnchor,
};

#[cfg(feature = "compiler")]
const ANIMATED_LOTTIE_JSON: &str = r##"{
  "v": "5.7.4",
  "fr": 60,
  "ip": 0,
  "op": 60,
  "w": 100,
  "h": 100,
  "nm": "sliding-box",
  "ddd": 0,
  "assets": [],
  "layers": [
    {
      "ddd": 0,
      "ind": 1,
      "ty": 4,
      "nm": "Box",
      "sr": 1,
      "ks": {
        "o": { "a": 0, "k": 100 },
        "r": { "a": 0, "k": 0 },
        "p": {
          "a": 1,
          "k": [
            { "t": 0, "s": [20, 50, 0], "e": [80, 50, 0], "i": { "x": 0.5, "y": 0.5 }, "o": { "x": 0.5, "y": 0.5 } },
            { "t": 60 }
          ]
        },
        "a": { "a": 0, "k": [0, 0, 0] },
        "s": { "a": 0, "k": [100, 100, 100] }
      },
      "shapes": [
        {
          "ty": "gr",
          "it": [
            { "ty": "rc", "d": 1, "s": { "a": 0, "k": [24, 24] }, "p": { "a": 0, "k": [0, 0] }, "r": { "a": 0, "k": 0 } },
            { "ty": "fl", "c": { "a": 0, "k": [1, 0, 0, 1] }, "o": { "a": 0, "k": 100 } },
            { "ty": "tr", "p": { "a": 0, "k": [0, 0] }, "a": { "a": 0, "k": [0, 0] }, "s": { "a": 0, "k": [100, 100] }, "r": { "a": 0, "k": 0 }, "o": { "a": 0, "k": 100 } }
          ]
        }
      ],
      "ip": 0,
      "op": 60,
      "st": 0
    }
  ]
}"##;

const ANIMATED_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="100" height="100">
  <rect x="10" y="10" width="30" height="30" fill="#16a34a">
    <animate attributeName="x" from="10" to="60" dur="1s" repeatCount="indefinite" />
  </rect>
</svg>"##;

fn make_sliding_va_bytes(duration_ms: u32, rgba: [u8; 4], loops: bool) -> Vec<u8> {
    let mut flags = AssetFlags::default();
    flags.insert(AssetFlags::ANIMATED);
    if loops {
        flags.insert(AssetFlags::LOOPS);
    }
    let dur_f = duration_ms as f32;
    let mode = if loops {
        PlaybackMode::Loop { duration_ms: dur_f }
    } else {
        PlaybackMode::OneShot {
            duration_ms: dur_f,
            reset_on_end: false,
        }
    };
    let shape = IrShape {
        geom: IrGeom::Rect {
            x: 10.0,
            y: 38.0,
            w: 24.0,
            h: 24.0,
            rx: 0.0,
            ry: 0.0,
        },
        fill: IrPaint::Solid(IrColor::rgba(rgba[0], rgba[1], rgba[2], rgba[3])),
        fill_opacity: 1.0,
        fill_rule_evenodd: false,
        stroke: IrPaint::None,
        stroke_opacity: 1.0,
        stroke_width: 0.0,
        stroke_linecap: IrLineCap::Butt,
        stroke_linejoin: IrLineJoin::Miter,
        stroke_miterlimit: 4.0,
        stroke_dasharray: Vec::new(),
        stroke_dashoffset: 0.0,
        paint_order_stroke_first: false,
        transform: IDENTITY_TRANSFORM,
        opacity: 1.0,
        visible: true,
        clip_id: None,
        mask_id: None,
    };
    let track = IrTrack {
        target_node: 0,
        channel: IrChannel::RectX,
        timing: IrTrackTiming {
            begin_ms: 0,
            dur_ms: duration_ms,
            cycle_period_ms: if loops { Some(duration_ms) } else { None },
            active_dur_ms: if loops { None } else { Some(duration_ms) },
            fill_forwards: !loops,
            fill_backwards: true,
            open_start_closed_end: false,
            direction: IrDirection::Normal,
        },
        keyframes: vec![
            IrKeyframe {
                time_ms: 0,
                easing: IrSegEasing::Linear,
                value: IrTrackValue::Scalar(10.0),
            },
            IrKeyframe {
                time_ms: duration_ms,
                easing: IrSegEasing::Linear,
                value: IrTrackValue::Scalar(66.0),
            },
        ],
    };
    let asset = CompiledAsset {
        flags,
        view_box: [0.0, 0.0, 100.0, 100.0],
        width: Some(100.0),
        height: Some(100.0),
        anim: Some(IrAnimHeader {
            spec: AnimationSpec::new(mode, 60),
            loop_steady_offset_ms: 0,
            rest_anchor: RestAnchor::Start,
            bleed_fraction: 0.0,
        }),
        payload: IrPayload::Vector(IrScene {
            gradients: Vec::new(),
            clip_paths: Vec::new(),
            masks: Vec::new(),
            nodes: vec![IrNode::Shape(shape)],
            root_children: 0..1,
            static_pose_time_ms: Some(0),
            static_overrides: Vec::new(),
            tracks: vec![track],
        }),
    };
    asset.encode()
}

type CapturedFrame = Arc<Mutex<Option<(u32, u32, Vec<u8>)>>>;

fn capture_latest_rgba(app: &mut nsh_testing::Headless) -> CapturedFrame {
    let latest: CapturedFrame = Arc::new(Mutex::new(None));
    let sink = Arc::clone(&latest);
    app.observe(move |_, batch| {
        for item in &batch.items {
            if let MountItem::Image {
                source: Some(source), ..
            } = item
                && let Some(data) = &source.data
                && let Some((w, h, pixels)) = data.rgba()
            {
                *sink.lock().unwrap() = Some((w, h, pixels.to_vec()));
            }
        }
    });
    latest
}

#[cfg(feature = "compiler")]
#[test]
fn lottie_compile_inspect_and_rasterize_keyframes() {
    let asset = compile_lottie_asset(ANIMATED_LOTTIE_JSON, true).expect("compile Lottie JSON");
    let va_bytes = asset.encode();
    assert!(CompiledAsset::is_va01(&va_bytes));

    let decoded = decode_va_bytes(&va_bytes).expect("decode VA01");
    let info = inspect_compiled_asset(&decoded);
    assert_eq!(info.width, 100.0);
    assert_eq!(info.height, 100.0);
    assert_eq!(info.duration_ms, 1000);
    assert_eq!(info.fps, Some(60.0));
    assert!(info.loops);
    assert_eq!(info.payload_kind, "vector");
    assert!(info.node_count > 0);
    assert!(info.track_count > 0);

    // Non-looping OneShot uses endpoint sampling over (frame_count - 1) intervals.
    let one_shot = compile_lottie_asset(ANIMATED_LOTTIE_JSON, false).expect("compile one-shot Lottie");
    let one_shot_decoded = decode_va_bytes(&one_shot.encode()).expect("decode one-shot VA01");
    let one_shot_info = inspect_compiled_asset(&one_shot_decoded);
    assert_eq!(one_shot_info.duration_ms, 1000);
    assert!(!one_shot_info.loops);
    assert_eq!(one_shot_info.fps, Some(59.0));

    let frame0 = render_compiled_frame_rgba(&decoded, 100, 100, 0, None).expect("render t=0");
    let frame500 = render_compiled_frame_rgba(&decoded, 100, 100, 500, None).expect("render t=500");
    assert_eq!(frame0.len(), 100 * 100 * 4);
    assert_eq!(frame500.len(), 100 * 100 * 4);
    assert_ne!(frame0, frame500, "keyframes at t=0ms and t=500ms must differ");

    // At t=0ms, red box is centered around x=20, y=50.
    let idx_t0 = (50 * 100 + 20) * 4;
    assert_eq!(&frame0[idx_t0..idx_t0 + 4], &[255, 0, 0, 255]);
    // At t=500ms, red box has moved toward x=50, y=50.
    let idx_t500 = (50 * 100 + 50) * 4;
    assert_eq!(&frame500[idx_t500..idx_t500 + 4], &[255, 0, 0, 255]);
}

#[cfg(feature = "compiler")]
#[test]
fn svg_smil_compile_and_rasterize() {
    let asset = compile_svg_asset(ANIMATED_SVG).expect("compile animated SVG");
    let info = inspect_compiled_asset(&asset);
    assert_eq!(info.payload_kind, "vector");
    assert_eq!(info.duration_ms, 1000);

    let rgba0 = render_compiled_frame_rgba(&asset, 100, 100, 0, None).expect("render SVG t=0");
    let rgba500 = render_compiled_frame_rgba(&asset, 100, 100, 500, None).expect("render SVG t=500");
    assert_ne!(rgba0, rgba500);

    // At t=0ms, pixel (20, 20) is inside the green rect (#16a34a = [22, 163, 74, 255]).
    let idx = (20 * 100 + 20) * 4;
    assert_eq!(&rgba0[idx..idx + 4], &[22, 163, 74, 255]);
}

#[cfg(feature = "compiler")]
#[test]
fn rigged_vector_puppet_payload() {
    let rig_json = r##"{
      "nodes": [
        { "name": "dot", "layer": "dot" }
      ],
      "params": [
        {
          "name": "shiftX",
          "is_2d": false,
          "min": [0.0, 0.0],
          "max": [40.0, 0.0],
          "default": [0.0, 0.0],
          "axis_x": [0.0, 40.0],
          "bindings": [
            { "node": "dot", "target": "transform.t.x", "scalars": [0.0, 40.0] }
          ]
        }
      ]
    }"##;
    let dot_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="100" height="100"><rect x="15" y="40" width="20" height="20" fill="#2563eb"/></svg>"##;
    let rigged = vecanim_compiler::compile_vector_rig(
        &[("dot", dot_svg)],
        [0.0, 0.0, 100.0, 100.0],
        rig_json,
        vecanim_compiler::rig::RigCompileOptions::default(),
    )
    .expect("compile vector rig");

    let info = inspect_compiled_asset(&rigged);
    assert_eq!(info.payload_kind, "rigged");
    assert_eq!(info.track_count, 1);

    let mut state = VecAnimPlaybackState::for_asset(&rigged);
    let RenderedVecFrame::Rgba { pixels: px_a, .. } =
        render_compiled_frame(&rigged, 100, 100, 0, 0.0, None, &mut state).expect("render rig a")
    else {
        panic!("expected RGBA for rigged puppet");
    };
    if let (IrPayload::Rigged(rig), Some(rt)) = (&rigged.payload, state.rig_runtime.as_mut()) {
        assert!(rt.set_param_by_name(rig, "shiftX", 40.0, 0.0));
    }
    let RenderedVecFrame::Rgba { pixels: px_b, .. } =
        render_compiled_frame(&rigged, 100, 100, 0, 0.0, None, &mut state).expect("render rig b")
    else {
        panic!("expected RGBA for rigged puppet");
    };
    assert_ne!(px_a, px_b, "rig parameter change must move rendered puppet");
}

#[test]
fn baked_frames_payload_emits_svg() {
    // BakedFrames emits explicit SVG markup rather than silent blank RGBA pixels.
    let baked = CompiledAsset {
        flags: AssetFlags::default(),
        view_box: [0.0, 0.0, 24.0, 24.0],
        width: Some(24.0),
        height: Some(24.0),
        anim: None,
        payload: IrPayload::BakedFrames {
            static_svg: r##"<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="8" fill="#000"/></svg>"##
                .to_owned(),
            anim_frames: Vec::new(),
        },
    };
    let mut baked_state = VecAnimPlaybackState::for_asset(&baked);
    let baked_out =
        render_compiled_frame(&baked, 24, 24, 0, 0.0, None, &mut baked_state).expect("BakedFrames emits SVG");
    assert!(matches!(baked_out, RenderedVecFrame::SvgMarkup(svg) if svg.contains("<svg")));
    assert!(matches!(
        render_compiled_frame_rgba(&baked, 24, 24, 0, None),
        Err(VecAnimError::UnsupportedPayload(_))
    ));
}

#[test]
fn corrupt_inputs_and_filesystem_capability_enforcement() {
    assert!(matches!(decode_va_bytes(b"NOPE123"), Err(VecAnimError::InvalidAsset(_))));
    #[cfg(feature = "compiler")]
    assert!(matches!(
        compile_lottie_asset("{not valid json", true),
        Err(VecAnimError::Compile(_))
    ));
    #[cfg(not(feature = "compiler"))]
    assert!(matches!(
        compile_lottie_asset("{not valid json", true),
        Err(VecAnimError::FeatureUnavailable(_))
    ));
    let _ = compile_svg_asset;

    #[cfg(feature = "compiler")]
    {
        let temp = tempfile::tempdir().expect("tempdir");
        let anim_path = temp.path().join("sample.json");
        std::fs::write(&anim_path, ANIMATED_LOTTIE_JSON).expect("write lottie file");
        let path_str = anim_path.to_str().expect("utf-8 path").to_owned();

        let denied_caps = Capabilities::default();
        let denied_sys = System::new(
            Arc::new(Access {
                declared: denied_caps,
                granted: None,
            }),
            None,
            TrustedPaths::default(),
            Quotas::default(),
        );
        assert!(matches!(
            load_asset_from_src(&path_str, true, &denied_sys),
            Err(VecAnimError::AccessDenied { .. })
        ));

        let mut allowed_caps = Capabilities::default();
        allowed_caps
            .fs
            .read
            .push(temp.path().to_str().unwrap().to_owned());
        let allowed_sys = System::new(
            Arc::new(Access {
                declared: allowed_caps,
                granted: None,
            }),
            None,
            TrustedPaths::default(),
            Quotas::default(),
        );
        let loaded = load_asset_from_src(&path_str, true, &allowed_sys).expect("authorized read");
        assert_eq!(inspect_compiled_asset(&loaded).duration_ms, 1000);
    }
}

#[test]
fn typescript_declarations_include_lottie_parity_surface() {
    let ts = declarations(&registry(), &[]);
    assert!(ts.contains("VecAnimProps"), "missing VecAnimProps:\n{ts}");
    assert!(ts.contains("loop?: boolean"), "missing renamed loop prop:\n{ts}");
    assert!(ts.contains("autoplay?: boolean"), "missing autoplay prop:\n{ts}");
    assert!(ts.contains("direction?: number"), "missing direction prop:\n{ts}");
    assert!(ts.contains("goToAndPlay"), "missing goToAndPlay:\n{ts}");
    assert!(ts.contains("goToAndStop"), "missing goToAndStop:\n{ts}");
    assert!(ts.contains("VecAnimCompiler"), "missing VecAnimCompiler:\n{ts}");
}

#[cfg(feature = "compiler")]
struct TestVecAnimApp;

#[cfg(feature = "compiler")]
impl Component for TestVecAnimApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let anim_ref = component_ref::<VecAnim>();
        let ready_status = signal("boot".to_owned());
        let frame_status = signal("no-frame".to_owned());
        let action_status = signal("playing".to_owned());

        view()
            .size_full()
            .flex_col()
            .child(text(move || ready_status.get()))
            .child(text(move || frame_status.get()))
            .child(text(move || action_status.get()))
            .child(
                view()
                    .px_3()
                    .py_2()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.go_to_and_stop(500.0);
                            action_status.set("paused@500".to_owned());
                        }
                    })
                    .child(text("GoTo500")),
            )
            .child(
                vec_anim()
                    .component_ref(&anim_ref)
                    .lottie_json(Some(ANIMATED_LOTTIE_JSON.to_owned()))
                    .render_width(Some(100))
                    .render_height(Some(100))
                    .w(nsh_core::element::px(100.0))
                    .h(nsh_core::element::px(100.0))
                    .on_ready(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Ready { info } = ev {
                            ready_status.set(format!("ready={}", info.duration_ms));
                        }
                    })
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { .. } = ev {
                            frame_status.set("frame-fired".to_owned());
                        }
                    }),
            )
    }
}

#[cfg(feature = "compiler")]
#[test]
fn headless_vecanim_e2e_ready_frame_and_go_to_stop() {
    let mut app =
        nsh_testing::Headless::start(EngineConfig::new(nsh_testing::windowed_root::<TestVecAnimApp>()))
            .expect("start headless vecanim app");

    app.wait_for("ready=1000").expect("Ready event fired");
    app.wait(Duration::from_millis(80))
        .expect("advance animation frames");
    app.wait_for("frame-fired").expect("Frame event fired");
    app.press("GoTo500").expect("press GoTo500 button");
    app.wait_for("paused@500")
        .expect("goToAndStop updated playback state");
}

#[test]
fn asset_uri_path_traversal_is_rejected() {
    let dir = tempfile::tempdir().expect("tempdir");
    let assets_dir = dir.path().join("assets");
    std::fs::create_dir_all(&assets_dir).expect("create assets dir");

    let secret_path = dir.path().join("secret.svg");
    std::fs::write(&secret_path, ANIMATED_SVG).expect("write secret svg");

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&secret_path, assets_dir.join("escape.svg"))
            .expect("create escape symlink");
    }

    let sys = System::new(Arc::new(Access::all()), None, TrustedPaths::default(), Quotas::default())
        .with_asset_base(Some(nsh_core::image::AssetBase::Directory(assets_dir)));

    for bad_src in [
        "asset:/../secret.svg",
        "asset:/%2e%2e/secret.svg",
        "asset:/..\\secret.svg",
    ] {
        let err =
            load_asset_from_src(bad_src, false, &sys).expect_err("path traversal asset URI must be denied");
        assert!(
            matches!(err, VecAnimError::AccessDenied { .. }),
            "expected AccessDenied for {bad_src}, got {err:?}"
        );
    }

    #[cfg(unix)]
    {
        let err = load_asset_from_src("asset:/escape.svg", false, &sys)
            .expect_err("symlink escape outside asset directory must be denied");
        assert!(
            matches!(err, VecAnimError::AccessDenied { .. }),
            "expected AccessDenied for symlink escape, got {err:?}"
        );
    }
}

#[cfg(feature = "compiler")]
#[test]
fn fit_mode_contain_cover_and_fill_produce_distinct_outputs() {
    let circle_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="100" height="100"><circle cx="50" cy="50" r="45" fill="#16a34a"/></svg>"##;
    let asset = compile_svg_asset(circle_svg).expect("compile square circle SVG");

    let mut s1 = VecAnimPlaybackState::for_asset(&asset);
    let RenderedVecFrame::Rgba {
        pixels: px_contain, ..
    } = render_compiled_frame_fitted(&asset, 200, 100, 0, 0.0, None, VecAnimFit::Contain, &mut s1)
        .expect("render contain")
    else {
        panic!("expected RGBA");
    };

    let mut s2 = VecAnimPlaybackState::for_asset(&asset);
    let RenderedVecFrame::Rgba { pixels: px_cover, .. } =
        render_compiled_frame_fitted(&asset, 200, 100, 0, 0.0, None, VecAnimFit::Cover, &mut s2)
            .expect("render cover")
    else {
        panic!("expected RGBA");
    };

    let mut s3 = VecAnimPlaybackState::for_asset(&asset);
    let RenderedVecFrame::Rgba { pixels: px_fill, .. } =
        render_compiled_frame_fitted(&asset, 200, 100, 0, 0.0, None, VecAnimFit::Fill, &mut s3)
            .expect("render fill")
    else {
        panic!("expected RGBA");
    };

    assert_ne!(px_contain, px_cover, "Contain and Cover outputs must differ");
    assert_ne!(px_contain, px_fill, "Contain and Fill outputs must differ");
    assert_ne!(px_cover, px_fill, "Cover and Fill outputs must differ");

    // In Contain (200x100 for 100x100), circle fits inside x=50..150, so (25, 50) is empty.
    assert_eq!(px_contain[(50 * 200 + 25) * 4 + 3], 0);
    // In Cover and Fill, (25, 50) is filled green.
    assert_eq!(px_cover[(50 * 200 + 25) * 4 + 1], 163);
    assert_eq!(px_fill[(50 * 200 + 25) * 4 + 1], 163);
    // In Cover, top-center (100, 0) is inside the enlarged radius-90 circle, whereas Fill stays ry=45.
    assert_eq!(px_cover[100 * 4 + 1], 163);
    assert_eq!(px_fill[100 * 4 + 3], 0);
}

#[cfg(feature = "compiler")]
struct ReverseVecAnimApp;

#[cfg(feature = "compiler")]
impl Component for ReverseVecAnimApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let frames_count = signal(0u32);
        let max_time_seen = signal(0u32);
        let completed = signal(false);

        view()
            .size_full()
            .flex_col()
            .child(text(move || {
                if !completed.get() && frames_count.get() >= 1 && max_time_seen.get() > 500 {
                    "rev-playing-high".to_owned()
                } else {
                    format!(
                        "rev_frames={},max_t={},done={}",
                        frames_count.get(),
                        max_time_seen.get(),
                        completed.get()
                    )
                }
            }))
            .child(
                vec_anim()
                    .lottie_json(Some(ANIMATED_LOTTIE_JSON.to_owned()))
                    .loop_playback(false)
                    .direction(-1)
                    .render_width(Some(100))
                    .render_height(Some(100))
                    .w(nsh_core::element::px(100.0))
                    .h(nsh_core::element::px(100.0))
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev {
                            frames_count.update(|c| *c = c.saturating_add(1));
                            max_time_seen.update(|m| *m = (*m).max(*time_ms));
                        }
                    })
                    .on_complete(move || {
                        completed.set(true);
                    }),
            )
    }
}

#[cfg(feature = "compiler")]
#[test]
fn headless_reverse_non_looping_direction_plays_from_end_to_zero() {
    let mut app =
        nsh_testing::Headless::start(EngineConfig::new(nsh_testing::windowed_root::<ReverseVecAnimApp>()))
            .expect("start headless reverse vecanim app");

    app.wait(Duration::from_millis(80))
        .expect("advance reverse playback frames");
    app.wait_for("rev-playing-high")
        .expect("reverse non-looping playback must start near duration_ms without immediate completion");
}

// ============================================================================
// Regression tests for Round 1 findings (all 13 items, zero mocks)
// ============================================================================

// Finding #1: Component loads `asset:/` bundled resources via host `Assets` with no fs.read capability.
struct AssetUriVecAnimApp;

impl Component for AssetUriVecAnimApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let ready = signal("waiting".to_owned());
        let frame_seen = signal(false);
        let err_count = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || {
                format!("ready={},frame={},err={}", ready.get(), frame_seen.get(), err_count.get())
            }))
            .child(
                vec_anim()
                    .src(Some("asset:/animations/loading.va".to_owned()))
                    .render_width(Some(64))
                    .render_height(Some(64))
                    .w(nsh_core::element::px(64.0))
                    .h(nsh_core::element::px(64.0))
                    .on_ready(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Ready { info } = ev {
                            ready.set(info.duration_ms.to_string());
                        }
                    })
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev
                            && *time_ms > 0
                        {
                            frame_seen.set(true);
                        }
                    })
                    .on_error(move |_: &VecAnimEvent| {
                        err_count.update(|c| *c = c.saturating_add(1));
                    }),
            )
    }
}

#[test]
fn headless_component_loads_bundled_asset_uri_without_fs_permissions() {
    let dir = tempfile::tempdir().expect("tempdir");
    let anim_dir = dir.path().join("animations");
    std::fs::create_dir_all(&anim_dir).expect("create animations dir");
    std::fs::write(anim_dir.join("loading.va"), make_sliding_va_bytes(800, [255, 0, 0, 255], true))
        .expect("write va asset");

    let mut cfg = EngineConfig::new(nsh_testing::windowed_root::<AssetUriVecAnimApp>());
    cfg.assets = Some(Arc::new(DirectoryAssets::new(dir.path().to_path_buf(), Vec::new())));
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH);

    let mut app = nsh_testing::Headless::start(cfg).expect("start headless asset:/ app");
    app.wait_for("ready=800,frame=true,err=0")
        .expect("asset:/ VA01 must emit Ready and Frame without Error");
}

// Finding #2 & #3: Manual engine clock drives playback; speed=0 never completes; speed=0.001 accumulates.
struct SpeedClockVecAnimApp;

impl Component for SpeedClockVecAnimApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let anim_ref = component_ref::<VecAnim>();
        let speed_prop = signal(0.0f32);
        let loop_prop = signal(false);
        let last_time = signal(0u32);
        let completes = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("t={},done={}", last_time.get(), completes.get())))
            .child(
                view()
                    .on_press(move || {
                        speed_prop.set(1.0);
                    })
                    .child(text("SpeedNormal")),
            )
            .child(
                view()
                    .on_press(move || {
                        loop_prop.set(true);
                        speed_prop.set(0.001);
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.go_to_and_play(0.0);
                        }
                    })
                    .child(text("SpeedTiny")),
            )
            .child(
                vec_anim()
                    .component_ref(&anim_ref)
                    .va_bytes(Some(make_sliding_va_bytes(1000, [255, 0, 0, 255], false)))
                    .loop_playback(move || loop_prop.get())
                    .speed(move || speed_prop.get())
                    .render_width(Some(64))
                    .render_height(Some(64))
                    .w(nsh_core::element::px(64.0))
                    .h(nsh_core::element::px(64.0))
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev {
                            last_time.set(*time_ms);
                        }
                    })
                    .on_complete(move || {
                        completes.update(|c| *c = c.saturating_add(1));
                    }),
            )
    }
}

#[test]
fn headless_manual_clock_zero_speed_and_low_speed_accumulation() {
    let mut cfg = EngineConfig::new(nsh_testing::windowed_root::<SpeedClockVecAnimApp>());
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let mut app = nsh_testing::Headless::start(cfg).expect("start speed/clock app");

    // At speed=0.0, advancing 500ms of manual engine time must neither advance nor complete.
    app.wait(Duration::from_millis(500)).expect("wait at speed 0");
    app.wait_for("t=0,done=0")
        .expect("speed=0 must not trigger Complete or advance timestamp");

    // Restoring speed=1.0 resumes playback automatically and completes after 1000ms.
    app.press("SpeedNormal").expect("press SpeedNormal");
    app.wait(Duration::from_millis(1200))
        .expect("wait for normal playback completion");
    app.wait_for("t=1000,done=1")
        .expect("restoring speed=1.0 must complete non-looping animation");

    // At speed=0.001, advancing 2500ms of engine time accumulates ~2.5ms -> t >= 2.
    app.press("SpeedTiny").expect("press SpeedTiny");
    app.wait(Duration::from_millis(2500))
        .expect("wait at speed 0.001");
    app.wait_until("low speed accumulated >= 2ms", Duration::from_secs(1), |screen| {
        screen.texts().iter().any(|s| {
            s.strip_prefix("t=")
                .and_then(|rest| rest.split(',').next())
                .and_then(|num| num.parse::<u32>().ok())
                .is_some_and(|t| t >= 2)
        })
    })
    .expect("speed=0.001 must accumulate fractional ms and advance timestamp");
}

// Finding #4: Controlled `progress=0.5` survives lazy load, same-duration swap, and different-duration swap.
#[cfg(feature = "compiler")]
fn sliding_lottie_with_color_and_frames(rgb: [f32; 3], frames: u32) -> String {
    format!(
        r##"{{
  "v": "5.7.4",
  "fr": 60,
  "ip": 0,
  "op": {frames},
  "w": 100,
  "h": 100,
  "nm": "sliding-box",
  "ddd": 0,
  "assets": [],
  "layers": [
    {{
      "ddd": 0,
      "ind": 1,
      "ty": 4,
      "nm": "Box",
      "sr": 1,
      "ks": {{
        "o": {{ "a": 0, "k": 100 }},
        "r": {{ "a": 0, "k": 0 }},
        "p": {{
          "a": 1,
          "k": [
            {{ "t": 0, "s": [20, 50, 0], "e": [80, 50, 0], "i": {{ "x": 0.5, "y": 0.5 }}, "o": {{ "x": 0.5, "y": 0.5 }} }},
            {{ "t": {frames} }}
          ]
        }},
        "a": {{ "a": 0, "k": [0, 0, 0] }},
        "s": {{ "a": 0, "k": [100, 100, 100] }}
      }},
      "shapes": [
        {{
          "ty": "gr",
          "it": [
            {{ "ty": "rc", "d": 1, "s": {{ "a": 0, "k": [24, 24] }}, "p": {{ "a": 0, "k": [0, 0] }}, "r": {{ "a": 0, "k": 0 }} }},
            {{ "ty": "fl", "c": {{ "a": 0, "k": [{r}, {g}, {b}, 1] }}, "o": {{ "a": 0, "k": 100 }} }},
            {{ "ty": "tr", "p": {{ "a": 0, "k": [0, 0] }}, "a": {{ "a": 0, "k": [0, 0] }}, "s": {{ "a": 0, "k": [100, 100] }}, "r": {{ "a": 0, "k": 0 }}, "o": {{ "a": 0, "k": 100 }} }}
          ]
        }}
      ],
      "ip": 0,
      "op": {frames},
      "st": 0
    }}
  ]
}}"##,
        r = rgb[0],
        g = rgb[1],
        b = rgb[2],
    )
}

#[cfg(feature = "compiler")]
struct ProgressSwapVecAnimApp;

#[cfg(feature = "compiler")]
impl Component for ProgressSwapVecAnimApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let source = signal(None::<String>);
        let stage = signal("empty".to_owned());

        view()
            .size_full()
            .flex_col()
            .child(text(move || stage.get()))
            .child(
                view()
                    .on_press(move || {
                        source.set(Some(sliding_lottie_with_color_and_frames([1.0, 0.0, 0.0], 60)));
                    })
                    .child(text("LoadRed1s")),
            )
            .child(
                view()
                    .on_press(move || {
                        source.set(Some(sliding_lottie_with_color_and_frames([0.0, 1.0, 0.0], 60)));
                    })
                    .child(text("LoadGreen1s")),
            )
            .child(
                view()
                    .on_press(move || {
                        source.set(Some(sliding_lottie_with_color_and_frames([0.0, 0.0, 1.0], 120)));
                    })
                    .child(text("LoadBlue2s")),
            )
            .child(
                vec_anim()
                    .lottie_json(move || source.get())
                    .progress(Some(0.5))
                    .render_width(Some(100))
                    .render_height(Some(100))
                    .w(nsh_core::element::px(100.0))
                    .h(nsh_core::element::px(100.0))
                    .on_ready(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Ready { info } = ev {
                            stage.set(format!("ready-{}", info.duration_ms));
                        }
                    }),
            )
    }
}

#[cfg(feature = "compiler")]
#[test]
fn headless_controlled_progress_preserved_across_source_changes() {
    let mut cfg = EngineConfig::new(nsh_testing::windowed_root::<ProgressSwapVecAnimApp>());
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let mut app = nsh_testing::Headless::start(cfg).expect("start progress swap app");
    let latest_rgba = capture_latest_rgba(&mut app);

    let assert_midpoint_color = |expected: [u8; 4], label: &str| {
        let guard = latest_rgba.lock().unwrap();
        let (w, h, ref pixels) = *guard.as_ref().expect("rendered RGBA frame must be captured");
        assert_eq!((w, h), (100, 100), "{label}: expected 100x100 frame");
        let mid_idx = (50 * 100 + 50) * 4;
        let start_idx = (50 * 100 + 20) * 4;
        assert_eq!(
            &pixels[mid_idx..mid_idx + 4],
            &expected,
            "{label}: center (50,50) must show midpoint box"
        );
        assert_eq!(
            pixels[start_idx + 3],
            0,
            "{label}: start (20,50) must be transparent at progress=0.5"
        );
    };

    // 1. Lazy load red 1000ms animation while progress stays 0.5.
    app.wait_for("empty").expect("initial mount");
    app.press("LoadRed1s").expect("press LoadRed1s");
    app.wait_for("ready-1000").expect("red ready");
    assert_midpoint_color([255, 0, 0, 255], "lazy load red 1s");

    // 2. Replace with same-duration green 1000ms animation.
    app.press("LoadGreen1s").expect("press LoadGreen1s");
    app.wait(Duration::from_millis(50)).expect("settle green");
    assert_midpoint_color([0, 255, 0, 255], "same-duration swap green 1s");

    // 3. Replace with different-duration blue 2000ms animation.
    app.press("LoadBlue2s").expect("press LoadBlue2s");
    app.wait_for("ready-2000").expect("blue ready");
    assert_midpoint_color([0, 0, 255, 255], "different-duration swap blue 2s");
}

// Finding #5: Switching source after non-looping completion autoplays B (and stays paused when autoplay=false).
struct ChainCompleteAutoplayApp;

impl Component for ChainCompleteAutoplayApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let bytes = signal(Some(make_sliding_va_bytes(200, [255, 0, 0, 255], false)));
        let ready_durs = signal(Vec::<u32>::new());
        let b_max_t = signal(0u32);
        let completes = signal(0u32);
        let on_b = signal(false);

        view()
            .size_full()
            .flex_col()
            .child(text(move || {
                format!("ready={:?},b_max={},done={}", ready_durs.get(), b_max_t.get(), completes.get())
            }))
            .child(
                vec_anim()
                    .va_bytes(move || bytes.get())
                    .loop_playback(false)
                    .autoplay(true)
                    .playing(true)
                    .render_width(Some(64))
                    .render_height(Some(64))
                    .w(nsh_core::element::px(64.0))
                    .h(nsh_core::element::px(64.0))
                    .on_ready(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Ready { info } = ev {
                            ready_durs.update(|v| v.push(info.duration_ms));
                        }
                    })
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev
                            && on_b.get_untracked()
                        {
                            b_max_t.update(|m| *m = (*m).max(*time_ms));
                        }
                    })
                    .on_complete(move || {
                        completes.update(|c| *c = c.saturating_add(1));
                        if !on_b.get_untracked() {
                            on_b.set(true);
                            bytes.set(Some(make_sliding_va_bytes(300, [0, 255, 0, 255], false)));
                        }
                    }),
            )
    }
}

struct ChainCompleteNoAutoplayApp;

impl Component for ChainCompleteNoAutoplayApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let anim_ref = component_ref::<VecAnim>();
        let bytes = signal(Some(make_sliding_va_bytes(200, [255, 0, 0, 255], false)));
        let ready_count = signal(0u32);
        let b_frames = signal(0u32);
        let completes = signal(0u32);
        let on_b = signal(false);

        view()
            .size_full()
            .flex_col()
            .child(text(move || {
                format!(
                    "ready={},b_frames={},done={}",
                    ready_count.get(),
                    b_frames.get(),
                    completes.get()
                )
            }))
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.play();
                        }
                    })
                    .child(text("StartA")),
            )
            .child(
                vec_anim()
                    .component_ref(&anim_ref)
                    .va_bytes(move || bytes.get())
                    .loop_playback(false)
                    .autoplay(false)
                    .playing(true)
                    .render_width(Some(64))
                    .render_height(Some(64))
                    .w(nsh_core::element::px(64.0))
                    .h(nsh_core::element::px(64.0))
                    .on_ready(move |_: &VecAnimEvent| {
                        ready_count.update(|c| *c = c.saturating_add(1));
                    })
                    .on_frame(move |_: &VecAnimEvent| {
                        if on_b.get_untracked() {
                            b_frames.update(|c| *c = c.saturating_add(1));
                        }
                    })
                    .on_complete(move || {
                        completes.update(|c| *c = c.saturating_add(1));
                        if !on_b.get_untracked() {
                            on_b.set(true);
                            bytes.set(Some(make_sliding_va_bytes(300, [0, 255, 0, 255], false)));
                        }
                    }),
            )
    }
}

#[test]
fn headless_source_swap_after_completion_respects_autoplay() {
    let mut cfg = EngineConfig::new(nsh_testing::windowed_root::<ChainCompleteAutoplayApp>());
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let mut app = nsh_testing::Headless::start(cfg).expect("start chain autoplay app");
    app.wait(Duration::from_millis(800))
        .expect("advance through A and B");
    app.wait_for("ready=[200, 300],b_max=300,done=2")
        .expect("switching source in on_complete must autoplay B to completion");

    let mut cfg2 = EngineConfig::new(nsh_testing::windowed_root::<ChainCompleteNoAutoplayApp>());
    cfg2.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let mut app2 = nsh_testing::Headless::start(cfg2).expect("start chain no-autoplay app");
    app2.wait(Duration::from_millis(300))
        .expect("A stays paused when autoplay=false");
    app2.wait_for("ready=1,b_frames=0,done=0")
        .expect("A must not autoplay when autoplay=false");
    app2.press("StartA").expect("imperatively start A");
    app2.wait(Duration::from_millis(600))
        .expect("A completes and swaps to B");
    app2.wait_for("ready=2,b_frames=0,done=1")
        .expect("B must stay paused when autoplay=false");
}

// Finding #6: `autoplay=false` must not block controlled `playing` toggles (false -> true -> false -> true).
struct ControlledPlayingApp;

impl Component for ControlledPlayingApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let is_playing = signal(false);
        let last_time = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("t={}", last_time.get())))
            .child(
                view()
                    .on_press(move || is_playing.set(true))
                    .child(text("SetPlayingTrue")),
            )
            .child(
                view()
                    .on_press(move || is_playing.set(false))
                    .child(text("SetPlayingFalse")),
            )
            .child(
                vec_anim()
                    .va_bytes(Some(make_sliding_va_bytes(2000, [255, 0, 0, 255], true)))
                    .autoplay(false)
                    .playing(move || is_playing.get())
                    .render_width(Some(64))
                    .render_height(Some(64))
                    .w(nsh_core::element::px(64.0))
                    .h(nsh_core::element::px(64.0))
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev {
                            last_time.set(*time_ms);
                        }
                    }),
            )
    }
}

#[test]
fn headless_autoplay_false_allows_controlled_playing_toggles() {
    let mut cfg = EngineConfig::new(nsh_testing::windowed_root::<ControlledPlayingApp>());
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let mut app = nsh_testing::Headless::start(cfg).expect("start controlled playing app");

    let read_t = |screen: &nsh_testing::Screen| -> u32 {
        screen
            .texts()
            .iter()
            .find_map(|s| s.strip_prefix("t=")?.parse::<u32>().ok())
            .expect("t= status text")
    };

    app.wait(Duration::from_millis(200)).expect("wait paused");
    assert_eq!(read_t(app.screen()), 0, "must stay paused initially");

    app.press("SetPlayingTrue").expect("enable playing");
    app.wait(Duration::from_millis(250)).expect("play 250ms");
    let t1 = read_t(app.screen());
    assert!(t1 >= 150, "expected playing to advance frames, got t1={t1}");

    app.press("SetPlayingFalse").expect("pause playing");
    let t_paused = read_t(app.screen());
    app.wait(Duration::from_millis(250)).expect("stay paused");
    assert_eq!(
        read_t(app.screen()),
        t_paused,
        "timestamp must stop advancing after playing=false"
    );

    app.press("SetPlayingTrue").expect("resume playing");
    app.wait(Duration::from_millis(250)).expect("resume 250ms");
    let t2 = read_t(app.screen());
    assert!(
        t2 > t_paused + 100,
        "timestamp must resume advancing after playing=true: t_paused={t_paused}, t2={t2}"
    );
}

// Finding #7: `PlaybackMode::IntroLoop` plays intro once and wraps steady-state loop in [steady_start, steady_start + loop_ms).
#[cfg(feature = "compiler")]
const INTRO_LOOP_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="100" height="100">
  <rect x="0" y="0" width="40" height="40" fill="#ff0000" opacity="0">
    <animate attributeName="opacity" from="0" to="1" dur="0.5s" fill="freeze" />
  </rect>
  <rect x="10" y="60" width="20" height="20" fill="#2563eb">
    <animate attributeName="x" from="10" to="70" dur="1s" repeatCount="indefinite" />
  </rect>
</svg>"##;

#[cfg(feature = "compiler")]
struct IntroLoopApp;

#[cfg(feature = "compiler")]
impl Component for IntroLoopApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let samples = signal(Vec::<u32>::new());
        view()
            .size_full()
            .flex_col()
            .child(text(move || {
                let s = samples.get();
                let csv = s.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
                format!("samples={csv}")
            }))
            .child(
                vec_anim()
                    .svg(Some(INTRO_LOOP_SVG.to_owned()))
                    .loop_playback(true)
                    .render_width(Some(64))
                    .render_height(Some(64))
                    .w(nsh_core::element::px(64.0))
                    .h(nsh_core::element::px(64.0))
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev {
                            samples.update(|v| v.push(*time_ms));
                        }
                    }),
            )
    }
}

#[cfg(feature = "compiler")]
#[test]
fn headless_intro_loop_does_not_replay_intro_after_steady_state() {
    let compiled = compile_svg_asset(INTRO_LOOP_SVG).expect("compile IntroLoop SVG");
    let header = compiled.anim.expect("IntroLoop anim header");
    let (intro_ms, loop_ms) = match header.spec.mode {
        PlaybackMode::IntroLoop {
            intro_ms, loop_ms, ..
        } => (intro_ms, loop_ms),
        other => panic!("expected PlaybackMode::IntroLoop, got {other:?}"),
    };
    let steady_start = header
        .loop_steady_offset_ms
        .max(vecanim_ir::secs_to_ms_round((f64::from(intro_ms) / 1000.0).max(0.0)));
    assert!(steady_start >= 450 && loop_ms >= 900.0);

    let mut cfg = EngineConfig::new(nsh_testing::windowed_root::<IntroLoopApp>());
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let mut app = nsh_testing::Headless::start(cfg).expect("start IntroLoop app");

    // Run across intro (500ms) + more than two full 1000ms steady-state loop cycles.
    app.wait(Duration::from_millis(3200))
        .expect("advance IntroLoop across multiple cycles");

    let samples: Vec<u32> = app
        .screen()
        .texts()
        .iter()
        .find_map(|s| s.strip_prefix("samples="))
        .expect("samples= status text")
        .split(',')
        .filter(|tok| !tok.is_empty())
        .map(|tok| tok.parse::<u32>().expect("numeric timestamp"))
        .collect();

    assert!(
        samples.iter().any(|&t| t < steady_start),
        "IntroLoop must initially play intro frames < {steady_start}ms; got {samples:?}"
    );
    let first_steady_idx = samples
        .iter()
        .position(|&t| t >= steady_start)
        .expect("IntroLoop must reach steady state");
    let steady_samples = &samples[first_steady_idx..];
    assert!(
        steady_samples.windows(2).any(|w| w[1] < w[0]),
        "IntroLoop must wrap across multiple steady-state loop cycles; got {steady_samples:?}"
    );
    assert!(
        steady_samples.iter().all(|&t| t >= steady_start),
        "IntroLoop must never drop back into intro (< {steady_start}ms) after entering steady state; min={:?}",
        steady_samples.iter().min()
    );
}

// Finding #8: Toggling `loop` on VA01 and Rigged assets preserves paused frame, rig params, and Ready count.
struct LoopToggleVaApp;

impl Component for LoopToggleVaApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let anim_ref = component_ref::<VecAnim>();
        let loops = signal(true);
        let ready_count = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("ready={},loop={}", ready_count.get(), loops.get())))
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.go_to_and_stop(500.0);
                        }
                    })
                    .child(text("PauseAt500")),
            )
            .child(
                view()
                    .on_press(move || loops.update(|v| *v = !*v))
                    .child(text("ToggleLoop")),
            )
            .child(
                vec_anim()
                    .component_ref(&anim_ref)
                    .va_bytes(Some(make_sliding_va_bytes(1000, [255, 0, 0, 255], true)))
                    .loop_playback(move || loops.get())
                    .render_width(Some(100))
                    .render_height(Some(100))
                    .w(nsh_core::element::px(100.0))
                    .h(nsh_core::element::px(100.0))
                    .on_ready(move |_: &VecAnimEvent| {
                        ready_count.update(|c| *c = c.saturating_add(1));
                    }),
            )
    }
}

#[test]
fn headless_loop_toggle_preserves_va_position_and_ready_count() {
    let mut cfg = EngineConfig::new(nsh_testing::windowed_root::<LoopToggleVaApp>());
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let mut app = nsh_testing::Headless::start(cfg).expect("start loop toggle va app");
    let latest_rgba = capture_latest_rgba(&mut app);

    app.wait_for("ready=1,loop=true").expect("initial Ready");
    app.press("PauseAt500").expect("pause at 500ms");
    app.wait(Duration::from_millis(50)).expect("settle pause");
    let frame_before = latest_rgba
        .lock()
        .unwrap()
        .clone()
        .expect("captured frame at 500ms");

    // At t=500ms, rect x = 10 + 0.5*(66-10) = 38..62, so (50, 50) is red and (15, 50) is transparent.
    assert_eq!(&frame_before.2[(50 * 100 + 50) * 4..][..4], &[255, 0, 0, 255]);
    assert_eq!(frame_before.2[(50 * 100 + 15) * 4 + 3], 0);

    app.press("ToggleLoop").expect("toggle loop to false");
    app.wait(Duration::from_millis(50)).expect("settle loop toggle");
    app.wait_for("ready=1,loop=false")
        .expect("toggling loop must not re-emit Ready");
    let frame_after = latest_rgba.lock().unwrap().clone().expect("frame after toggle");
    assert_eq!(
        frame_after, frame_before,
        "toggling loop on VA01 must preserve paused frame position"
    );
}

#[cfg(feature = "compiler")]
fn make_rigged_va_bytes() -> Vec<u8> {
    let rig_json = r##"{
      "nodes": [
        { "name": "dot", "layer": "dot" }
      ],
      "params": [
        {
          "name": "shiftX",
          "is_2d": false,
          "min": [0.0, 0.0],
          "max": [40.0, 0.0],
          "default": [0.0, 0.0],
          "axis_x": [0.0, 40.0],
          "bindings": [
            { "node": "dot", "target": "transform.t.x", "scalars": [0.0, 40.0] }
          ]
        }
      ]
    }"##;
    let dot_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="100" height="100"><rect x="15" y="40" width="20" height="20" fill="#2563eb"/></svg>"##;
    vecanim_compiler::compile_vector_rig(
        &[("dot", dot_svg)],
        [0.0, 0.0, 100.0, 100.0],
        rig_json,
        vecanim_compiler::rig::RigCompileOptions::default(),
    )
    .expect("compile vector rig")
    .encode()
}

#[cfg(feature = "compiler")]
struct LoopToggleRigApp;

#[cfg(feature = "compiler")]
impl Component for LoopToggleRigApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let anim_ref = component_ref::<VecAnim>();
        let loops = signal(true);
        let ready_count = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("ready={},loop={}", ready_count.get(), loops.get())))
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.set_rig_param("shiftX".to_owned(), 40.0);
                        }
                    })
                    .child(text("ShiftRig")),
            )
            .child(
                view()
                    .on_press(move || loops.update(|v| *v = !*v))
                    .child(text("ToggleLoop")),
            )
            .child(
                vec_anim()
                    .component_ref(&anim_ref)
                    .va_bytes(Some(make_rigged_va_bytes()))
                    .loop_playback(move || loops.get())
                    .playing(false)
                    .autoplay(false)
                    .render_width(Some(100))
                    .render_height(Some(100))
                    .w(nsh_core::element::px(100.0))
                    .h(nsh_core::element::px(100.0))
                    .on_ready(move |_: &VecAnimEvent| {
                        ready_count.update(|c| *c = c.saturating_add(1));
                    }),
            )
    }
}

#[cfg(feature = "compiler")]
#[test]
fn headless_loop_toggle_preserves_rig_parameters() {
    let mut cfg = EngineConfig::new(nsh_testing::windowed_root::<LoopToggleRigApp>());
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let mut app = nsh_testing::Headless::start(cfg).expect("start rig loop toggle app");
    let latest_rgba = capture_latest_rgba(&mut app);

    app.wait_for("ready=1,loop=true").expect("rig Ready");
    let frame_default = latest_rgba.lock().unwrap().clone().expect("default rig frame");

    app.press("ShiftRig").expect("set rig param shiftX=40");
    app.wait(Duration::from_millis(50)).expect("settle rig param");
    let frame_shifted = latest_rgba.lock().unwrap().clone().expect("shifted rig frame");
    assert_ne!(frame_shifted, frame_default, "rig parameter must move rendered puppet");

    app.press("ToggleLoop").expect("toggle loop");
    app.wait(Duration::from_millis(50)).expect("settle loop toggle");
    app.wait_for("ready=1,loop=false")
        .expect("toggling loop on rigged asset must not re-emit Ready");
    let frame_after = latest_rgba
        .lock()
        .unwrap()
        .clone()
        .expect("frame after loop toggle");
    assert_eq!(
        frame_after, frame_shifted,
        "toggling loop must preserve live rig runtime parameters"
    );
}

// Finding #9: `VecAnimFit::Cover` covers 100% of target on extreme aspect ratios (100x10 and 10x100 -> 512x512).
#[cfg(feature = "compiler")]
#[test]
fn cover_fit_extreme_aspect_ratios_have_full_opaque_coverage() {
    let wide_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 10" width="100" height="10"><rect x="0" y="0" width="100" height="10" fill="#ff0000"/></svg>"##;
    let wide = compile_svg_asset(wide_svg).expect("compile 100x10 SVG");
    let mut wide_state = VecAnimPlaybackState::for_asset(&wide);
    let RenderedVecFrame::Rgba {
        width,
        height,
        pixels: wide_px,
    } = render_compiled_frame_fitted(&wide, 512, 512, 0, 0.0, None, VecAnimFit::Cover, &mut wide_state)
        .expect("render wide Cover")
    else {
        panic!("expected RGBA");
    };
    assert_eq!((width, height), (512, 512));
    for (x, y) in [(256, 256), (256, 0), (256, 511), (0, 256), (511, 256)] {
        let idx = (y * 512 + x) * 4;
        assert_eq!(
            &wide_px[idx..idx + 4],
            &[255, 0, 0, 255],
            "wide 100x10 Cover pixel ({x},{y}) must be fully opaque red"
        );
    }

    let tall_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 100" width="10" height="100"><rect x="0" y="0" width="10" height="100" fill="#0000ff"/></svg>"##;
    let tall = compile_svg_asset(tall_svg).expect("compile 10x100 SVG");
    let mut tall_state = VecAnimPlaybackState::for_asset(&tall);
    let RenderedVecFrame::Rgba {
        width,
        height,
        pixels: tall_px,
    } = render_compiled_frame_fitted(&tall, 512, 512, 0, 0.0, None, VecAnimFit::Cover, &mut tall_state)
        .expect("render tall Cover")
    else {
        panic!("expected RGBA");
    };
    assert_eq!((width, height), (512, 512));
    for (x, y) in [(256, 256), (256, 0), (256, 511), (0, 256), (511, 256)] {
        let idx = (y * 512 + x) * 4;
        assert_eq!(
            &tall_px[idx..idx + 4],
            &[0, 0, 255, 255],
            "tall 10x100 Cover pixel ({x},{y}) must be fully opaque blue"
        );
    }
}

// Finding #10: `apply_svg_preserve_aspect` edits only root `<svg>` start tag, handling single/double quotes and whitespace.
#[test]
fn baked_frames_preserve_aspect_handles_single_quotes_whitespace_and_nested_elements() {
    let cases = [
        (
            "single-quoted root",
            r##"<svg xmlns='http://www.w3.org/2000/svg' preserveAspectRatio='xMidYMid meet' viewBox='0 0 24 24'><circle cx='12' cy='12' r='8' fill='#000'/></svg>"##,
            None,
        ),
        (
            "whitespace around = with nested svg",
            r##"<svg xmlns="http://www.w3.org/2000/svg" preserveAspectRatio = "xMinYMin meet" viewBox="0 0 24 24"><svg preserveAspectRatio='none' width='10' height='10'><rect width='10' height='10' fill='#000'/></svg></svg>"##,
            Some("preserveAspectRatio='none'"),
        ),
        (
            "missing root attr with nested image attr",
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><svg preserveAspectRatio="none" width="10" height="10"><circle cx="5" cy="5" r="4" fill="#000"/></svg></svg>"##,
            Some(r#"preserveAspectRatio="none""#),
        ),
    ];

    for (label, raw_svg, expected_nested) in cases {
        let baked = CompiledAsset {
            flags: AssetFlags::default(),
            view_box: [0.0, 0.0, 24.0, 24.0],
            width: Some(24.0),
            height: Some(24.0),
            anim: None,
            payload: IrPayload::BakedFrames {
                static_svg: raw_svg.to_owned(),
                anim_frames: Vec::new(),
            },
        };
        let decoded = decode_va_bytes(&baked.encode()).expect("VA01 roundtrip BakedFrames");
        let mut state = VecAnimPlaybackState::for_asset(&decoded);
        let RenderedVecFrame::SvgMarkup(out) =
            render_compiled_frame_fitted(&decoded, 48, 48, 0, 0.0, None, VecAnimFit::Cover, &mut state)
                .expect("render BakedFrames")
        else {
            panic!("{label}: expected SvgMarkup");
        };

        let root_end = out.find('>').expect("root <svg> closing >");
        let root_tag = &out[..=root_end];
        assert_eq!(
            root_tag.matches("preserveAspectRatio").count(),
            1,
            "{label}: root tag must contain exactly one preserveAspectRatio attribute: {root_tag}"
        );
        assert!(
            root_tag.contains("xMidYMid slice"),
            "{label}: root preserveAspectRatio must be updated to xMidYMid slice: {root_tag}"
        );
        if let Some(nested) = expected_nested {
            let body = &out[root_end + 1..];
            assert!(
                body.contains(nested),
                "{label}: nested element attribute must stay intact: {body}"
            );
        }

        // Strict XML parser check via `compile_svg_asset` (roxmltree rejects duplicate attributes).
        #[cfg(feature = "compiler")]
        compile_svg_asset(&out).unwrap_or_else(|e| panic!("{label}: output must be valid XML: {e}\n{out}"));
    }
}

// Finding #12: UTF-8 BOM at start of SVG files is stripped before format detection and compilation.
#[cfg(feature = "compiler")]
#[test]
fn svg_file_with_utf8_bom_loads_identically_to_plain_svg() {
    let temp = tempfile::tempdir().expect("tempdir");
    let plain_path = temp.path().join("plain.svg");
    let bom_path = temp.path().join("bom.svg");
    std::fs::write(&plain_path, ANIMATED_SVG).expect("write plain svg");
    let mut bom_bytes = vec![0xEF, 0xBB, 0xBF];
    bom_bytes.extend_from_slice(ANIMATED_SVG.as_bytes());
    std::fs::write(&bom_path, bom_bytes).expect("write bom svg");

    let mut caps = Capabilities::default();
    caps.fs.read.push(temp.path().to_str().unwrap().to_owned());
    let sys = System::new(
        Arc::new(Access {
            declared: caps,
            granted: None,
        }),
        None,
        TrustedPaths::default(),
        Quotas::default(),
    );

    let plain_asset = load_asset_from_src(plain_path.to_str().unwrap(), true, &sys).expect("load plain SVG");
    let bom_asset = load_asset_from_src(bom_path.to_str().unwrap(), true, &sys).expect("load BOM SVG");

    assert_eq!(inspect_compiled_asset(&bom_asset), inspect_compiled_asset(&plain_asset));
    let plain_px = render_compiled_frame_rgba(&plain_asset, 64, 64, 250, None).expect("render plain");
    let bom_px = render_compiled_frame_rgba(&bom_asset, 64, 64, 250, None).expect("render BOM");
    assert_eq!(bom_px, plain_px);
}

// Finding #13: Distinct error semantics preserved for regular file, directory (EISDIR), missing (ENOENT), denied, invalid, unavailable.
#[test]
fn load_asset_from_src_preserves_distinct_error_codes() {
    let temp = tempfile::tempdir().expect("tempdir");
    let valid_path = temp.path().join("valid.va");
    let missing_path = temp.path().join("missing.va");
    let sub_dir = temp.path().join("subdir");
    std::fs::create_dir_all(&sub_dir).expect("create subdir");
    std::fs::write(&valid_path, make_sliding_va_bytes(500, [0, 255, 0, 255], true)).expect("write valid.va");

    let mut caps = Capabilities::default();
    caps.fs.read.push(temp.path().to_str().unwrap().to_owned());
    let allowed_sys = System::new(
        Arc::new(Access {
            declared: caps,
            granted: None,
        }),
        None,
        TrustedPaths::default(),
        Quotas::default(),
    );

    let loaded =
        load_asset_from_src(valid_path.to_str().unwrap(), true, &allowed_sys).expect("load valid file");
    assert_eq!(inspect_compiled_asset(&loaded).duration_ms, 500);

    let dir_err = load_asset_from_src(sub_dir.to_str().unwrap(), true, &allowed_sys)
        .expect_err("directory path must fail");
    assert!(
        matches!(&dir_err, VecAnimError::Io(io) if io.kind() == std::io::ErrorKind::IsADirectory),
        "expected Io(IsADirectory), got {dir_err:?}"
    );
    assert_eq!(JsError::from(dir_err).code(), Some("EISDIR"));

    let missing_err = load_asset_from_src(missing_path.to_str().unwrap(), true, &allowed_sys)
        .expect_err("missing path must fail");
    assert!(
        matches!(&missing_err, VecAnimError::NotFound(_)),
        "expected NotFound, got {missing_err:?}"
    );
    assert_eq!(JsError::from(missing_err).code(), Some("ENOENT"));

    let denied_sys = System::new(
        Arc::new(Access {
            declared: Capabilities::default(),
            granted: None,
        }),
        None,
        TrustedPaths::default(),
        Quotas::default(),
    );
    let denied_err = load_asset_from_src(valid_path.to_str().unwrap(), true, &denied_sys)
        .expect_err("unauthorized path must fail");
    assert!(
        matches!(&denied_err, VecAnimError::AccessDenied { .. }),
        "expected AccessDenied, got {denied_err:?}"
    );
    assert_eq!(JsError::from(denied_err).code(), Some(codes::ACCESS_DENIED));

    assert_eq!(
        JsError::from(VecAnimError::FeatureUnavailable("no native fs".to_owned())).code(),
        Some(codes::UNAVAILABLE)
    );
    assert_eq!(
        JsError::from(VecAnimError::InvalidInput("invalid path".to_owned())).code(),
        Some("EINVAL")
    );
}

// ============================================================================
// Regression tests for Round 2 findings (all 13 items, zero mocks)
// ============================================================================

// R2-1: UTF-8 non-ASCII paths with multibyte char across byte index 7 never panic.
#[test]
fn utf8_non_ascii_paths_do_not_panic_and_respect_authorization() {
    let temp = tempfile::tempdir().expect("tempdir");
    let sub = temp.path().join("a");
    std::fs::create_dir_all(&sub).expect("create subdir");
    let va_bytes = make_sliding_va_bytes(400, [255, 0, 0, 255], true);
    let file_path = sub.join("动画片.va");
    std::fs::write(&file_path, &va_bytes).expect("write non-ascii va file");

    // Path whose byte index 7 falls inside the 3-byte UTF-8 sequence of '动' (bytes 5..8).
    let tricky_path = "/tmp/动画.va";
    assert!(!tricky_path.is_char_boundary(7));
    let denied_sys = System::new(
        Arc::new(Access {
            declared: Capabilities::default(),
            granted: None,
        }),
        None,
        TrustedPaths::default(),
        Quotas::default(),
    );
    let err = load_asset_from_src(tricky_path, true, &denied_sys).expect_err("unauthorized path must fail");
    assert!(matches!(err, VecAnimError::AccessDenied { .. }));

    // Authorized relative path resolved under plugin_dir where byte 7 is inside '动'.
    let mut caps = Capabilities::default();
    caps.fs.read.push("${pluginDir}/a".to_owned());
    let mut paths = TrustedPaths::default();
    paths.plugin_dir = Some(temp.path().to_path_buf());
    let allowed_sys = System::new(
        Arc::new(Access {
            declared: caps,
            granted: None,
        }),
        None,
        paths,
        Quotas::default(),
    );
    let loaded = load_asset_from_src("${pluginDir}/a/动画片.va", true, &allowed_sys)
        .expect("authorized UTF-8 path must load");
    assert_eq!(inspect_compiled_asset(&loaded).duration_ms, 400);

    // Case-insensitive ASSET:/ URI with UTF-8 filename.
    let asset_sys = System::new(Arc::new(Access::all()), None, TrustedPaths::default(), Quotas::default())
        .with_asset_base(Some(nsh_core::image::AssetBase::Directory(sub)));
    let loaded_asset = load_asset_from_src("ASSET:/动画片.va", true, &asset_sys)
        .expect("case-insensitive ASSET:/ UTF-8 URI must load");
    assert_eq!(inspect_compiled_asset(&loaded_asset).duration_ms, 400);
}

// R2-2: Fill rendering rejects overflowing RGBA output dimensions and computes usize offsets safely.
#[test]
fn fill_fit_overflow_dimensions_return_invalid_input_and_non_square_fill_is_exact() {
    let asset = decode_va_bytes(&make_sliding_va_bytes(1000, [10, 200, 30, 255], true)).expect("decode VA01");
    let mut state = VecAnimPlaybackState::for_asset(&asset);
    let err = render_compiled_frame_fitted(
        &asset,
        2_147_483_648,
        2_147_483_648,
        0,
        0.0,
        None,
        VecAnimFit::Fill,
        &mut state,
    )
    .expect_err("2^31 x 2^31 Fill must return InvalidInput");
    assert!(matches!(err, VecAnimError::InvalidInput(_)), "got {err:?}");

    let err2 = render_compiled_frame_fitted(
        &asset,
        2_147_483_648,
        1_073_741_824,
        0,
        0.0,
        None,
        VecAnimFit::Fill,
        &mut state,
    )
    .expect_err("2^63-byte (> isize::MAX) Fill must return InvalidInput");
    assert!(matches!(err2, VecAnimError::InvalidInput(_)), "got {err2:?}");

    // Full-coverage non-square Fill produces exact buffer length and opaque final pixel.
    let full_rect = CompiledAsset {
        flags: AssetFlags::default(),
        view_box: [0.0, 0.0, 100.0, 50.0],
        width: Some(100.0),
        height: Some(50.0),
        anim: None,
        payload: IrPayload::Vector(IrScene {
            gradients: Vec::new(),
            clip_paths: Vec::new(),
            masks: Vec::new(),
            nodes: vec![IrNode::Shape(IrShape {
                geom: IrGeom::Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 100.0,
                    h: 50.0,
                    rx: 0.0,
                    ry: 0.0,
                },
                fill: IrPaint::Solid(IrColor::rgba(12, 34, 56, 255)),
                fill_opacity: 1.0,
                fill_rule_evenodd: false,
                stroke: IrPaint::None,
                stroke_opacity: 1.0,
                stroke_width: 0.0,
                stroke_linecap: IrLineCap::Butt,
                stroke_linejoin: IrLineJoin::Miter,
                stroke_miterlimit: 4.0,
                stroke_dasharray: Vec::new(),
                stroke_dashoffset: 0.0,
                paint_order_stroke_first: false,
                transform: IDENTITY_TRANSFORM,
                opacity: 1.0,
                visible: true,
                clip_id: None,
                mask_id: None,
            })],
            root_children: 0..1,
            static_pose_time_ms: None,
            static_overrides: Vec::new(),
            tracks: Vec::new(),
        }),
    };
    let mut fill_state = VecAnimPlaybackState::for_asset(&full_rect);
    let RenderedVecFrame::Rgba {
        width,
        height,
        pixels,
    } = render_compiled_frame_fitted(&full_rect, 120, 80, 0, 0.0, None, VecAnimFit::Fill, &mut fill_state)
        .expect("non-square Fill")
    else {
        panic!("expected RGBA");
    };
    assert_eq!((width, height), (120, 80));
    assert_eq!(pixels.len(), 120 * 80 * 4);
    assert_eq!(&pixels[pixels.len() - 4..], &[12, 34, 56, 255]);
}

// R2-3: Component and module honor host TrustedPaths (`${pluginDir}`), denying unauthorized siblings.
struct TrustedPathsVecAnimApp;

impl Component for TrustedPathsVecAnimApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let src = signal(Some("${pluginDir}/animations/loading.va".to_owned()));
        let status = signal("boot".to_owned());

        view()
            .size_full()
            .flex_col()
            .child(text(move || status.get()))
            .child(
                view()
                    .on_press(move || src.set(Some("${pluginDir}/secret/denied.va".to_owned())))
                    .child(text("LoadDenied")),
            )
            .child(
                vec_anim()
                    .src(move || src.get())
                    .playing(false)
                    .autoplay(false)
                    .render_width(Some(64))
                    .render_height(Some(64))
                    .w(px(64.0))
                    .h(px(64.0))
                    .on_ready(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Ready { info } = ev {
                            status.set(format!("ready={}", info.duration_ms));
                        }
                    })
                    .on_error(move |_: &VecAnimEvent| {
                        status.set("error".to_owned());
                    }),
            )
    }
}

#[test]
fn headless_component_resolves_trusted_paths_plugin_dir_and_denies_unauthorized_sibling() {
    let temp = tempfile::tempdir().expect("tempdir");
    let anim_dir = temp.path().join("animations");
    let secret_dir = temp.path().join("secret");
    std::fs::create_dir_all(&anim_dir).expect("create animations dir");
    std::fs::create_dir_all(&secret_dir).expect("create secret dir");
    let va_bytes = make_sliding_va_bytes(600, [255, 0, 0, 255], true);
    std::fs::write(anim_dir.join("loading.va"), &va_bytes).expect("write allowed va");
    std::fs::write(secret_dir.join("denied.va"), &va_bytes).expect("write denied va");

    let mut caps = Capabilities::default();
    caps.fs.read.push("${pluginDir}/animations".to_owned());

    let mut trusted = TrustedPaths::default();
    trusted.plugin_dir = Some(temp.path().to_path_buf());

    // Also verify VecAnimCompiler::load_file uses System with full TrustedPaths.
    let vm_sys = System::new(
        Arc::new(Access {
            declared: caps.clone(),
            granted: None,
        }),
        None,
        trusted.clone(),
        Quotas::default(),
    );
    let mod_bytes = VecAnimCompiler::load_file(
        "${pluginDir}/animations/loading.va".to_owned(),
        Some(true),
        vm_sys.clone(),
    )
    .expect("VecAnimCompiler::load_file must resolve ${pluginDir}");
    assert!(CompiledAsset::is_va01(&mod_bytes));
    let mod_err = VecAnimCompiler::load_file("${pluginDir}/secret/denied.va".to_owned(), Some(true), vm_sys)
        .expect_err("unauthorized sibling must be rejected");
    assert_eq!(mod_err.code(), Some(codes::ACCESS_DENIED));

    let root = nsh_testing::windowed_root::<TrustedPathsVecAnimApp>().capabilities(caps);
    let mut cfg = EngineConfig::new(root);
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    cfg.context = EngineContext::default().with(trusted);

    let mut app = nsh_testing::Headless::start(cfg).expect("start trusted paths app");
    let latest_rgba = capture_latest_rgba(&mut app);

    app.wait_for("ready=600")
        .expect("component must load ${pluginDir}/animations/loading.va");
    let frame = latest_rgba.lock().unwrap().clone().expect("rendered RGBA pixels");
    assert_eq!((frame.0, frame.1), (64, 64));
    assert!(
        frame.2.as_chunks::<4>().0.contains(&[255, 0, 0, 255]),
        "rendered frame must contain opaque red pixels from loaded asset"
    );

    app.press("LoadDenied").expect("switch to unauthorized sibling");
    app.wait_for("error")
        .expect("unauthorized ${pluginDir}/secret/denied.va must emit Error");
}

// R2-4: Regular `PlaybackMode::Loop` adds `loop_steady_offset_ms` so delayed SMIL/SVG animations play.
#[cfg(feature = "compiler")]
const DELAYED_LOOP_SVG_2S: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="100" height="100">
  <rect x="0" y="40" width="20" height="20" fill="#ff0000">
    <animate attributeName="x" from="0" to="80" begin="2s" dur="1s" repeatCount="indefinite" />
  </rect>
</svg>"##;

#[cfg(feature = "compiler")]
const DELAYED_LOOP_SVG_300MS: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="100" height="100">
  <rect x="0" y="40" width="20" height="20" fill="#00ff00">
    <animate attributeName="x" from="0" to="80" begin="0.3s" dur="1s" repeatCount="indefinite" />
  </rect>
</svg>"##;

#[cfg(feature = "compiler")]
struct DelayedLoopApp;

#[cfg(feature = "compiler")]
impl Component for DelayedLoopApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let svg_doc = signal(Some(DELAYED_LOOP_SVG_2S.to_owned()));
        let stage = signal("svg2s".to_owned());

        view()
            .size_full()
            .flex_col()
            .child(text(move || stage.get()))
            .child(
                view()
                    .on_press(move || {
                        svg_doc.set(Some(DELAYED_LOOP_SVG_300MS.to_owned()));
                        stage.set("svg300ms".to_owned());
                    })
                    .child(text("Switch300ms")),
            )
            .child(
                vec_anim()
                    .svg(move || svg_doc.get())
                    .loop_playback(true)
                    .render_width(Some(100))
                    .render_height(Some(100))
                    .w(px(100.0))
                    .h(px(100.0)),
            )
    }
}

#[cfg(feature = "compiler")]
#[test]
fn headless_delayed_loop_svg_samples_at_loop_steady_offset() {
    let compiled_2s = compile_svg_asset(DELAYED_LOOP_SVG_2S).expect("compile 2s delayed loop SVG");
    let hdr_2s = compiled_2s.anim.expect("2s delayed anim header");
    assert!(
        matches!(hdr_2s.spec.mode, PlaybackMode::Loop { duration_ms } if (duration_ms - 1000.0).abs() < 1.0)
    );
    assert_eq!(hdr_2s.loop_steady_offset_ms, 2000);

    let compiled_300 = compile_svg_asset(DELAYED_LOOP_SVG_300MS).expect("compile 300ms delayed loop SVG");
    let hdr_300 = compiled_300.anim.expect("300ms delayed anim header");
    assert!(
        matches!(hdr_300.spec.mode, PlaybackMode::Loop { duration_ms } if (duration_ms - 1000.0).abs() < 1.0)
    );
    assert_eq!(hdr_300.loop_steady_offset_ms, 300);

    let mut cfg = EngineConfig::new(nsh_testing::windowed_root::<DelayedLoopApp>());
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let mut app = nsh_testing::Headless::start(cfg).expect("start delayed loop app");
    let latest_rgba = capture_latest_rgba(&mut app);

    app.wait_for("svg2s").expect("mounted 2s delayed SVG");
    let frame_a = latest_rgba.lock().unwrap().clone().expect("frame at start");
    app.wait(Duration::from_millis(500)).expect("advance 500ms");
    let frame_b = latest_rgba.lock().unwrap().clone().expect("frame at 500ms");
    assert_ne!(
        frame_a, frame_b,
        "delayed begin=2s Loop animation must actually move rect within its loop cycle"
    );
    // At t=500ms into steady loop (sample 2500ms), rect x is ~40..60 -> pixel (50, 50) is red.
    assert_eq!(&frame_b.2[(50 * 100 + 50) * 4..][..4], &[255, 0, 0, 255]);

    app.press("Switch300ms").expect("switch to 300ms delayed SVG");
    app.wait_for("svg300ms").expect("mounted 300ms SVG");
    let frame_c = latest_rgba.lock().unwrap().clone().expect("300ms frame start");
    app.wait(Duration::from_millis(500)).expect("advance 500ms");
    let frame_d = latest_rgba.lock().unwrap().clone().expect("300ms frame mid");
    assert_ne!(frame_c, frame_d, "begin=0.3s Loop animation must advance within cycle");
}

// R2-5: `PlaybackMode::Phased` reports full forward+reverse duration and plays reverse frames.
fn make_phased_baked_va_bytes() -> Vec<u8> {
    let header = IrAnimHeader {
        spec: AnimationSpec::new(
            PlaybackMode::Phased {
                forward_ms: 500.0,
                reverse_ms: 500.0,
                forward_count: 3,
            },
            5,
        ),
        loop_steady_offset_ms: 0,
        rest_anchor: RestAnchor::Start,
        bleed_fraction: 0.0,
    };
    let colors = ["#110000", "#220000", "#330000", "#440000", "#550000"];
    let anim_frames: Vec<(u32, String)> = colors
        .iter()
        .enumerate()
        .map(|(i, c)| {
            (
                header.sample_time_ms_for_frame(i, 5),
                format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10" fill="{c}"/></svg>"##),
            )
        })
        .collect();
    let mut flags = AssetFlags::default();
    flags.insert(AssetFlags::ANIMATED);
    CompiledAsset {
        flags,
        view_box: [0.0, 0.0, 10.0, 10.0],
        width: Some(10.0),
        height: Some(10.0),
        anim: Some(header),
        payload: IrPayload::BakedFrames {
            static_svg: anim_frames[0].1.clone(),
            anim_frames,
        },
    }
    .encode()
}

struct PhasedPlaybackApp;

impl Component for PhasedPlaybackApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let loop_mode = signal(false);
        let max_t = signal(0u32);
        let completes = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("max_t={},done={}", max_t.get(), completes.get())))
            .child(
                view()
                    .on_press(move || {
                        loop_mode.set(true);
                    })
                    .child(text("EnableLoop")),
            )
            .child(
                vec_anim()
                    .va_bytes(Some(make_phased_baked_va_bytes()))
                    .loop_playback(move || loop_mode.get())
                    .render_width(Some(32))
                    .render_height(Some(32))
                    .w(px(32.0))
                    .h(px(32.0))
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev {
                            max_t.update(|m| *m = (*m).max(*time_ms));
                        }
                    })
                    .on_complete(move || {
                        completes.update(|c| *c = c.saturating_add(1));
                    }),
            )
    }
}

#[test]
fn phased_animation_inspect_and_headless_playback_reach_reverse_phase() {
    let va_bytes = make_phased_baked_va_bytes();
    let decoded = decode_va_bytes(&va_bytes).expect("decode Phased VA01");
    let info = inspect_compiled_asset(&decoded);
    assert_eq!(info.duration_ms, 1000);
    assert_eq!(info.fps, Some(4.0));

    // Direct render at 750ms must emit the 4th frame (#440000).
    let mut state = VecAnimPlaybackState::for_asset(&decoded);
    let RenderedVecFrame::SvgMarkup(svg_750) =
        render_compiled_frame(&decoded, 10, 10, 750, 0.0, None, &mut state).expect("render 750ms")
    else {
        panic!("expected SvgMarkup");
    };
    assert!(svg_750.contains("#440000"), "expected 4th frame at 750ms, got {svg_750}");

    let mut cfg = EngineConfig::new(nsh_testing::windowed_root::<PhasedPlaybackApp>());
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let mut app = nsh_testing::Headless::start(cfg).expect("start Phased app");

    let latest_svg: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let svg_sink = Arc::clone(&latest_svg);
    app.observe(move |_, batch| {
        for item in &batch.items {
            if let MountItem::Image {
                source: Some(source), ..
            } = item
                && let Some(data) = &source.data
                && let Ok(text) = std::str::from_utf8(data.bytes())
                && text.contains("<svg")
            {
                *svg_sink.lock().unwrap() = Some(text.to_owned());
            }
        }
    });

    // At 750ms, non-looping Phased must still be playing (not completed at 500ms) and showing frame 4 (#440000).
    app.wait(Duration::from_millis(750)).expect("advance to 750ms");
    app.wait_until("not done at 750ms", Duration::from_secs(1), |screen| {
        screen.texts().iter().any(|t| t.ends_with(",done=0"))
    })
    .expect("Phased must not complete early at 500ms");
    let svg_at_750 = latest_svg.lock().unwrap().clone().expect("SVG emitted at 750ms");
    assert!(
        svg_at_750.contains("#440000"),
        "expected reverse-phase frame 4 (#440000) at 750ms, got {svg_at_750}"
    );

    // Advance past 1000ms -> completes at 1000ms.
    app.wait(Duration::from_millis(400)).expect("advance past 1000ms");
    app.wait_for("max_t=1000,done=1")
        .expect("Phased must complete at full 1000ms duration");
}

// R2-6: Async `asset:/` load completion preserves explicit play/pause commands issued while in flight.
struct GatedAssets {
    dir: std::path::PathBuf,
    state: Arc<(Mutex<(bool, bool)>, Condvar)>, // (requested, released)
}

impl Assets for GatedAssets {
    fn read(&self, uri: &str) -> Result<Vec<u8>, String> {
        let (lock, cv) = &*self.state;
        let mut guard = lock.lock().unwrap();
        guard.0 = true;
        cv.notify_all();
        while !guard.1 {
            guard = cv.wait(guard).unwrap();
        }
        drop(guard);
        let rel = uri.strip_prefix("asset:/").unwrap_or(uri).trim_start_matches('/');
        std::fs::read(self.dir.join(rel)).map_err(|e| e.to_string())
    }
}

struct InFlightPlayCommandApp;

impl Component for InFlightPlayCommandApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let playing_prop = signal(false);
        let ready = signal(false);
        let last_t = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("ready={},t={}", ready.get(), last_t.get())))
            .child(
                view()
                    .on_press(move || playing_prop.set(true))
                    .child(text("PlayNow")),
            )
            .child(
                vec_anim()
                    .src(Some("asset:/delayed.va".to_owned()))
                    .autoplay(false)
                    .playing(move || playing_prop.get())
                    .render_width(Some(32))
                    .render_height(Some(32))
                    .w(px(32.0))
                    .h(px(32.0))
                    .on_ready(move |_: &VecAnimEvent| ready.set(true))
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev {
                            last_t.set(*time_ms);
                        }
                    }),
            )
    }
}

struct InFlightPauseCommandApp;

impl Component for InFlightPauseCommandApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let anim_ref = component_ref::<VecAnim>();
        let ready = signal(false);
        let frames = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("ready={},frames={}", ready.get(), frames.get())))
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.pause();
                        }
                    })
                    .child(text("PauseNow")),
            )
            .child(
                vec_anim()
                    .component_ref(&anim_ref)
                    .src(Some("asset:/delayed.va".to_owned()))
                    .autoplay(true)
                    .playing(true)
                    .render_width(Some(32))
                    .render_height(Some(32))
                    .w(px(32.0))
                    .h(px(32.0))
                    .on_ready(move |_: &VecAnimEvent| ready.set(true))
                    .on_frame(move |_: &VecAnimEvent| {
                        frames.update(|c| *c = c.saturating_add(1));
                    }),
            )
    }
}

#[test]
fn headless_async_asset_load_preserves_in_flight_play_and_pause_commands() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join("delayed.va"),
        make_sliding_va_bytes(1000, [255, 0, 0, 255], true),
    )
    .expect("write delayed.va");

    // Case 1: autoplay=false, playing=false -> set playing=true while fetch is in flight -> plays on Ready.
    let gate1 = Arc::new((Mutex::new((false, false)), Condvar::new()));
    let mut cfg1 = EngineConfig::new(nsh_testing::windowed_root::<InFlightPlayCommandApp>());
    cfg1.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    cfg1.assets = Some(Arc::new(GatedAssets {
        dir: dir.path().to_path_buf(),
        state: Arc::clone(&gate1),
    }));
    let mut app1 = nsh_testing::Headless::start(cfg1).expect("start in-flight play app");
    app1.wait_for("ready=false,t=0").expect("initial mount");
    {
        let (lock, cv) = &*gate1;
        let mut g = lock.lock().unwrap();
        while !g.0 {
            g = cv.wait(g).unwrap();
        }
    }
    app1.press("PlayNow")
        .expect("set playing=true while fetch in flight");
    {
        let (lock, cv) = &*gate1;
        let mut g = lock.lock().unwrap();
        g.1 = true;
        cv.notify_all();
    }
    app1.wait_until("ready and playing", Duration::from_secs(2), |screen| {
        screen.texts().iter().any(|s| {
            s.strip_prefix("ready=true,t=")
                .and_then(|n| n.parse::<u32>().ok())
                .is_some_and(|t| t >= 100)
        })
    })
    .expect("explicit playing=true during in-flight load must advance frames after Ready");

    // Case 2: autoplay=true, playing=true -> call api.pause() while fetch is in flight -> stays paused on Ready.
    let gate2 = Arc::new((Mutex::new((false, false)), Condvar::new()));
    let mut cfg2 = EngineConfig::new(nsh_testing::windowed_root::<InFlightPauseCommandApp>());
    cfg2.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    cfg2.assets = Some(Arc::new(GatedAssets {
        dir: dir.path().to_path_buf(),
        state: Arc::clone(&gate2),
    }));
    let mut app2 = nsh_testing::Headless::start(cfg2).expect("start in-flight pause app");
    app2.wait_for("ready=false,frames=0").expect("initial mount");
    {
        let (lock, cv) = &*gate2;
        let mut g = lock.lock().unwrap();
        while !g.0 {
            g = cv.wait(g).unwrap();
        }
    }
    app2.press("PauseNow")
        .expect("call pause() while fetch in flight");
    {
        let (lock, cv) = &*gate2;
        let mut g = lock.lock().unwrap();
        g.1 = true;
        cv.notify_all();
    }
    app2.wait_for("ready=true,frames=0").expect("Ready arrived");
    app2.wait(Duration::from_millis(300)).expect("wait while paused");
    app2.wait_for("ready=true,frames=0")
        .expect("explicit pause() during in-flight load must keep component paused after Ready");
}

// R2-7: Animated `IrChannel::ViewBox` updates Cover and Fill framing dynamically.
#[test]
fn animated_view_box_updates_cover_and_fill_framing() {
    let mut flags = AssetFlags::default();
    flags.insert(AssetFlags::ANIMATED);
    let shape = IrShape {
        geom: IrGeom::Rect {
            x: 0.0,
            y: 0.0,
            w: 200.0,
            h: 100.0,
            rx: 0.0,
            ry: 0.0,
        },
        fill: IrPaint::Solid(IrColor::rgba(220, 40, 40, 255)),
        fill_opacity: 1.0,
        fill_rule_evenodd: false,
        stroke: IrPaint::None,
        stroke_opacity: 1.0,
        stroke_width: 0.0,
        stroke_linecap: IrLineCap::Butt,
        stroke_linejoin: IrLineJoin::Miter,
        stroke_miterlimit: 4.0,
        stroke_dasharray: Vec::new(),
        stroke_dashoffset: 0.0,
        paint_order_stroke_first: false,
        transform: IDENTITY_TRANSFORM,
        opacity: 1.0,
        visible: true,
        clip_id: None,
        mask_id: None,
    };
    let vb_track = IrTrack {
        target_node: u32::MAX,
        channel: IrChannel::ViewBox,
        timing: IrTrackTiming {
            begin_ms: 0,
            dur_ms: 500,
            cycle_period_ms: None,
            active_dur_ms: Some(500),
            fill_forwards: true,
            fill_backwards: true,
            open_start_closed_end: false,
            direction: IrDirection::Normal,
        },
        keyframes: vec![
            IrKeyframe {
                time_ms: 0,
                easing: IrSegEasing::Linear,
                value: IrTrackValue::Vec4([0.0, 0.0, 100.0, 100.0]),
            },
            IrKeyframe {
                time_ms: 500,
                easing: IrSegEasing::Linear,
                value: IrTrackValue::Vec4([0.0, 0.0, 200.0, 100.0]),
            },
        ],
    };
    let asset = decode_va_bytes(
        &CompiledAsset {
            flags,
            view_box: [0.0, 0.0, 100.0, 100.0],
            width: Some(100.0),
            height: Some(100.0),
            anim: Some(IrAnimHeader {
                spec: AnimationSpec::new(
                    PlaybackMode::OneShot {
                        duration_ms: 500.0,
                        reset_on_end: false,
                    },
                    30,
                ),
                loop_steady_offset_ms: 0,
                rest_anchor: RestAnchor::Start,
                bleed_fraction: 0.0,
            }),
            payload: IrPayload::Vector(IrScene {
                gradients: Vec::new(),
                clip_paths: Vec::new(),
                masks: Vec::new(),
                nodes: vec![IrNode::Shape(shape)],
                root_children: 0..1,
                static_pose_time_ms: Some(0),
                static_overrides: Vec::new(),
                tracks: vec![vb_track],
            }),
        }
        .encode(),
    )
    .expect("VA01 roundtrip animated viewBox");

    let mut state = VecAnimPlaybackState::for_asset(&asset);
    // At t=500ms, evaluated viewBox is [0, 0, 200, 100] inside 100x100 target.
    let RenderedVecFrame::Rgba { pixels: cover_px, .. } =
        render_compiled_frame_fitted(&asset, 100, 100, 500, 0.0, None, VecAnimFit::Cover, &mut state)
            .expect("Cover at 500ms")
    else {
        panic!("expected RGBA");
    };
    let RenderedVecFrame::Rgba { pixels: fill_px, .. } =
        render_compiled_frame_fitted(&asset, 100, 100, 500, 0.0, None, VecAnimFit::Fill, &mut state)
            .expect("Fill at 500ms")
    else {
        panic!("expected RGBA");
    };
    let RenderedVecFrame::Rgba {
        pixels: contain_px, ..
    } = render_compiled_frame_fitted(&asset, 100, 100, 500, 0.0, None, VecAnimFit::Contain, &mut state)
        .expect("Contain at 500ms")
    else {
        panic!("expected RGBA");
    };

    // Cover and Fill must be fully opaque at top and bottom edges (y=0, y=99).
    for (x, y) in [(50, 0), (50, 99), (0, 50), (99, 50)] {
        let idx = (y * 100 + x) * 4;
        assert_eq!(cover_px[idx + 3], 255, "Cover ({x},{y}) must be opaque at 500ms");
        assert_eq!(fill_px[idx + 3], 255, "Fill ({x},{y}) must be opaque at 500ms");
    }
    // Contain keeps transparent letterbox at top (50, 5) and bottom (50, 95).
    assert_eq!(contain_px[(5 * 100 + 50) * 4 + 3], 0);
    assert_eq!(contain_px[(95 * 100 + 50) * 4 + 3], 0);
    assert_eq!(contain_px[(50 * 100 + 50) * 4 + 3], 255);
}

// R2-8: Sub-unit viewBox (< 1.0 user units) preserves intrinsic dimensions and full Fill coverage.
#[cfg(feature = "compiler")]
#[test]
fn sub_unit_view_box_preserves_intrinsic_size_and_fill_coverage() {
    for (svg, exp_w, exp_h) in [
        (
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 0.5 1" width="0.5" height="1"><rect x="0" y="0" width="0.5" height="1" fill="#16a34a"/></svg>"##,
            0.5_f32,
            1.0_f32,
        ),
        (
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 0.5" width="1" height="0.5"><rect x="0" y="0" width="1" height="0.5" fill="#2563eb"/></svg>"##,
            1.0_f32,
            0.5_f32,
        ),
    ] {
        let compiled = compile_svg_asset(svg).expect("compile sub-unit SVG");
        let decoded = decode_va_bytes(&compiled.encode()).expect("VA01 roundtrip sub-unit SVG");
        let info = inspect_compiled_asset(&decoded);
        assert!((info.width - exp_w).abs() < 1e-4, "expected width {exp_w}, got {}", info.width);
        assert!(
            (info.height - exp_h).abs() < 1e-4,
            "expected height {exp_h}, got {}",
            info.height
        );

        let mut state = VecAnimPlaybackState::for_asset(&decoded);
        let RenderedVecFrame::Rgba { pixels, .. } =
            render_compiled_frame_fitted(&decoded, 100, 100, 0, 0.0, None, VecAnimFit::Fill, &mut state)
                .expect("Fill render sub-unit SVG")
        else {
            panic!("expected RGBA");
        };
        for (x, y) in [(0, 0), (99, 0), (0, 99), (99, 99), (50, 50)] {
            let idx = (y * 100 + x) * 4;
            assert_eq!(pixels[idx + 3], 255, "sub-unit Fill corner ({x},{y}) must be opaque");
        }
    }
}

// R2-9: Cover fit on extreme 65536x1 and 1x65536 viewBoxes keeps 100% opaque coverage without axis truncation.
#[test]
fn cover_fit_extreme_65536x1_and_1x65536_have_full_opaque_coverage() {
    for (vw, vh, rgba) in [
        (65536.0_f32, 1.0_f32, [255, 0, 0, 255]),
        (1.0_f32, 65536.0_f32, [0, 0, 255, 255]),
    ] {
        let asset = decode_va_bytes(
            &CompiledAsset {
                flags: AssetFlags::default(),
                view_box: [0.0, 0.0, vw, vh],
                width: Some(vw),
                height: Some(vh),
                anim: None,
                payload: IrPayload::Vector(IrScene {
                    gradients: Vec::new(),
                    clip_paths: Vec::new(),
                    masks: Vec::new(),
                    nodes: vec![IrNode::Shape(IrShape {
                        geom: IrGeom::Rect {
                            x: 0.0,
                            y: 0.0,
                            w: vw,
                            h: vh,
                            rx: 0.0,
                            ry: 0.0,
                        },
                        fill: IrPaint::Solid(IrColor::rgba(rgba[0], rgba[1], rgba[2], rgba[3])),
                        fill_opacity: 1.0,
                        fill_rule_evenodd: false,
                        stroke: IrPaint::None,
                        stroke_opacity: 1.0,
                        stroke_width: 0.0,
                        stroke_linecap: IrLineCap::Butt,
                        stroke_linejoin: IrLineJoin::Miter,
                        stroke_miterlimit: 4.0,
                        stroke_dasharray: Vec::new(),
                        stroke_dashoffset: 0.0,
                        paint_order_stroke_first: false,
                        transform: IDENTITY_TRANSFORM,
                        opacity: 1.0,
                        visible: true,
                        clip_id: None,
                        mask_id: None,
                    })],
                    root_children: 0..1,
                    static_pose_time_ms: None,
                    static_overrides: Vec::new(),
                    tracks: Vec::new(),
                }),
            }
            .encode(),
        )
        .expect("VA01 roundtrip extreme aspect");

        let mut state = VecAnimPlaybackState::for_asset(&asset);
        let RenderedVecFrame::Rgba { pixels, .. } =
            render_compiled_frame_fitted(&asset, 512, 512, 0, 0.0, None, VecAnimFit::Cover, &mut state)
                .expect("Cover extreme aspect")
        else {
            panic!("expected RGBA");
        };
        for (x, y) in [(256, 256), (256, 0), (256, 511), (0, 256), (511, 256)] {
            let idx = (y * 512 + x) * 4;
            assert_eq!(
                &pixels[idx..idx + 4],
                &rgba,
                "extreme {vw}x{vh} Cover pixel ({x},{y}) must be fully opaque"
            );
        }
    }
}

// R2-10: Sync `load_asset_from_src` strips `?query` and `#fragment` on `asset:/` URIs while still rejecting traversal.
#[test]
fn sync_asset_uri_strips_query_and_fragment_and_still_rejects_traversal() {
    let dir = tempfile::tempdir().expect("tempdir");
    let anim_dir = dir.path().join("animations");
    std::fs::create_dir_all(&anim_dir).expect("create animations dir");
    let va_bytes = make_sliding_va_bytes(700, [0, 200, 100, 255], true);
    std::fs::write(anim_dir.join("loading.va"), &va_bytes).expect("write loading.va");

    let sys = System::new(Arc::new(Access::all()), None, TrustedPaths::default(), Quotas::default())
        .with_asset_base(Some(nsh_core::image::AssetBase::Directory(dir.path().to_path_buf())));

    let expected = inspect_compiled_asset(
        &load_asset_from_src("asset:/animations/loading.va", true, &sys).expect("plain asset URI"),
    );
    for uri in [
        "asset:/animations/loading.va?v=2",
        "asset:/animations/loading.va#preview",
        "asset:/animations/loading.va?v=2#preview",
        "asset:/animations/loading.va?next=../secret",
    ] {
        let loaded = load_asset_from_src(uri, true, &sys)
            .unwrap_or_else(|e| panic!("expected {uri} to load, got {e:?}"));
        assert_eq!(inspect_compiled_asset(&loaded), expected);
    }

    let err = load_asset_from_src("asset:/../secret.va?v=2#frag", true, &sys)
        .expect_err("traversal in asset path must still be denied");
    assert!(matches!(err, VecAnimError::AccessDenied { .. }));
}

// R2-11: OS `PermissionDenied` maps to `EACCES`, distinct from capability `ERR_ACCESS_DENIED`.
#[test]
fn os_permission_denied_maps_to_eacces_distinct_from_capability_access_denied() {
    // Direct Io(PermissionDenied) mapping must yield EACCES, never ERR_ACCESS_DENIED.
    let io_perm =
        VecAnimError::Io(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "permission denied"));
    assert_eq!(JsError::from(io_perm).code(), Some("EACCES"));

    let temp = tempfile::tempdir().expect("tempdir");
    let va_bytes = make_sliding_va_bytes(400, [255, 0, 0, 255], true);
    let readable_path = temp.path().join("readable.va");
    let locked_path = temp.path().join("locked.va");
    std::fs::write(&readable_path, &va_bytes).expect("write readable.va");
    std::fs::write(&locked_path, &va_bytes).expect("write locked.va");

    let denied_sys = System::new(
        Arc::new(Access {
            declared: Capabilities::default(),
            granted: None,
        }),
        None,
        TrustedPaths::default(),
        Quotas::default(),
    );

    let cap_err = load_asset_from_src(readable_path.to_str().unwrap(), true, &denied_sys)
        .expect_err("capability denial");
    assert_eq!(JsError::from(cap_err).code(), Some(codes::ACCESS_DENIED));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut caps = Capabilities::default();
        caps.fs.read.push(temp.path().to_str().unwrap().to_owned());
        let allowed_sys = System::new(
            Arc::new(Access {
                declared: caps,
                granted: None,
            }),
            None,
            TrustedPaths::default(),
            Quotas::default(),
        );
        std::fs::set_permissions(&locked_path, std::fs::Permissions::from_mode(0o000))
            .expect("chmod 000 locked.va");
        let read_probe = std::fs::read(&locked_path);
        // Only assert OS EACCES when running as a non-root user where chmod 000 actually blocks reads.
        if read_probe.is_err() {
            let os_err = load_asset_from_src(locked_path.to_str().unwrap(), true, &allowed_sys)
                .expect_err("unreadable file must fail with OS error");
            assert_eq!(JsError::from(os_err).code(), Some("EACCES"));
        }
        let _ = std::fs::set_permissions(&locked_path, std::fs::Permissions::from_mode(0o644));
    }
}

// R2-12: Rigged simulation sub-steps dt_secs > 0.1s so high playback speeds do not lose time.
#[cfg(feature = "compiler")]
#[test]
fn rigged_high_speed_substepping_matches_accumulated_steps() {
    let rig_json = r##"{
      "nodes": [
        { "name": "dot", "layer": "dot" }
      ],
      "params": [
        {
          "name": "Breath",
          "is_2d": false,
          "min": [-1.0, 0.0],
          "max": [1.0, 0.0],
          "default": [0.0, 0.0],
          "axis_x": [-1.0, 1.0],
          "bindings": [
            { "node": "dot", "target": "transform.t.y", "scalars": [-30.0, 30.0] }
          ]
        }
      ]
    }"##;
    let dot_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="100" height="100"><rect x="40" y="40" width="20" height="20" fill="#2563eb"/></svg>"##;
    let rigged = vecanim_compiler::compile_vector_rig(
        &[("dot", dot_svg)],
        [0.0, 0.0, 100.0, 100.0],
        rig_json,
        vecanim_compiler::rig::RigCompileOptions::default(),
    )
    .expect("compile Breath rig");

    let mut state_single = VecAnimPlaybackState::for_asset(&rigged);
    let RenderedVecFrame::Rgba {
        pixels: px_single, ..
    } = render_compiled_frame(&rigged, 100, 100, 0, 0.2, None, &mut state_single).expect("single dt=0.2")
    else {
        panic!("expected RGBA");
    };

    let mut state_two = VecAnimPlaybackState::for_asset(&rigged);
    render_compiled_frame(&rigged, 100, 100, 0, 0.1, None, &mut state_two).expect("step 1 dt=0.1");
    let RenderedVecFrame::Rgba { pixels: px_two, .. } =
        render_compiled_frame(&rigged, 100, 100, 0, 0.1, None, &mut state_two).expect("step 2 dt=0.1")
    else {
        panic!("expected RGBA");
    };

    let wave_single = state_single
        .rig_runtime
        .as_ref()
        .expect("rig runtime")
        .controllers
        .breath_wave;
    let wave_two = state_two
        .rig_runtime
        .as_ref()
        .expect("rig runtime")
        .controllers
        .breath_wave;
    assert!(
        (wave_single - wave_two).abs() < 1e-6,
        "dt=0.2 substepping must match 2x0.1: single={wave_single}, two={wave_two}"
    );
    assert_eq!(px_single, px_two, "rendered pixels for dt=0.2 must match 2x0.1");
}

// R2-13: Idle (paused, static, speed=0, fixed progress, completed) VecAnim releases frame requests (`Core::wants_frame() == false`).
struct WantsFrameTestApp;

impl Component for WantsFrameTestApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let mode = signal("paused".to_owned());
        let playing_prop = signal(false);
        let speed_prop = signal(1.0_f32);
        let progress_prop = signal(None::<f32>);
        let loop_prop = signal(false);
        let va = signal(Some(make_sliding_va_bytes(100, [255, 0, 0, 255], false)));
        let last_t = signal(0u32);

        let static_va = CompiledAsset {
            flags: AssetFlags::default(),
            view_box: [0.0, 0.0, 24.0, 24.0],
            width: Some(24.0),
            height: Some(24.0),
            anim: None,
            payload: IrPayload::BakedFrames {
                static_svg: r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="8" fill="#000"/></svg>"##.to_owned(),
                anim_frames: Vec::new(),
            },
        }
        .encode();

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("mode={},t={}", mode.get(), last_t.get())))
            .child(
                view()
                    .on_press(move || {
                        mode.set("play".to_owned());
                        speed_prop.set(1.0);
                        progress_prop.set(None);
                        loop_prop.set(false);
                        playing_prop.set(true);
                    })
                    .child(text("ModePlay")),
            )
            .child(
                view()
                    .on_press(move || {
                        mode.set("paused".to_owned());
                        playing_prop.set(false);
                    })
                    .child(text("ModePause")),
            )
            .child(
                view()
                    .on_press(move || {
                        mode.set("zero_speed".to_owned());
                        speed_prop.set(0.0);
                        playing_prop.set(true);
                    })
                    .child(text("ModeZeroSpeed")),
            )
            .child(
                view()
                    .on_press(move || {
                        mode.set("progress".to_owned());
                        speed_prop.set(1.0);
                        progress_prop.set(Some(0.5));
                        playing_prop.set(true);
                    })
                    .child(text("ModeProgress")),
            )
            .child(
                view()
                    .on_press(move || {
                        mode.set("static".to_owned());
                        speed_prop.set(1.0);
                        progress_prop.set(None);
                        va.set(Some(static_va.clone()));
                        playing_prop.set(true);
                    })
                    .child(text("ModeStatic")),
            )
            .child(
                vec_anim()
                    .va_bytes(move || va.get())
                    .playing(move || playing_prop.get())
                    .autoplay(false)
                    .speed(move || speed_prop.get())
                    .progress(move || progress_prop.get())
                    .loop_playback(move || loop_prop.get())
                    .render_width(Some(32))
                    .render_height(Some(32))
                    .w(px(32.0))
                    .h(px(32.0))
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev {
                            last_t.set(*time_ms);
                        }
                    }),
            )
    }
}

#[test]
fn core_wants_frame_is_false_when_idle_and_resumes_without_counting_paused_time() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _guard = clock.enter();

    let mut core = Core::new(ApproxTextEngine, size(px(300.0), px(300.0)));
    core.mount_root(&Root::new::<WantsFrameTestApp>(|| ()));
    let _ = core.commit();
    core.run_component_tasks();
    let _ = core.commit();

    // 1. Paused initially -> must NOT want a frame.
    assert!(!core.wants_frame(), "paused VecAnim must not request frames");

    // 2. Test static, zero-speed, fixed-progress, play->pause->resume, and completion via real Core.
    let find_button = |batch_items: &[MountItem], label: &str| -> Option<nsh_core::NodeId> {
        let mut text_nodes = std::collections::HashMap::new();
        let mut parents = std::collections::HashMap::new();
        for item in batch_items {
            match item {
                MountItem::Text { id, text, .. } => {
                    text_nodes.insert(*id, text.visible_text().into_owned());
                },
                MountItem::Insert { parent, child, .. } => {
                    parents.insert(*child, *parent);
                },
                _ => {},
            }
        }
        text_nodes
            .into_iter()
            .find(|(_, t)| t == label)
            .and_then(|(id, _)| parents.get(&id).copied())
    };

    // Remount fresh Core with captured initial batch to click real buttons on Core directly.
    let mut core = Core::new(ApproxTextEngine, size(px(300.0), px(300.0)));
    core.mount_root(&Root::new::<WantsFrameTestApp>(|| ()));
    let initial_batch = core.commit().expect("initial commit");
    core.run_component_tasks();
    let _ = core.commit();
    assert!(!core.wants_frame(), "paused VecAnim must not request frames");

    let press = |core: &mut Core<ApproxTextEngine>, label: &str| {
        let id = find_button(&initial_batch.items, label).expect("button id");
        assert!(core.component_event(id, nsh_core::EventKind::Press, &nsh_core::EventPayload::None));
        core.run_component_tasks();
        let _ = core.commit();
    };

    // Zero speed -> wants_frame == false.
    press(&mut core, "ModeZeroSpeed");
    assert!(!core.wants_frame(), "speed=0 VecAnim must not request frames");

    // Controlled progress -> wants_frame == false.
    press(&mut core, "ModeProgress");
    assert!(!core.wants_frame(), "controlled progress VecAnim must not request frames");

    // Active play -> wants_frame == true.
    press(&mut core, "ModePlay");
    assert!(core.wants_frame(), "playing VecAnim must request frames");

    // Deliver 1 frame (16ms), then pause, advance clock by 5000ms while paused, then resume!
    clock.advance_to(clock.now() + Duration::from_millis(16));
    core.run_frame(clock.now());
    core.run_component_tasks();
    let _ = core.commit();
    assert!(core.wants_frame(), "still playing at 16ms/100ms");

    press(&mut core, "ModePause");
    assert!(!core.wants_frame(), "paused VecAnim must cancel pending frame request");

    // Advance clock 5 seconds while paused: paused duration must NOT be counted on resume!
    clock.advance_to(clock.now() + Duration::from_secs(5));
    press(&mut core, "ModePlay");
    assert!(core.wants_frame(), "resumed VecAnim must request frames again");

    // Deliver one 16ms frame after resume -> total played time is ~32ms (< 100ms), NOT completed!
    clock.advance_to(clock.now() + Duration::from_millis(16));
    core.run_frame(clock.now());
    core.run_component_tasks();
    let _ = core.commit();
    assert!(
        core.wants_frame(),
        "paused 5s gap must not have been counted into playback completion"
    );

    // Advance remaining frames to complete the 100ms non-looping animation -> wants_frame == false!
    for _ in 0..10 {
        if !core.wants_frame() {
            break;
        }
        clock.advance_to(clock.now() + Duration::from_millis(16));
        core.run_frame(clock.now());
        core.run_component_tasks();
        let _ = core.commit();
    }
    assert!(!core.wants_frame(), "completed non-looping VecAnim must stop requesting frames");

    // Static asset with playing=true -> wants_frame == false.
    press(&mut core, "ModeStatic");
    assert!(!core.wants_frame(), "static VecAnim must not request frames");
}

// ============================================================================
// Regression tests for Round 3 findings (zero mocks)
// ============================================================================

// R3-1: Explicit RGBA pixel/byte budget rejects huge dimensions with EINVAL before allocation or Rig stepping.
#[test]
fn rgba_budget_rejects_oversized_dimensions_without_allocating_or_stepping_rig() {
    let va_bytes = make_sliding_va_bytes(500, [255, 0, 0, 255], true);

    let huge_err =
        VecAnimCompiler::render_frame_rgba(va_bytes.clone(), 1_000_000_000, 1_000_000_000, Some(0))
            .expect_err("1e9 x 1e9 must fail with EINVAL without aborting");
    assert_eq!(huge_err.code(), Some("EINVAL"));

    let over_budget_err = VecAnimCompiler::render_frame_rgba(va_bytes.clone(), 4097, 4097, Some(0))
        .expect_err("4097x4097 exceeds 4096x4096 pixel budget");
    assert_eq!(over_budget_err.code(), Some("EINVAL"));

    let ok_pixels = VecAnimCompiler::render_frame_rgba(va_bytes, 256, 256, Some(0))
        .expect("256x256 must succeed within budget");
    assert_eq!(ok_pixels.len(), 256 * 256 * 4);

    #[cfg(feature = "compiler")]
    {
        let rig_json = r##"{
          "nodes": [{ "name": "dot", "layer": "dot" }],
          "params": [{
            "name": "Breath",
            "is_2d": false,
            "min": [-1.0, 0.0],
            "max": [1.0, 0.0],
            "default": [0.0, 0.0],
            "axis_x": [-1.0, 1.0],
            "bindings": [{ "node": "dot", "target": "transform.t.y", "scalars": [-30.0, 30.0] }]
          }]
        }"##;
        let dot_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="100" height="100"><rect x="40" y="40" width="20" height="20" fill="#2563eb"/></svg>"##;
        let rigged = vecanim_compiler::compile_vector_rig(
            &[("dot", dot_svg)],
            [0.0, 0.0, 100.0, 100.0],
            rig_json,
            vecanim_compiler::rig::RigCompileOptions::default(),
        )
        .expect("compile Breath rig");
        let mut state = VecAnimPlaybackState::for_asset(&rigged);
        let initial_wave = state
            .rig_runtime
            .as_ref()
            .expect("rig runtime")
            .controllers
            .breath_wave;
        let err =
            render_compiled_frame_fitted(&rigged, 4097, 4097, 0, 0.5, None, VecAnimFit::Contain, &mut state)
                .expect_err("oversized rig render must fail");
        assert!(matches!(err, VecAnimError::InvalidInput(_)));
        let after_wave = state
            .rig_runtime
            .as_ref()
            .expect("rig runtime")
            .controllers
            .breath_wave;
        assert_eq!(
            after_wave, initial_wave,
            "rejected oversized rig render must not advance rig simulation state"
        );
    }
}

// R3-3: In-flight async `asset:/` seeks (`go_to_and_stop`, `seek`, `go_to_and_play`) apply once duration is known.
struct InFlightSeekApp;

impl Component for InFlightSeekApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let anim_ref = component_ref::<VecAnim>();
        let ready = signal(false);
        let frames = signal(0u32);
        let last_t = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || {
                format!("ready={},frames={},t={}", ready.get(), frames.get(), last_t.get())
            }))
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.go_to_and_stop(500.0);
                        }
                    })
                    .child(text("GoToStop500")),
            )
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.seek(0.75);
                        }
                    })
                    .child(text("Seek075")),
            )
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.go_to_and_play(500.0);
                        }
                    })
                    .child(text("GoToPlay500")),
            )
            .child(
                vec_anim()
                    .component_ref(&anim_ref)
                    .src(Some("asset:/delayed.va".to_owned()))
                    .autoplay(false)
                    .playing(false)
                    .loop_playback(false)
                    .render_width(Some(32))
                    .render_height(Some(32))
                    .w(px(32.0))
                    .h(px(32.0))
                    .on_ready(move |_: &VecAnimEvent| ready.set(true))
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev {
                            frames.update(|c| *c = c.saturating_add(1));
                            last_t.set(*time_ms);
                        }
                    }),
            )
    }
}

#[test]
fn headless_async_asset_load_applies_in_flight_seeks_once_duration_is_known() {
    let dir = tempfile::tempdir().expect("tempdir");
    let va_bytes = make_sliding_va_bytes(1000, [255, 0, 0, 255], false);
    std::fs::write(dir.path().join("delayed.va"), &va_bytes).expect("write delayed.va");
    let decoded = decode_va_bytes(&va_bytes).expect("decode sliding VA01");
    let expected_500 = render_compiled_frame_rgba(&decoded, 32, 32, 500, None).expect("render 500ms");
    let expected_750 = render_compiled_frame_rgba(&decoded, 32, 32, 750, None).expect("render 750ms");
    let expected_0 = render_compiled_frame_rgba(&decoded, 32, 32, 0, None).expect("render 0ms");
    assert_ne!(expected_500, expected_0);
    assert_ne!(expected_750, expected_0);

    let run_case = |button_label: &'static str| {
        let gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
        let mut cfg = EngineConfig::new(nsh_testing::windowed_root::<InFlightSeekApp>());
        cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH);
        cfg.assets = Some(Arc::new(GatedAssets {
            dir: dir.path().to_path_buf(),
            state: Arc::clone(&gate),
        }));
        let mut app = nsh_testing::Headless::start(cfg).expect("start in-flight seek app");
        let latest_rgba = capture_latest_rgba(&mut app);
        app.wait_for("ready=false,frames=0,t=0").expect("initial mount");
        {
            let (lock, cv) = &*gate;
            let mut g = lock.lock().unwrap();
            while !g.0 {
                g = cv.wait(g).unwrap();
            }
        }
        app.press(button_label).expect("issue seek while fetch in flight");
        {
            let (lock, cv) = &*gate;
            let mut g = lock.lock().unwrap();
            g.1 = true;
            cv.notify_all();
        }
        (app, latest_rgba)
    };

    // Case 1: go_to_and_stop(500.0) in flight -> renders 500ms and stays stopped.
    let (mut app1, rgba1) = run_case("GoToStop500");
    app1.wait_for("ready=true,frames=0,t=0").expect("Ready arrived");
    let frame1 = rgba1.lock().unwrap().clone().expect("frame at 500ms");
    assert_eq!(frame1.2, expected_500, "go_to_and_stop(500) must render 500ms frame");
    app1.wait(Duration::from_millis(300)).expect("wait while stopped");
    app1.wait_for("ready=true,frames=0,t=0")
        .expect("must remain stopped");
    assert_eq!(rgba1.lock().unwrap().clone().unwrap().2, expected_500);

    // Case 2: seek(0.75) in flight -> renders 750ms.
    let (mut app2, rgba2) = run_case("Seek075");
    app2.wait_for("ready=true,frames=0,t=0").expect("Ready arrived");
    let frame2 = rgba2.lock().unwrap().clone().expect("frame at 750ms");
    assert_eq!(frame2.2, expected_750, "seek(0.75) must render 750ms frame");

    // Case 3: go_to_and_play(500.0) in flight -> starts playing from 500ms forward.
    let (mut app3, _rgba3) = run_case("GoToPlay500");
    app3.wait_until("plays past 600ms", Duration::from_secs(2), |screen| {
        screen.texts().iter().any(|s| {
            s.strip_prefix("ready=true,")
                .and_then(|rest| rest.rsplit_once("t="))
                .and_then(|(_, n)| n.parse::<u32>().ok())
                .is_some_and(|t| t >= 600)
        })
    })
    .expect("go_to_and_play(500) in flight must resume playing from 500ms");
}

// R3-4: Synchronous source swap while `should_tick` stays true re-seeds `last_tick`.
struct SyncSourceSwapTickApp;

impl Component for SyncSourceSwapTickApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let va = signal(Some(make_sliding_va_bytes(1000, [255, 0, 0, 255], false)));
        let short_va = make_sliding_va_bytes(50, [0, 0, 255, 255], false);
        let last_t = signal(0u32);
        let completes = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("t={},done={}", last_t.get(), completes.get())))
            .child(
                view()
                    .on_press(move || {
                        last_t.set(0);
                        va.set(Some(short_va.clone()));
                    })
                    .child(text("SwapShort")),
            )
            .child(
                vec_anim()
                    .va_bytes(move || va.get())
                    .playing(true)
                    .autoplay(true)
                    .loop_playback(false)
                    .render_width(Some(32))
                    .render_height(Some(32))
                    .w(px(32.0))
                    .h(px(32.0))
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev {
                            last_t.set(*time_ms);
                        }
                    })
                    .on_complete(move || {
                        completes.update(|c| *c = c.saturating_add(1));
                    }),
            )
    }
}

#[test]
fn core_synchronous_source_swap_reseeds_last_tick_without_leaking_elapsed_gap() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _guard = clock.enter();

    let mut core = Core::new(ApproxTextEngine, size(px(300.0), px(300.0)));
    core.mount_root(&Root::new::<SyncSourceSwapTickApp>(|| ()));
    let initial_batch = core.commit().expect("initial commit");
    core.run_component_tasks();
    let _ = core.commit();
    assert!(core.wants_frame(), "initial 1000ms animation must be playing");

    let mut text_nodes = std::collections::HashMap::new();
    let mut parents = std::collections::HashMap::new();
    for item in &initial_batch.items {
        match item {
            MountItem::Text { id, text, .. } => {
                text_nodes.insert(*id, text.visible_text().into_owned());
            },
            MountItem::Insert { parent, child, .. } => {
                parents.insert(*child, *parent);
            },
            _ => {},
        }
    }
    let swap_btn = text_nodes
        .iter()
        .find(|(_, t)| t.as_str() == "SwapShort")
        .and_then(|(id, _)| parents.get(id).copied())
        .expect("SwapShort button id");
    let status_text_id = text_nodes
        .iter()
        .find(|(_, t)| t.starts_with("t="))
        .map(|(id, _)| *id)
        .expect("status text id");

    // Deliver 1 frame (16ms) for the 1000ms source.
    clock.advance_to(clock.now() + Duration::from_millis(16));
    core.run_frame(clock.now());
    core.run_component_tasks();
    let _ = core.commit();

    // Advance clock 80ms WITHOUT delivering a frame, then synchronously swap to the 50ms source!
    clock.advance_to(clock.now() + Duration::from_millis(80));
    assert!(core.component_event(swap_btn, nsh_core::EventKind::Press, &nsh_core::EventPayload::None));
    core.run_component_tasks();
    let _ = core.commit();
    assert!(core.wants_frame(), "swapped 50ms animation must be playing");

    // Advance 16ms and deliver 1 frame: only ~16ms (not 80+16=96ms) may be charged to the new source.
    clock.advance_to(clock.now() + Duration::from_millis(16));
    core.run_frame(clock.now());
    core.run_component_tasks();
    let batch = core.commit().expect("commit after 16ms frame");
    let latest_status = batch
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if *id == status_text_id => {
                Some(text.visible_text().into_owned())
            },
            _ => None,
        })
        .expect("updated status text");
    assert_eq!(
        latest_status, "t=16,done=0",
        "source swap must re-seed last_tick and not leak the pre-swap 80ms gap: got {latest_status}"
    );
    assert!(core.wants_frame(), "50ms animation at 16ms must still be playing");
}

// R3-5: High-speed 64x Rig substepping preserves full dt, and paused fit toggles or source swaps never step/leak Rig dt.
#[cfg(feature = "compiler")]
fn make_breath_rig_va_bytes_with_color(fill_hex: &str) -> Vec<u8> {
    let rig_json = r##"{
      "nodes": [{ "name": "dot", "layer": "dot" }],
      "params": [{
        "name": "Breath",
        "is_2d": false,
        "min": [-1.0, 0.0],
        "max": [1.0, 0.0],
        "default": [0.0, 0.0],
        "axis_x": [-1.0, 1.0],
        "bindings": [{ "node": "dot", "target": "transform.t.y", "scalars": [-30.0, 30.0] }]
      }]
    }"##;
    let dot_svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="100" height="100"><rect x="40" y="40" width="20" height="20" fill="{fill_hex}"/></svg>"##
    );
    vecanim_compiler::compile_vector_rig(
        &[("dot", dot_svg.as_str())],
        [0.0, 0.0, 100.0, 100.0],
        rig_json,
        vecanim_compiler::rig::RigCompileOptions::default(),
    )
    .expect("compile Breath rig")
    .encode()
}

#[cfg(feature = "compiler")]
fn make_breath_rig_va_bytes() -> Vec<u8> {
    make_breath_rig_va_bytes_with_color("#2563eb")
}

#[cfg(feature = "compiler")]
struct RigFitAndSwapApp;

#[cfg(feature = "compiler")]
impl Component for RigFitAndSwapApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let rig_bytes = make_breath_rig_va_bytes_with_color("#2563eb");
        let rig_bytes_2 = make_breath_rig_va_bytes_with_color("#16a34a");
        let va = signal(Some(rig_bytes));
        let playing_prop = signal(true);
        let fit_prop = signal(VecAnimFit::Contain);
        let status = signal("init".to_owned());

        view()
            .size_full()
            .flex_col()
            .child(text(move || status.get()))
            .child(
                view()
                    .on_press(move || {
                        playing_prop.set(false);
                        status.set("paused".to_owned());
                    })
                    .child(text("PauseRig")),
            )
            .child(
                view()
                    .on_press(move || {
                        fit_prop.set(VecAnimFit::Cover);
                        status.set("fit_cover".to_owned());
                    })
                    .child(text("FitCover")),
            )
            .child(
                view()
                    .on_press(move || {
                        fit_prop.set(VecAnimFit::Contain);
                        status.set("fit_contain".to_owned());
                    })
                    .child(text("FitContain")),
            )
            .child(
                view()
                    .on_press(move || {
                        va.set(Some(rig_bytes_2.clone()));
                        status.set("swapped".to_owned());
                    })
                    .child(text("SwapRig")),
            )
            .child(
                vec_anim()
                    .va_bytes(move || va.get())
                    .playing(move || playing_prop.get())
                    .autoplay(true)
                    .speed(64.0)
                    .fit(move || fit_prop.get())
                    .render_width(Some(64))
                    .render_height(Some(64))
                    .w(px(64.0))
                    .h(px(64.0)),
            )
    }
}

#[cfg(feature = "compiler")]
#[test]
fn rigged_high_speed_64x_substepping_and_idle_fit_change_or_source_swap() {
    let rig_bytes = make_breath_rig_va_bytes();
    let rigged = decode_va_bytes(&rig_bytes).expect("decode Breath rig");
    let rigged_2 =
        decode_va_bytes(&make_breath_rig_va_bytes_with_color("#16a34a")).expect("decode green Breath rig");

    // 1. Single call dt=3.2s (speed=64 at 50ms frame) matches 32 x 0.1s substeps with zero lost time.
    let mut state_single = VecAnimPlaybackState::for_asset(&rigged);
    let RenderedVecFrame::Rgba {
        pixels: px_single, ..
    } = render_compiled_frame(&rigged, 64, 64, 0, 3.2, None, &mut state_single).expect("single dt=3.2")
    else {
        panic!("expected RGBA");
    };
    let mut state_many = VecAnimPlaybackState::for_asset(&rigged);
    for _ in 0..31 {
        render_compiled_frame(&rigged, 64, 64, 0, 0.1, None, &mut state_many).expect("substep 0.1");
    }
    let RenderedVecFrame::Rgba { pixels: px_many, .. } =
        render_compiled_frame(&rigged, 64, 64, 0, 0.1, None, &mut state_many).expect("final substep 0.1")
    else {
        panic!("expected RGBA");
    };
    let w_single = state_single.rig_runtime.as_ref().unwrap().controllers.breath_wave;
    let w_many = state_many.rig_runtime.as_ref().unwrap().controllers.breath_wave;
    assert!(
        (w_single - w_many).abs() < 1e-5,
        "dt=3.2s must not drop simulation time past 16 substeps: single={w_single}, many={w_many}"
    );
    assert_eq!(px_single, px_many);

    // Reference initial frames at dt=0.0 for brand-new Rig playback states.
    let mut fresh_state_1 = VecAnimPlaybackState::for_asset(&rigged);
    let RenderedVecFrame::Rgba {
        pixels: fresh_px_1, ..
    } = render_compiled_frame(&rigged, 64, 64, 0, 0.0, None, &mut fresh_state_1).expect("fresh rig 1 frame")
    else {
        panic!("expected RGBA");
    };
    let mut fresh_state_2 = VecAnimPlaybackState::for_asset(&rigged_2);
    let RenderedVecFrame::Rgba {
        pixels: fresh_px_2, ..
    } = render_compiled_frame(&rigged_2, 64, 64, 0, 0.0, None, &mut fresh_state_2)
        .expect("fresh rig 2 frame")
    else {
        panic!("expected RGBA");
    };

    // 2. Headless E2E: play at 64x, pause, toggle fit Contain->Cover->Contain (must NOT step Rig), swap rig (fresh pose).
    let mut cfg = EngineConfig::new(nsh_testing::windowed_root::<RigFitAndSwapApp>());
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let mut app = nsh_testing::Headless::start(cfg).expect("start rig fit/swap app");
    let latest_rgba = capture_latest_rgba(&mut app);

    app.wait_for("init").expect("mounted rig app");
    app.wait(Duration::from_millis(80)).expect("advance rig at 64x");
    app.press("PauseRig").expect("pause rig");
    app.wait_for("paused").expect("rig paused");
    let paused_px = latest_rgba.lock().unwrap().clone().expect("paused frame").2;
    assert_ne!(
        paused_px, fresh_px_1,
        "playing Breath rig at 64x must advance pose away from initial dt=0 pose"
    );

    app.press("FitCover").expect("switch fit to Cover while paused");
    app.wait_for("fit_cover").expect("fit Cover applied");
    app.press("FitContain")
        .expect("switch fit back to Contain while paused");
    app.wait_for("fit_contain").expect("fit Contain applied");
    let after_fit_px = latest_rgba.lock().unwrap().clone().expect("after fit toggle").2;
    assert_eq!(after_fit_px, paused_px, "changing fit while paused must not advance Rig pose");

    app.press("SwapRig").expect("swap to fresh rig source");
    app.wait_for("swapped").expect("rig swapped");
    let swapped_px = latest_rgba.lock().unwrap().clone().expect("swapped frame").2;
    assert_eq!(
        swapped_px, fresh_px_2,
        "swapping to a new Rig source must start from a fresh pose with zero leaked dt"
    );
}

// R3-6: `VecAnimFit::Fill` on extreme 65536x1 and 1x65536 Vector assets renders 100% opaque without sub-pixel collapse.
#[test]
fn fill_fit_extreme_65536x1_and_1x65536_vector_scenes_render_100_percent_opaque() {
    for (vw, vh, rgba) in [
        (65536.0_f32, 1.0_f32, [255, 0, 0, 255]),
        (1.0_f32, 65536.0_f32, [0, 0, 255, 255]),
    ] {
        let asset = decode_va_bytes(
            &CompiledAsset {
                flags: AssetFlags::default(),
                view_box: [0.0, 0.0, vw, vh],
                width: Some(vw),
                height: Some(vh),
                anim: None,
                payload: IrPayload::Vector(IrScene {
                    gradients: Vec::new(),
                    clip_paths: Vec::new(),
                    masks: Vec::new(),
                    nodes: vec![IrNode::Shape(IrShape {
                        geom: IrGeom::Rect {
                            x: 0.0,
                            y: 0.0,
                            w: vw,
                            h: vh,
                            rx: 0.0,
                            ry: 0.0,
                        },
                        fill: IrPaint::Solid(IrColor::rgba(rgba[0], rgba[1], rgba[2], rgba[3])),
                        fill_opacity: 1.0,
                        fill_rule_evenodd: false,
                        stroke: IrPaint::None,
                        stroke_opacity: 1.0,
                        stroke_width: 0.0,
                        stroke_linecap: IrLineCap::Butt,
                        stroke_linejoin: IrLineJoin::Miter,
                        stroke_miterlimit: 4.0,
                        stroke_dasharray: Vec::new(),
                        stroke_dashoffset: 0.0,
                        paint_order_stroke_first: false,
                        transform: IDENTITY_TRANSFORM,
                        opacity: 1.0,
                        visible: true,
                        clip_id: None,
                        mask_id: None,
                    })],
                    root_children: 0..1,
                    static_pose_time_ms: None,
                    static_overrides: Vec::new(),
                    tracks: Vec::new(),
                }),
            }
            .encode(),
        )
        .expect("VA01 roundtrip extreme Fill");

        let mut state = VecAnimPlaybackState::for_asset(&asset);
        let RenderedVecFrame::Rgba {
            width,
            height,
            pixels,
        } = render_compiled_frame_fitted(&asset, 64, 64, 0, 0.0, None, VecAnimFit::Fill, &mut state)
            .expect("Fill extreme aspect")
        else {
            panic!("expected RGBA");
        };
        assert_eq!((width, height), (64, 64));
        assert!(
            pixels.as_chunks::<4>().0.iter().all(|px| *px == rgba),
            "every pixel of {vw}x{vh} Fill into 64x64 must equal {rgba:?}"
        );
    }
}

// R3-7: `IntroLoop` with `loop_steady_offset_ms > intro_ms` keeps logical time within `0..duration_ms` and samples steady offset.
fn make_intro_loop_offset_baked_va_bytes() -> Vec<u8> {
    let header = IrAnimHeader {
        spec: AnimationSpec::new(
            PlaybackMode::IntroLoop {
                intro_ms: 200.0,
                loop_ms: 400.0,
                intro_frames: 2,
            },
            6,
        ),
        loop_steady_offset_ms: 1000,
        rest_anchor: RestAnchor::Start,
        bleed_fraction: 0.0,
    };
    let frames = [
        (0u32, "#aa0001"),
        (100u32, "#aa0002"),
        (1000u32, "#00bb01"),
        (1100u32, "#00bb02"),
        (1200u32, "#00bb03"),
        (1300u32, "#00bb04"),
    ];
    let anim_frames: Vec<(u32, String)> = frames
        .iter()
        .map(|(t, c)| {
            (
                *t,
                format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10" fill="{c}"/></svg>"##),
            )
        })
        .collect();
    let mut flags = AssetFlags::default();
    flags.insert(AssetFlags::ANIMATED);
    flags.insert(AssetFlags::LOOPS);
    CompiledAsset {
        flags,
        view_box: [0.0, 0.0, 10.0, 10.0],
        width: Some(10.0),
        height: Some(10.0),
        anim: Some(header),
        payload: IrPayload::BakedFrames {
            static_svg: anim_frames[0].1.clone(),
            anim_frames,
        },
    }
    .encode()
}

struct IntroLoopOffsetApp;

impl Component for IntroLoopOffsetApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let anim_ref = component_ref::<VecAnim>();
        let loop_prop = signal(true);
        let max_t = signal(0u32);
        let completes = signal(0u32);
        let mode = signal("loop".to_owned());

        view()
            .size_full()
            .flex_col()
            .child(text(move || {
                format!("mode={},max_t={},done={}", mode.get(), max_t.get(), completes.get())
            }))
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.pause();
                            api.seek_ms(300);
                        }
                        mode.set("seek300".to_owned());
                    })
                    .child(text("Seek300")),
            )
            .child(
                view()
                    .on_press(move || {
                        loop_prop.set(false);
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.go_to_and_play(0.0);
                        }
                        mode.set("once".to_owned());
                    })
                    .child(text("PlayOnce")),
            )
            .child(
                vec_anim()
                    .component_ref(&anim_ref)
                    .va_bytes(Some(make_intro_loop_offset_baked_va_bytes()))
                    .loop_playback(move || loop_prop.get())
                    .render_width(Some(32))
                    .render_height(Some(32))
                    .w(px(32.0))
                    .h(px(32.0))
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev {
                            max_t.update(|m| *m = (*m).max(*time_ms));
                        }
                    })
                    .on_complete(move || {
                        completes.update(|c| *c = c.saturating_add(1));
                    }),
            )
    }
}

#[test]
fn headless_intro_loop_with_large_steady_offset_keeps_logical_time_in_duration_and_samples_steady_frames() {
    let va_bytes = make_intro_loop_offset_baked_va_bytes();
    let decoded = decode_va_bytes(&va_bytes).expect("decode IntroLoop VA01");
    assert_eq!(inspect_compiled_asset(&decoded).duration_ms, 600);

    let mut cfg = EngineConfig::new(nsh_testing::windowed_root::<IntroLoopOffsetApp>());
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let mut app = nsh_testing::Headless::start(cfg).expect("start IntroLoop offset app");

    let latest_svg: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let svg_sink = Arc::clone(&latest_svg);
    app.observe(move |_, batch| {
        for item in &batch.items {
            if let MountItem::Image {
                source: Some(source), ..
            } = item
                && let Some(data) = &source.data
                && let Ok(text) = std::str::from_utf8(data.bytes())
                && text.contains("<svg")
            {
                *svg_sink.lock().unwrap() = Some(text.to_owned());
            }
        }
    });

    // Advance 1200ms while looping: logical time must NEVER exceed 600ms, and steady state must emit #00bb.. frames.
    app.wait(Duration::from_millis(1200))
        .expect("advance 1200ms in IntroLoop");
    app.wait_until("max_t bounded below 600", Duration::from_secs(1), |screen| {
        screen.texts().iter().any(|s| {
            s.strip_prefix("mode=loop,max_t=")
                .and_then(|rest| rest.strip_suffix(",done=0"))
                .and_then(|n| n.parse::<u32>().ok())
                .is_some_and(|t| (200..600).contains(&t))
        })
    })
    .expect("logical time_ms must stay within 0..600 during IntroLoop steady cycling");
    let steady_svg = latest_svg.lock().unwrap().clone().expect("steady SVG");
    assert!(
        steady_svg.contains("#00bb"),
        "expected steady-offset frame (#00bb..), got {steady_svg}"
    );

    // Seek to logical 300ms (= intro 200ms + 100ms steady) -> must sample 1100ms (#00bb02).
    app.press("Seek300").expect("pause and seek to 300ms");
    app.wait_until("seek300 applied", Duration::from_secs(1), |screen| {
        screen.texts().iter().any(|s| s.starts_with("mode=seek300,"))
    })
    .expect("seek300 applied");
    let seek_svg = latest_svg.lock().unwrap().clone().expect("seek300 SVG");
    assert!(
        seek_svg.contains("#00bb02"),
        "logical seek_ms(300) must sample steady offset 1100ms (#00bb02), got {seek_svg}"
    );

    // Non-looping run completes at 600ms and fires Complete once.
    app.press("PlayOnce").expect("play non-looping once");
    app.wait(Duration::from_millis(700))
        .expect("complete IntroLoop once");
    app.wait_for("mode=once,max_t=600,done=1")
        .expect("non-looping IntroLoop must complete at 600ms");
}

// R3-8: `PlaybackMode::OneShot { reset_on_end: true }` resets displayed frame to t=0 while `false` holds end frame.
fn make_oneshot_sliding_va_bytes(reset_on_end: bool) -> Vec<u8> {
    let mut asset = decode_va_bytes(&make_sliding_va_bytes(100, [255, 0, 0, 255], false))
        .expect("decode sliding OneShot VA01");
    if let Some(anim) = asset.anim.as_mut() {
        anim.spec.mode = PlaybackMode::OneShot {
            duration_ms: 100.0,
            reset_on_end,
        };
    }
    asset.encode()
}

struct OneShotResetTrueApp;

impl Component for OneShotResetTrueApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let completes = signal(0u32);
        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("done={}", completes.get())))
            .child(
                vec_anim()
                    .va_bytes(Some(make_oneshot_sliding_va_bytes(true)))
                    .loop_playback(false)
                    .render_width(Some(100))
                    .render_height(Some(100))
                    .w(px(100.0))
                    .h(px(100.0))
                    .on_complete(move || {
                        completes.update(|c| *c = c.saturating_add(1));
                    }),
            )
    }
}

struct OneShotResetFalseApp;

impl Component for OneShotResetFalseApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let completes = signal(0u32);
        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("done={}", completes.get())))
            .child(
                vec_anim()
                    .va_bytes(Some(make_oneshot_sliding_va_bytes(false)))
                    .loop_playback(false)
                    .render_width(Some(100))
                    .render_height(Some(100))
                    .w(px(100.0))
                    .h(px(100.0))
                    .on_complete(move || {
                        completes.update(|c| *c = c.saturating_add(1));
                    }),
            )
    }
}

#[test]
fn headless_oneshot_reset_on_end_resets_to_zero_while_false_holds_end_frame() {
    let va_reset = make_oneshot_sliding_va_bytes(true);
    let decoded = decode_va_bytes(&va_reset).expect("decode OneShot VA01");
    let px_start = render_compiled_frame_rgba(&decoded, 100, 100, 0, None).expect("render t=0");
    let px_end = render_compiled_frame_rgba(&decoded, 100, 100, 100, None).expect("render t=100");
    assert_ne!(px_start, px_end);

    let mut cfg_true = EngineConfig::new(nsh_testing::windowed_root::<OneShotResetTrueApp>());
    cfg_true.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let mut app_true = nsh_testing::Headless::start(cfg_true).expect("start OneShot reset=true app");
    let rgba_true = capture_latest_rgba(&mut app_true);
    app_true
        .wait(Duration::from_millis(200))
        .expect("advance past 100ms");
    app_true
        .wait_for("done=1")
        .expect("OneShot reset=true completes once");
    app_true
        .wait(Duration::from_millis(100))
        .expect("verify no second Complete");
    app_true.wait_for("done=1").expect("still one Complete");
    assert_eq!(
        rgba_true
            .lock()
            .unwrap()
            .clone()
            .expect("final reset=true frame")
            .2,
        px_start,
        "OneShot reset_on_end=true must reset displayed frame to t=0"
    );

    let mut cfg_false = EngineConfig::new(nsh_testing::windowed_root::<OneShotResetFalseApp>());
    cfg_false.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let mut app_false = nsh_testing::Headless::start(cfg_false).expect("start OneShot reset=false app");
    let rgba_false = capture_latest_rgba(&mut app_false);
    app_false
        .wait(Duration::from_millis(200))
        .expect("advance past 100ms");
    app_false
        .wait_for("done=1")
        .expect("OneShot reset=false completes once");
    app_false
        .wait(Duration::from_millis(100))
        .expect("verify no second Complete");
    app_false.wait_for("done=1").expect("still one Complete");
    assert_eq!(
        rgba_false
            .lock()
            .unwrap()
            .clone()
            .expect("final reset=false frame")
            .2,
        px_end,
        "OneShot reset_on_end=false must hold end frame at t=duration_ms"
    );
}

// R3-9: `BakedFrames` without `anim` header computes duration as max timestamp across out-of-order frames.
fn make_out_of_order_baked_va_bytes() -> Vec<u8> {
    let make_svg = |hex: &str| {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10" fill="{hex}"/></svg>"##
        )
    };
    CompiledAsset {
        flags: AssetFlags::default(),
        view_box: [0.0, 0.0, 10.0, 10.0],
        width: Some(10.0),
        height: Some(10.0),
        anim: None,
        payload: IrPayload::BakedFrames {
            static_svg: make_svg("#ff0000"),
            anim_frames: vec![
                (0, make_svg("#ff0000")),
                (1000, make_svg("#00ff00")),
                (250, make_svg("#0000ff")),
            ],
        },
    }
    .encode()
}

struct OutOfOrderBakedApp;

impl Component for OutOfOrderBakedApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let anim_ref = component_ref::<VecAnim>();
        let status = signal("init".to_owned());

        view()
            .size_full()
            .flex_col()
            .child(text(move || status.get()))
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.seek_ms(1000);
                            status.set("seeked".to_owned());
                        }
                    })
                    .child(text("Seek1000")),
            )
            .child(
                vec_anim()
                    .component_ref(&anim_ref)
                    .va_bytes(Some(make_out_of_order_baked_va_bytes()))
                    .playing(false)
                    .autoplay(false)
                    .render_width(Some(32))
                    .render_height(Some(32))
                    .w(px(32.0))
                    .h(px(32.0)),
            )
    }
}

#[test]
fn baked_frames_without_anim_header_uses_max_timestamp_across_out_of_order_frames() {
    let make_svg = |hex: &str| {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10" fill="{hex}"/></svg>"##
        )
    };
    let out_of_order = make_out_of_order_baked_va_bytes();
    let decoded = decode_va_bytes(&out_of_order).expect("decode out-of-order BakedFrames");
    assert_eq!(inspect_compiled_asset(&decoded).duration_ms, 1000);

    let ordered = CompiledAsset {
        flags: AssetFlags::default(),
        view_box: [0.0, 0.0, 10.0, 10.0],
        width: Some(10.0),
        height: Some(10.0),
        anim: None,
        payload: IrPayload::BakedFrames {
            static_svg: make_svg("#ff0000"),
            anim_frames: vec![(0, make_svg("#ff0000")), (500, make_svg("#00ff00"))],
        },
    };
    assert_eq!(inspect_compiled_asset(&ordered).duration_ms, 500);

    let empty = CompiledAsset {
        flags: AssetFlags::default(),
        view_box: [0.0, 0.0, 10.0, 10.0],
        width: Some(10.0),
        height: Some(10.0),
        anim: None,
        payload: IrPayload::BakedFrames {
            static_svg: make_svg("#ff0000"),
            anim_frames: Vec::new(),
        },
    };
    assert_eq!(inspect_compiled_asset(&empty).duration_ms, 0);

    let mut cfg = EngineConfig::new(nsh_testing::windowed_root::<OutOfOrderBakedApp>());
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let mut app = nsh_testing::Headless::start(cfg).expect("start out-of-order BakedFrames app");
    let latest_svg: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let svg_sink = Arc::clone(&latest_svg);
    app.observe(move |_, batch| {
        for item in &batch.items {
            if let MountItem::Image {
                source: Some(source), ..
            } = item
                && let Some(data) = &source.data
                && let Ok(text) = std::str::from_utf8(data.bytes())
                && text.contains("<svg")
            {
                *svg_sink.lock().unwrap() = Some(text.to_owned());
            }
        }
    });

    app.wait_for("init").expect("mounted out-of-order app");
    app.press("Seek1000").expect("seek to 1000ms");
    app.wait_for("seeked").expect("seeked applied");
    let svg = latest_svg.lock().unwrap().clone().expect("SVG at 1000ms");
    assert!(
        svg.contains("#00ff00"),
        "seek_ms(1000) must reach the 1000ms green frame, got {svg}"
    );
}

// ============================================================================
// Regression tests for Round 4 findings (all 11 items, zero mocks)
// ============================================================================

// R4-1: `VecAnimCompiler::render_frame_rgba` applies steady-state loop offset identically to `<VecAnim>`.
#[cfg(feature = "compiler")]
#[test]
fn module_render_frame_rgba_applies_steady_offset_matching_component() {
    let va_2s = VecAnimCompiler::compile_svg(DELAYED_LOOP_SVG_2S.to_owned()).expect("compile 2s SVG");
    let px_2s_0 = VecAnimCompiler::render_frame_rgba(va_2s.clone(), 100, 100, Some(0)).expect("render 2s @0");
    let px_2s_500 =
        VecAnimCompiler::render_frame_rgba(va_2s.clone(), 100, 100, Some(500)).expect("render 2s @500");
    assert_ne!(
        px_2s_0, px_2s_500,
        "VecAnimCompiler::render_frame_rgba must advance delayed begin=2s Loop SVG across 0..500ms"
    );
    assert_eq!(
        &px_2s_500[(50 * 100 + 50) * 4..][..4],
        &[255, 0, 0, 255],
        "delayed begin=2s SVG at logical 500ms must sample at physical 2500ms"
    );
    let decoded_2s = decode_va_bytes(&va_2s).expect("decode 2s VA01");
    let physical_2500 =
        render_compiled_frame_rgba(&decoded_2s, 100, 100, 2500, None).expect("physical 2500ms");
    assert_eq!(px_2s_500, physical_2500);

    let va_300 = VecAnimCompiler::compile_svg(DELAYED_LOOP_SVG_300MS.to_owned()).expect("compile 300ms SVG");
    let px_300_0 =
        VecAnimCompiler::render_frame_rgba(va_300.clone(), 100, 100, Some(0)).expect("render 300ms @0");
    let px_300_500 =
        VecAnimCompiler::render_frame_rgba(va_300, 100, 100, Some(500)).expect("render 300ms @500");
    assert_ne!(px_300_0, px_300_500);

    // Zero-offset animation control: logical 500ms == physical 500ms.
    let va_zero = VecAnimCompiler::compile_svg(ANIMATED_SVG.to_owned()).expect("compile zero-offset SVG");
    let decoded_zero = decode_va_bytes(&va_zero).expect("decode zero-offset VA01");
    assert_eq!(
        VecAnimCompiler::render_frame_rgba(va_zero, 100, 100, Some(500)).expect("module render zero-offset"),
        render_compiled_frame_rgba(&decoded_zero, 100, 100, 500, None).expect("direct render zero-offset")
    );
}

// R4-2: Calling `seek`, `seek_ms`, or `go_to_and_play` while playing re-seeds `last_tick`.
struct SeekWhilePlayingApp;

impl Component for SeekWhilePlayingApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let anim_ref = component_ref::<VecAnim>();
        let last_t = signal(0u32);
        let completes = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("t={},done={}", last_t.get(), completes.get())))
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.seek(0.95);
                        }
                    })
                    .child(text("DoSeek")),
            )
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.seek_ms(950);
                        }
                    })
                    .child(text("DoSeekMs")),
            )
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.go_to_and_play(950.0);
                        }
                    })
                    .child(text("DoGoToPlay")),
            )
            .child(
                vec_anim()
                    .component_ref(&anim_ref)
                    .va_bytes(Some(make_sliding_va_bytes(1000, [255, 0, 0, 255], false)))
                    .playing(true)
                    .autoplay(true)
                    .loop_playback(false)
                    .render_width(Some(32))
                    .render_height(Some(32))
                    .w(px(32.0))
                    .h(px(32.0))
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev {
                            last_t.set(*time_ms);
                        }
                    })
                    .on_complete(move || {
                        completes.update(|c| *c = c.saturating_add(1));
                    }),
            )
    }
}

#[test]
fn core_seeking_while_playing_reseeds_last_tick_for_seek_seek_ms_and_go_to_and_play() {
    for button_label in ["DoSeek", "DoSeekMs", "DoGoToPlay"] {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _guard = clock.enter();

        let mut core = Core::new(ApproxTextEngine, size(px(300.0), px(300.0)));
        core.mount_root(&Root::new::<SeekWhilePlayingApp>(|| ()));
        let initial_batch = core.commit().expect("initial commit");
        core.run_component_tasks();
        let _ = core.commit();
        assert!(core.wants_frame(), "{button_label}: must start playing");

        let mut text_nodes = std::collections::HashMap::new();
        let mut parents = std::collections::HashMap::new();
        for item in &initial_batch.items {
            match item {
                MountItem::Text { id, text, .. } => {
                    text_nodes.insert(*id, text.visible_text().into_owned());
                },
                MountItem::Insert { parent, child, .. } => {
                    parents.insert(*child, *parent);
                },
                _ => {},
            }
        }
        let seek_btn = text_nodes
            .iter()
            .find(|(_, t)| t.as_str() == button_label)
            .and_then(|(id, _)| parents.get(id).copied())
            .expect("seek button id");
        let status_text_id = text_nodes
            .iter()
            .find(|(_, t)| t.starts_with("t="))
            .map(|(id, _)| *id)
            .expect("status text id");

        // Deliver 1 frame (16ms), then advance clock 80ms WITHOUT delivering a frame.
        clock.advance_to(clock.now() + Duration::from_millis(16));
        core.run_frame(clock.now());
        core.run_component_tasks();
        let _ = core.commit();

        clock.advance_to(clock.now() + Duration::from_millis(80));
        assert!(core.component_event(seek_btn, nsh_core::EventKind::Press, &nsh_core::EventPayload::None));
        core.run_component_tasks();
        let _ = core.commit();
        assert!(core.wants_frame(), "{button_label}: must stay playing after seek");

        // Advance 16ms and deliver 1 frame -> must reach 966ms (not 950+96=1000 completed!).
        clock.advance_to(clock.now() + Duration::from_millis(16));
        core.run_frame(clock.now());
        core.run_component_tasks();
        let batch = core.commit().expect("commit after 16ms");
        let status_966 = batch
            .items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if *id == status_text_id => {
                    Some(text.visible_text().into_owned())
                },
                _ => None,
            })
            .expect("status text after 16ms");
        assert_eq!(
            status_966, "t=966,done=0",
            "{button_label}: pre-seek 80ms gap must not be added to seek target"
        );
        assert!(core.wants_frame(), "{button_label}: must still be playing at 966ms");

        // Advance remaining 34ms -> completes cleanly at 1000ms.
        clock.advance_to(clock.now() + Duration::from_millis(34));
        core.run_frame(clock.now());
        core.run_component_tasks();
        let batch_end = core.commit().expect("commit at completion");
        let status_end = batch_end
            .items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if *id == status_text_id => {
                    Some(text.visible_text().into_owned())
                },
                _ => None,
            })
            .expect("status text at completion");
        assert_eq!(status_end, "t=1000,done=1");
        assert!(!core.wants_frame(), "{button_label}: must stop wanting frames after completion");
    }
}

// R4-3: Sync `asset:/` loading rejects FIFOs immediately with `EINVAL` (no hang) and directories with `EISDIR`.
#[cfg(unix)]
#[test]
fn sync_asset_uri_rejects_fifo_without_blocking_and_directory_with_eisdir() {
    let dir = tempfile::tempdir().expect("tempdir");
    let ok_path = dir.path().join("ok.va");
    let sub_dir = dir.path().join("subdir");
    let fifo_path = dir.path().join("pipe.va");
    std::fs::write(&ok_path, make_sliding_va_bytes(300, [0, 255, 0, 255], true)).expect("write ok.va");
    std::fs::create_dir_all(&sub_dir).expect("create subdir");

    let mkfifo_status = std::process::Command::new("mkfifo")
        .arg(&fifo_path)
        .status()
        .expect("spawn mkfifo");
    assert!(mkfifo_status.success(), "mkfifo must succeed");

    let sys = System::new(Arc::new(Access::all()), None, TrustedPaths::default(), Quotas::default())
        .with_asset_base(Some(nsh_core::image::AssetBase::Directory(dir.path().to_path_buf())));

    // Regular .va file still succeeds.
    let ok_bytes = VecAnimCompiler::load_file("asset:/ok.va".to_owned(), Some(true), sys.clone())
        .expect("regular asset file must load");
    assert!(CompiledAsset::is_va01(&ok_bytes));

    // Directory returns EISDIR.
    let dir_err = VecAnimCompiler::load_file("asset:/subdir".to_owned(), Some(true), sys.clone())
        .expect_err("directory asset must fail");
    assert_eq!(dir_err.code(), Some("EISDIR"));

    // FIFO must fail immediately with EINVAL without blocking on open/read.
    let dir_path = dir.path().to_path_buf();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let thread_sys =
            System::new(Arc::new(Access::all()), None, TrustedPaths::default(), Quotas::default())
                .with_asset_base(Some(nsh_core::image::AssetBase::Directory(dir_path)));
        let res = VecAnimCompiler::load_file("asset:/pipe.va".to_owned(), Some(true), thread_sys)
            .map_err(|e| e.code().map(str::to_owned));
        let _ = tx.send(res);
    });
    let fifo_res = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("loading FIFO via asset:/ must not block");
    let fifo_err_code = fifo_res.expect_err("FIFO asset must fail");
    assert_eq!(fifo_err_code.as_deref(), Some("EINVAL"));
}

// R4-4: Switching between two distinct files with identical Rig bytes while paused re-renders the reset pose.
#[cfg(feature = "compiler")]
struct IdenticalRigFileSwitchApp;

#[cfg(feature = "compiler")]
impl Component for IdenticalRigFileSwitchApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let anim_ref = component_ref::<VecAnim>();
        let src = signal(Some("${pluginDir}/a.va".to_owned()));
        let ready_count = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("ready={}", ready_count.get())))
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.set_rig_param("shiftX".to_owned(), 40.0);
                        }
                    })
                    .child(text("ShiftRig")),
            )
            .child(
                view()
                    .on_press(move || src.set(Some("${pluginDir}/b.va".to_owned())))
                    .child(text("SwitchToB")),
            )
            .child(
                vec_anim()
                    .component_ref(&anim_ref)
                    .src(move || src.get())
                    .playing(false)
                    .autoplay(false)
                    .render_width(Some(100))
                    .render_height(Some(100))
                    .w(px(100.0))
                    .h(px(100.0))
                    .on_ready(move |_: &VecAnimEvent| {
                        ready_count.update(|c| *c = c.saturating_add(1));
                    }),
            )
    }
}

#[cfg(feature = "compiler")]
#[test]
fn headless_paused_switch_between_distinct_files_with_identical_rig_bytes_rerenders_fresh_pose() {
    let rig_json = r##"{
      "nodes": [{ "name": "box", "layer": "box" }],
      "params": [{
        "name": "shiftX",
        "is_2d": false,
        "min": [0.0, 0.0],
        "max": [40.0, 0.0],
        "default": [0.0, 0.0],
        "axis_x": [0.0, 1.0],
        "bindings": [{ "node": "box", "target": "transform.t.x", "scalars": [0.0, 40.0] }]
      }]
    }"##;
    let box_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="100" height="100"><rect x="10" y="30" width="24" height="24" fill="#ef4444"/></svg>"##;
    let rig_bytes = vecanim_compiler::compile_vector_rig(
        &[("box", box_svg)],
        [0.0, 0.0, 100.0, 100.0],
        rig_json,
        vecanim_compiler::rig::RigCompileOptions::default(),
    )
    .expect("compile shiftX rig")
    .encode();

    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::write(temp.path().join("a.va"), &rig_bytes).expect("write a.va");
    std::fs::write(temp.path().join("b.va"), &rig_bytes).expect("write b.va");

    let mut caps = Capabilities::default();
    caps.fs.read.push("${pluginDir}".to_owned());
    let mut trusted = TrustedPaths::default();
    trusted.plugin_dir = Some(temp.path().to_path_buf());

    let root = nsh_testing::windowed_root::<IdenticalRigFileSwitchApp>().capabilities(caps);
    let mut cfg = EngineConfig::new(root);
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    cfg.context = EngineContext::default().with(trusted);

    let mut app = nsh_testing::Headless::start(cfg).expect("start identical rig file switch app");
    let latest_rgba = capture_latest_rgba(&mut app);

    app.wait_for("ready=1").expect("a.va Ready");
    let frame_default = latest_rgba.lock().unwrap().clone().expect("default a.va frame");

    app.press("ShiftRig").expect("shift rig param to 40");
    app.wait(Duration::from_millis(50)).expect("settle shifted frame");
    let frame_shifted = latest_rgba.lock().unwrap().clone().expect("shifted a.va frame");
    assert_ne!(frame_shifted, frame_default);

    app.press("SwitchToB")
        .expect("switch to distinct file b.va with identical bytes");
    app.wait_for("ready=2").expect("b.va Ready");
    let frame_after = latest_rgba.lock().unwrap().clone().expect("fresh b.va frame");
    assert_eq!(
        frame_after, frame_default,
        "switching to b.va with identical Rig bytes while paused must re-render default pose"
    );
    assert_ne!(frame_after, frame_shifted);
}

// R4-5: Rigged `VecAnimFit::Fill` on extreme 256x2 and 2x256 preserves both distinct color halves.
#[cfg(feature = "compiler")]
#[test]
fn rigged_fill_fit_extreme_256x2_and_2x256_preserves_both_halves() {
    let rig_json = r##"{
      "nodes": [{ "name": "strip", "layer": "strip" }],
      "params": []
    }"##;

    let wide_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 2" width="256" height="2"><rect x="0" y="0" width="256" height="1" fill="#ff0000"/><rect x="0" y="1" width="256" height="1" fill="#0000ff"/></svg>"##;
    let wide_rig = vecanim_compiler::compile_vector_rig(
        &[("strip", wide_svg)],
        [0.0, 0.0, 256.0, 2.0],
        rig_json,
        vecanim_compiler::rig::RigCompileOptions::default(),
    )
    .expect("compile 256x2 rig");
    let mut wide_state = VecAnimPlaybackState::for_asset(&wide_rig);
    let RenderedVecFrame::Rgba {
        width,
        height,
        pixels: wide_px,
    } = render_compiled_frame_fitted(&wide_rig, 64, 64, 0, 0.0, None, VecAnimFit::Fill, &mut wide_state)
        .expect("Fill 256x2 rig into 64x64")
    else {
        panic!("expected RGBA");
    };
    assert_eq!((width, height), (64, 64));
    assert_eq!(
        &wide_px[(16 * 64 + 32) * 4..][..4],
        &[255, 0, 0, 255],
        "top half of 256x2 Rig Fill must be opaque red"
    );
    assert_eq!(
        &wide_px[(48 * 64 + 32) * 4..][..4],
        &[0, 0, 255, 255],
        "bottom half of 256x2 Rig Fill must be opaque blue"
    );

    let tall_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 2 256" width="2" height="256"><rect x="0" y="0" width="1" height="256" fill="#ff0000"/><rect x="1" y="0" width="1" height="256" fill="#0000ff"/></svg>"##;
    let tall_rig = vecanim_compiler::compile_vector_rig(
        &[("strip", tall_svg)],
        [0.0, 0.0, 2.0, 256.0],
        rig_json,
        vecanim_compiler::rig::RigCompileOptions::default(),
    )
    .expect("compile 2x256 rig");
    let mut tall_state = VecAnimPlaybackState::for_asset(&tall_rig);
    let RenderedVecFrame::Rgba { pixels: tall_px, .. } =
        render_compiled_frame_fitted(&tall_rig, 64, 64, 0, 0.0, None, VecAnimFit::Fill, &mut tall_state)
            .expect("Fill 2x256 rig into 64x64")
    else {
        panic!("expected RGBA");
    };
    assert_eq!(
        &tall_px[(32 * 64 + 16) * 4..][..4],
        &[255, 0, 0, 255],
        "left half of 2x256 Rig Fill must be opaque red"
    );
    assert_eq!(
        &tall_px[(32 * 64 + 48) * 4..][..4],
        &[0, 0, 255, 255],
        "right half of 2x256 Rig Fill must be opaque blue"
    );
}

// R4-6: Rigged `Cover` pre-validates virtual canvas limits before advancing Rig simulation state.
#[cfg(feature = "compiler")]
#[test]
fn rigged_cover_oversized_virtual_canvas_fails_without_advancing_rig_state() {
    let rig_json = r##"{
      "nodes": [{ "name": "dot", "layer": "dot" }],
      "params": [{
        "name": "Breath",
        "is_2d": false,
        "min": [-1.0, 0.0],
        "max": [1.0, 0.0],
        "default": [0.0, 0.0],
        "axis_x": [-1.0, 1.0],
        "bindings": [{ "node": "dot", "target": "transform.t.y", "scalars": [-30.0, 30.0] }]
      }]
    }"##;
    let wide_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 65536 1" width="65536" height="1"><rect x="0" y="0" width="65536" height="1" fill="#2563eb"/></svg>"##;
    let rigged = vecanim_compiler::compile_vector_rig(
        &[("dot", wide_svg)],
        [0.0, 0.0, 65536.0, 1.0],
        rig_json,
        vecanim_compiler::rig::RigCompileOptions::default(),
    )
    .expect("compile 65536x1 Breath rig");

    let mut state = VecAnimPlaybackState::for_asset(&rigged);
    let wave_before = state
        .rig_runtime
        .as_ref()
        .expect("rig runtime")
        .controllers
        .breath_wave;
    let err = render_compiled_frame_fitted(&rigged, 512, 512, 0, 0.5, None, VecAnimFit::Cover, &mut state)
        .expect_err("65536x1 Cover into 512x512 exceeds virtual canvas limit");
    assert!(matches!(err, VecAnimError::InvalidInput(_)));
    let wave_after = state
        .rig_runtime
        .as_ref()
        .expect("rig runtime")
        .controllers
        .breath_wave;
    assert_eq!(wave_after, wave_before, "failed Cover pre-check must not advance breath_wave");

    // Retry with Contain and dt=0 -> must match a brand-new playback state byte-for-byte.
    let RenderedVecFrame::Rgba { pixels: retry_px, .. } =
        render_compiled_frame_fitted(&rigged, 64, 64, 0, 0.0, None, VecAnimFit::Contain, &mut state)
            .expect("retry Contain after failed Cover")
    else {
        panic!("expected RGBA");
    };
    let mut fresh = VecAnimPlaybackState::for_asset(&rigged);
    let RenderedVecFrame::Rgba { pixels: fresh_px, .. } =
        render_compiled_frame_fitted(&rigged, 64, 64, 0, 0.0, None, VecAnimFit::Contain, &mut fresh)
            .expect("fresh Contain")
    else {
        panic!("expected RGBA");
    };
    assert_eq!(retry_px, fresh_px);
}

// R4-7: `BakedFrames` with `IntroLoop { intro_frames: 0 }` samples frame 0 and all loop frames.
fn make_zero_intro_baked_va_bytes() -> Vec<u8> {
    let header = IrAnimHeader {
        spec: AnimationSpec::new(
            PlaybackMode::IntroLoop {
                intro_ms: 200.0,
                loop_ms: 400.0,
                intro_frames: 0,
            },
            2,
        ),
        loop_steady_offset_ms: 1000,
        rest_anchor: RestAnchor::Start,
        bleed_fraction: 0.0,
    };
    let t0 = header.sample_time_ms_for_frame(0, 2);
    let t1 = header.sample_time_ms_for_frame(1, 2);
    assert_eq!((t0, t1), (1000, 1200));
    let svg0 = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10" fill="#ff0000"/></svg>"##.to_owned();
    let svg1 = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10" fill="#00ff00"/></svg>"##.to_owned();
    let mut flags = AssetFlags::default();
    flags.insert(AssetFlags::ANIMATED);
    flags.insert(AssetFlags::LOOPS);
    CompiledAsset {
        flags,
        view_box: [0.0, 0.0, 10.0, 10.0],
        width: Some(10.0),
        height: Some(10.0),
        anim: Some(header),
        payload: IrPayload::BakedFrames {
            static_svg: svg0.clone(),
            anim_frames: vec![(t0, svg0), (t1, svg1)],
        },
    }
    .encode()
}

struct ZeroIntroBakedApp;

impl Component for ZeroIntroBakedApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let anim_ref = component_ref::<VecAnim>();
        let stage = signal("t0".to_owned());

        view()
            .size_full()
            .flex_col()
            .child(text(move || stage.get()))
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.seek_ms(200);
                            stage.set("t200".to_owned());
                        }
                    })
                    .child(text("Seek200")),
            )
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.seek_ms(400);
                            stage.set("t400".to_owned());
                        }
                    })
                    .child(text("Seek400")),
            )
            .child(
                vec_anim()
                    .component_ref(&anim_ref)
                    .va_bytes(Some(make_zero_intro_baked_va_bytes()))
                    .playing(false)
                    .autoplay(false)
                    .render_width(Some(32))
                    .render_height(Some(32))
                    .w(px(32.0))
                    .h(px(32.0)),
            )
    }
}

#[test]
fn baked_frames_intro_loop_with_zero_intro_frames_samples_all_loop_frames() {
    let va_bytes = make_zero_intro_baked_va_bytes();
    let decoded = decode_va_bytes(&va_bytes).expect("decode zero-intro BakedFrames VA01");
    assert_eq!(inspect_compiled_asset(&decoded).duration_ms, 400);

    let mut cfg = EngineConfig::new(nsh_testing::windowed_root::<ZeroIntroBakedApp>());
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let mut app = nsh_testing::Headless::start(cfg).expect("start zero-intro BakedFrames app");

    let latest_svg: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let svg_sink = Arc::clone(&latest_svg);
    app.observe(move |_, batch| {
        for item in &batch.items {
            if let MountItem::Image {
                source: Some(source), ..
            } = item
                && let Some(data) = &source.data
                && let Ok(text) = std::str::from_utf8(data.bytes())
                && text.contains("<svg")
            {
                *svg_sink.lock().unwrap() = Some(text.to_owned());
            }
        }
    });

    app.wait_for("t0").expect("mounted at logical t=0");
    let svg_0 = latest_svg.lock().unwrap().clone().expect("SVG at t=0");
    assert!(
        svg_0.contains("#ff0000"),
        "logical t=0 must select first loop frame (#ff0000), got {svg_0}"
    );

    app.press("Seek200").expect("seek to 200ms");
    app.wait_for("t200").expect("seek200 settled");
    let svg_200 = latest_svg.lock().unwrap().clone().expect("SVG at t=200");
    assert!(
        svg_200.contains("#00ff00"),
        "logical t=200 must select second loop frame (#00ff00), got {svg_200}"
    );

    app.press("Seek400").expect("seek to 400ms");
    app.wait_for("t400").expect("seek400 settled");
    let svg_400 = latest_svg.lock().unwrap().clone().expect("SVG at t=400");
    assert!(
        svg_400.contains("#ff0000"),
        "logical t=400 must wrap back to first loop frame (#ff0000), got {svg_400}"
    );
}

// R4-8: Reverse `IntroLoop` crossing `t=0` wraps to end of steady loop (`500ms`), and steady reverse still wraps continuously.
struct ReverseIntroLoopApp;

impl Component for ReverseIntroLoopApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let anim_ref = component_ref::<VecAnim>();
        let last_t = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("t={}", last_t.get())))
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.seek_ms(250);
                        }
                    })
                    .child(text("Seek250")),
            )
            .child(
                vec_anim()
                    .component_ref(&anim_ref)
                    .va_bytes(Some(make_intro_loop_offset_baked_va_bytes()))
                    .direction(-1)
                    .loop_playback(true)
                    .playing(true)
                    .autoplay(true)
                    .render_width(Some(32))
                    .render_height(Some(32))
                    .w(px(32.0))
                    .h(px(32.0))
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev {
                            last_t.set(*time_ms);
                        }
                    }),
            )
    }
}

#[test]
fn core_reverse_intro_loop_wraps_from_zero_and_steady_state_continuously() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _guard = clock.enter();

    let mut core = Core::new(ApproxTextEngine, size(px(300.0), px(300.0)));
    core.mount_root(&Root::new::<ReverseIntroLoopApp>(|| ()));
    let initial_batch = core.commit().expect("initial commit");
    core.run_component_tasks();
    let _ = core.commit();

    let mut text_nodes = std::collections::HashMap::new();
    let mut parents = std::collections::HashMap::new();
    for item in &initial_batch.items {
        match item {
            MountItem::Text { id, text, .. } => {
                text_nodes.insert(*id, text.visible_text().into_owned());
            },
            MountItem::Insert { parent, child, .. } => {
                parents.insert(*child, *parent);
            },
            _ => {},
        }
    }
    let seek250_btn = text_nodes
        .iter()
        .find(|(_, t)| t.as_str() == "Seek250")
        .and_then(|(id, _)| parents.get(id).copied())
        .expect("Seek250 button id");
    let status_text_id = text_nodes
        .iter()
        .find(|(_, t)| t.starts_with("t="))
        .map(|(id, _)| *id)
        .expect("status text id");

    // Reverse 100ms from t=0 across boundary -> must land at 500ms (steady 1300ms = #00bb04).
    clock.advance_to(clock.now() + Duration::from_millis(100));
    core.run_frame(clock.now());
    core.run_component_tasks();
    let batch1 = core.commit().expect("commit after 100ms reverse");
    let t1 = batch1
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if *id == status_text_id => {
                Some(text.visible_text().into_owned())
            },
            _ => None,
        })
        .expect("t after first reverse frame");
    assert_eq!(t1, "t=500");
    let svg1 = batch1
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Image {
                source: Some(source), ..
            } => source
                .data
                .as_ref()
                .and_then(|d| std::str::from_utf8(d.bytes()).ok())
                .filter(|s| s.contains("<svg"))
                .map(str::to_owned),
            _ => None,
        })
        .expect("SVG after first reverse frame");
    assert!(
        svg1.contains("#00bb04"),
        "reverse 100ms from t=0 must sample steady 1300ms (#00bb04), got {svg1}"
    );

    // Seek to 250ms (inside steady loop [200, 600)) and step reverse 100ms -> must wrap to 550ms.
    assert!(core.component_event(seek250_btn, nsh_core::EventKind::Press, &nsh_core::EventPayload::None));
    core.run_component_tasks();
    let _ = core.commit();

    clock.advance_to(clock.now() + Duration::from_millis(100));
    core.run_frame(clock.now());
    core.run_component_tasks();
    let batch2 = core.commit().expect("commit after steady reverse frame");
    let t2 = batch2
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if *id == status_text_id => {
                Some(text.visible_text().into_owned())
            },
            _ => None,
        })
        .expect("t after steady reverse frame");
    assert_eq!(t2, "t=550");
}

// R4-9: Updating fallback `renderWidth`/`renderHeight` after layout does not override known layout viewport.
struct FallbackRenderSizeApp;

impl Component for FallbackRenderSizeApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let rw = signal(Some(48u32));
        let rh = signal(Some(48u32));
        let stage = signal("initial".to_owned());
        let errors = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("stage={},err={}", stage.get(), errors.get())))
            .child(
                view()
                    .on_press(move || {
                        rw.set(Some(200));
                        rh.set(Some(100));
                        stage.set("resized200".to_owned());
                    })
                    .child(text("Set200x100")),
            )
            .child(
                view()
                    .on_press(move || {
                        rw.set(Some(4097));
                        rh.set(Some(4097));
                        stage.set("resized4097".to_owned());
                    })
                    .child(text("Set4097")),
            )
            .child(
                vec_anim()
                    .va_bytes(Some(make_sliding_va_bytes(500, [255, 0, 0, 255], false)))
                    .playing(false)
                    .autoplay(false)
                    .render_width(move || rw.get())
                    .render_height(move || rh.get())
                    .w(px(100.0))
                    .h(px(100.0))
                    .on_error(move |_: &VecAnimEvent| {
                        errors.update(|e| *e = e.saturating_add(1));
                    }),
            )
    }
}

#[test]
fn headless_dynamic_render_size_changes_do_not_override_known_layout_size() {
    // 1. Pre-layout commit uses fallback render_width/render_height (48x48).
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _guard = clock.enter();
    let mut core = Core::new(ApproxTextEngine, size(px(300.0), px(300.0)));
    core.mount_root(&Root::new::<FallbackRenderSizeApp>(|| ()));
    let pre_layout_batch = core.commit().expect("pre-layout commit");
    let pre_layout_dims = pre_layout_batch.items.iter().rev().find_map(|item| match item {
        MountItem::Image {
            source: Some(source), ..
        } => source
            .data
            .as_ref()
            .and_then(|d| d.rgba())
            .map(|(w, h, _)| (w, h)),
        _ => None,
    });
    assert_eq!(
        pre_layout_dims,
        Some((48, 48)),
        "before on_layout, fallback renderWidth/renderHeight must be used"
    );
    drop(_guard);

    // 2. After layout completes (100x100), changing renderWidth/renderHeight to 200x100 or 4097x4097 leaves 100x100 intact.
    let mut cfg = EngineConfig::new(nsh_testing::windowed_root::<FallbackRenderSizeApp>());
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let mut app = nsh_testing::Headless::start(cfg).expect("start fallback render size app");
    let latest_rgba = capture_latest_rgba(&mut app);

    app.wait_for("stage=initial,err=0").expect("mounted");
    app.wait(Duration::from_millis(50)).expect("settle layout");
    let laid_out = latest_rgba.lock().unwrap().clone().expect("laid out frame");
    assert_eq!((laid_out.0, laid_out.1), (100, 100));

    app.press("Set200x100").expect("update fallback to 200x100");
    app.wait_for("stage=resized200,err=0").expect("200x100 applied");
    assert_eq!(latest_rgba.lock().unwrap().clone().expect("frame after 200x100"), laid_out);

    app.press("Set4097")
        .expect("update fallback to oversized 4097x4097");
    app.wait_for("stage=resized4097,err=0")
        .expect("4097x4097 fallback must not trigger error when layout is known");
    assert_eq!(latest_rgba.lock().unwrap().clone().expect("frame after 4097"), laid_out);
}

// R4-10: Rig simulation never drops tiny positive `dt_secs` and rejects over-budget `dt_secs` without mutating state.
#[cfg(feature = "compiler")]
#[test]
fn rigged_step_preserves_tiny_dt_and_rejects_over_budget_dt_without_mutation() {
    let rig_bytes = make_breath_rig_va_bytes();
    let rigged = decode_va_bytes(&rig_bytes).expect("decode Breath rig");

    // 2000 x 0.0000005s == 0.001s.
    let mut state_tiny = VecAnimPlaybackState::for_asset(&rigged);
    for _ in 0..2000 {
        render_compiled_frame(&rigged, 32, 32, 0, 0.000_000_5, None, &mut state_tiny).expect("tiny dt step");
    }
    let mut state_single = VecAnimPlaybackState::for_asset(&rigged);
    render_compiled_frame(&rigged, 32, 32, 0, 0.001, None, &mut state_single).expect("0.001s step");

    let wave_tiny = state_tiny
        .rig_runtime
        .as_ref()
        .expect("tiny runtime")
        .controllers
        .breath_wave;
    let wave_single = state_single
        .rig_runtime
        .as_ref()
        .expect("single runtime")
        .controllers
        .breath_wave;
    assert!(wave_tiny.abs() > 0.0, "tiny positive dt must advance controller");
    assert!(
        (wave_tiny - wave_single).abs() < 1e-5,
        "2000 x 5e-7s must match 0.001s: tiny={wave_tiny}, single={wave_single}"
    );

    // Over-budget dt=13.0s (> 12.8s) returns InvalidInput without mutating state.
    let before = wave_single;
    let err = render_compiled_frame(&rigged, 32, 32, 0, 13.0, None, &mut state_single)
        .expect_err("dt=13.0s exceeds max single-call simulation budget");
    assert!(matches!(err, VecAnimError::InvalidInput(_)));
    let after = state_single
        .rig_runtime
        .as_ref()
        .expect("single runtime")
        .controllers
        .breath_wave;
    assert_eq!(after, before, "rejected 13.0s step must not mutate rig state");
}

// R4-11: `AssetBase::Directories` skips `ENOTDIR` prefix collisions while preserving search order and `ENOENT`.
#[test]
fn asset_base_directories_skips_not_a_directory_prefix_and_preserves_precedence() {
    let app_dir = tempfile::tempdir().expect("app tempdir");
    let host_dir = tempfile::tempdir().expect("host tempdir");

    // Prefix collision: `app/animations` is a regular file, `host/animations/loading.va` is valid.
    std::fs::write(app_dir.path().join("animations"), b"not a directory").expect("write app/animations file");
    let host_anim_dir = host_dir.path().join("animations");
    std::fs::create_dir_all(&host_anim_dir).expect("create host/animations");
    let host_va = make_sliding_va_bytes(777, [0, 128, 255, 255], true);
    std::fs::write(host_anim_dir.join("loading.va"), &host_va).expect("write host loading.va");

    // Precedence check: both dirs contain `shared/icon.va`, app_dir must win.
    let app_shared = app_dir.path().join("shared");
    let host_shared = host_dir.path().join("shared");
    std::fs::create_dir_all(&app_shared).expect("create app/shared");
    std::fs::create_dir_all(&host_shared).expect("create host/shared");
    std::fs::write(app_shared.join("icon.va"), make_sliding_va_bytes(111, [255, 0, 0, 255], true))
        .expect("write app icon.va");
    std::fs::write(host_shared.join("icon.va"), make_sliding_va_bytes(222, [0, 255, 0, 255], true))
        .expect("write host icon.va");

    let sys = System::new(Arc::new(Access::all()), None, TrustedPaths::default(), Quotas::default())
        .with_asset_base(Some(nsh_core::image::AssetBase::Directories(vec![
            app_dir.path().to_path_buf(),
            host_dir.path().to_path_buf(),
        ])));

    // Falls back past ENOTDIR in app_dir to host_dir.
    let loaded =
        VecAnimCompiler::load_file("asset:/animations/loading.va".to_owned(), Some(true), sys.clone())
            .expect("ENOTDIR in first directory must fall back to second directory");
    assert_eq!(inspect_compiled_asset(&decode_va_bytes(&loaded).unwrap()).duration_ms, 777);

    // First directory wins when both have the file.
    let first = VecAnimCompiler::load_file("asset:/shared/icon.va".to_owned(), Some(true), sys.clone())
        .expect("first directory asset must load");
    assert_eq!(inspect_compiled_asset(&decode_va_bytes(&first).unwrap()).duration_ms, 111);

    // Missing across all directories returns ENOENT.
    let missing_err = VecAnimCompiler::load_file("asset:/animations/missing.va".to_owned(), Some(true), sys)
        .expect_err("missing asset across all dirs must fail");
    assert_eq!(missing_err.code(), Some("ENOENT"));
}

// ============================================================================
// Regression tests for Round 5 findings (all 8 items, zero mocks)
// ============================================================================

// R5-1: Changing speed via API or dynamic prop settles elapsed time at the old speed before applying the new speed.
struct SpeedChangeSettleApp;

impl Component for SpeedChangeSettleApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let anim_ref = component_ref::<VecAnim>();
        let speed_prop = signal(1.0_f32);
        let last_t = signal(0u32);
        let completes = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("t={},done={}", last_t.get(), completes.get())))
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.set_speed(16.0);
                        }
                    })
                    .child(text("ApiSpeed16")),
            )
            .child(
                view()
                    .on_press(move || speed_prop.set(16.0))
                    .child(text("PropSpeed16")),
            )
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.set_speed(0.5);
                        }
                    })
                    .child(text("ApiSpeed05")),
            )
            .child(
                view()
                    .on_press(move || speed_prop.set(0.5))
                    .child(text("PropSpeed05")),
            )
            .child(
                vec_anim()
                    .component_ref(&anim_ref)
                    .va_bytes(Some(make_sliding_va_bytes(1000, [255, 0, 0, 255], false)))
                    .playing(true)
                    .autoplay(true)
                    .speed(move || speed_prop.get())
                    .loop_playback(false)
                    .render_width(Some(32))
                    .render_height(Some(32))
                    .w(px(32.0))
                    .h(px(32.0))
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev {
                            last_t.set(*time_ms);
                        }
                    })
                    .on_complete(move || {
                        completes.update(|c| *c = c.saturating_add(1));
                    }),
            )
    }
}

#[test]
fn core_speed_change_settles_elapsed_time_at_old_speed_for_api_and_prop() {
    for (button_label, expected_status) in [
        ("ApiSpeed16", "t=352,done=0"),
        ("PropSpeed16", "t=352,done=0"),
        ("ApiSpeed05", "t=104,done=0"),
        ("PropSpeed05", "t=104,done=0"),
    ] {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _guard = clock.enter();

        let mut core = Core::new(ApproxTextEngine, size(px(300.0), px(300.0)));
        core.mount_root(&Root::new::<SpeedChangeSettleApp>(|| ()));
        let initial_batch = core.commit().expect("initial commit");
        core.run_component_tasks();
        let _ = core.commit();

        let mut text_nodes = std::collections::HashMap::new();
        let mut parents = std::collections::HashMap::new();
        for item in &initial_batch.items {
            match item {
                MountItem::Text { id, text, .. } => {
                    text_nodes.insert(*id, text.visible_text().into_owned());
                },
                MountItem::Insert { parent, child, .. } => {
                    parents.insert(*child, *parent);
                },
                _ => {},
            }
        }
        let btn = text_nodes
            .iter()
            .find(|(_, t)| t.as_str() == button_label)
            .and_then(|(id, _)| parents.get(id).copied())
            .expect("speed button id");
        let status_text_id = text_nodes
            .iter()
            .find(|(_, t)| t.starts_with("t="))
            .map(|(id, _)| *id)
            .expect("status text id");

        // First frame at 16ms (speed 1.0 -> t=16ms).
        clock.advance_to(clock.now() + Duration::from_millis(16));
        core.run_frame(clock.now());
        core.run_component_tasks();
        let _ = core.commit();

        // Advance 80ms WITHOUT delivering a frame, then change speed at t=96ms.
        clock.advance_to(clock.now() + Duration::from_millis(80));
        assert!(core.component_event(btn, nsh_core::EventKind::Press, &nsh_core::EventPayload::None));
        core.run_component_tasks();
        let _ = core.commit();

        // Advance 16ms and deliver frame: 16 + 80*1 + 16*new_speed.
        clock.advance_to(clock.now() + Duration::from_millis(16));
        core.run_frame(clock.now());
        core.run_component_tasks();
        let batch = core.commit().expect("commit after speed change");
        let status = batch
            .items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if *id == status_text_id => {
                    Some(text.visible_text().into_owned())
                },
                _ => None,
            })
            .expect("status text after speed change");
        assert_eq!(
            status, expected_status,
            "{button_label}: new speed must not apply retroactively to pre-change 80ms gap"
        );
        assert!(core.wants_frame(), "{button_label}: animation must still be playing");
    }
}

// R5-2: Same-batch `go_to_and_stop(); play();` and `stop(); play();` re-seed playback clock.
struct SameBatchStopPlayApp;

impl Component for SameBatchStopPlayApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let anim_ref = component_ref::<VecAnim>();
        let frames = signal(0u32);
        let last_t = signal(0u32);
        let completes = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || {
                format!("f={},t={},done={}", frames.get(), last_t.get(), completes.get())
            }))
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.go_to_and_stop(950.0);
                            api.play();
                        }
                    })
                    .child(text("GoToStopThenPlay")),
            )
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.stop();
                            api.play();
                        }
                    })
                    .child(text("StopThenPlay")),
            )
            .child(
                vec_anim()
                    .component_ref(&anim_ref)
                    .va_bytes(Some(make_sliding_va_bytes(1000, [255, 0, 0, 255], false)))
                    .playing(true)
                    .autoplay(true)
                    .loop_playback(false)
                    .render_width(Some(32))
                    .render_height(Some(32))
                    .w(px(32.0))
                    .h(px(32.0))
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev {
                            frames.update(|c| *c = c.saturating_add(1));
                            last_t.set(*time_ms);
                        }
                    })
                    .on_complete(move || {
                        completes.update(|c| *c = c.saturating_add(1));
                    }),
            )
    }
}

#[test]
fn core_same_batch_go_to_and_stop_or_stop_followed_by_play_reseeds_clock() {
    for (button_label, expected_status) in [
        ("GoToStopThenPlay", "f=2,t=966,done=0"),
        ("StopThenPlay", "f=2,t=16,done=0"),
    ] {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _guard = clock.enter();

        let mut core = Core::new(ApproxTextEngine, size(px(300.0), px(300.0)));
        core.mount_root(&Root::new::<SameBatchStopPlayApp>(|| ()));
        let initial_batch = core.commit().expect("initial commit");
        core.run_component_tasks();
        let _ = core.commit();

        let mut text_nodes = std::collections::HashMap::new();
        let mut parents = std::collections::HashMap::new();
        for item in &initial_batch.items {
            match item {
                MountItem::Text { id, text, .. } => {
                    text_nodes.insert(*id, text.visible_text().into_owned());
                },
                MountItem::Insert { parent, child, .. } => {
                    parents.insert(*child, *parent);
                },
                _ => {},
            }
        }
        let btn = text_nodes
            .iter()
            .find(|(_, t)| t.as_str() == button_label)
            .and_then(|(id, _)| parents.get(id).copied())
            .expect("combo button id");
        let status_text_id = text_nodes
            .iter()
            .find(|(_, t)| t.starts_with("f="))
            .map(|(id, _)| *id)
            .expect("status text id");

        // First frame at 16ms, then advance 80ms without delivering a frame.
        clock.advance_to(clock.now() + Duration::from_millis(16));
        core.run_frame(clock.now());
        core.run_component_tasks();
        let _ = core.commit();

        clock.advance_to(clock.now() + Duration::from_millis(80));
        assert!(core.component_event(btn, nsh_core::EventKind::Press, &nsh_core::EventPayload::None));
        core.run_component_tasks();
        let _ = core.commit();
        assert!(core.wants_frame(), "{button_label}: must remain playing");

        // Advance 16ms and deliver frame.
        clock.advance_to(clock.now() + Duration::from_millis(16));
        core.run_frame(clock.now());
        core.run_component_tasks();
        let batch = core.commit().expect("commit after 16ms");
        let status = batch
            .items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if *id == status_text_id => {
                    Some(text.visible_text().into_owned())
                },
                _ => None,
            })
            .expect("status text");
        assert_eq!(
            status, expected_status,
            "{button_label}: pre-stop 80ms gap must not leak into restarted playback"
        );
        assert!(core.wants_frame(), "{button_label}: must not have completed early");
    }
}

// R5-3: Active frame intervals > 100ms (e.g. 4 x 250ms) advance full timeline duration while paused gaps stay excluded.
struct LowFpsTimelineApp;

impl Component for LowFpsTimelineApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let playing_prop = signal(true);
        let last_t = signal(0u32);
        let completes = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("t={},done={}", last_t.get(), completes.get())))
            .child(
                view()
                    .on_press(move || playing_prop.set(false))
                    .child(text("Pause")),
            )
            .child(
                view()
                    .on_press(move || playing_prop.set(true))
                    .child(text("Resume")),
            )
            .child(
                vec_anim()
                    .va_bytes(Some(make_sliding_va_bytes(1000, [255, 0, 0, 255], false)))
                    .playing(move || playing_prop.get())
                    .autoplay(true)
                    .speed(1.0)
                    .loop_playback(false)
                    .render_width(Some(32))
                    .render_height(Some(32))
                    .w(px(32.0))
                    .h(px(32.0))
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev {
                            last_t.set(*time_ms);
                        }
                    })
                    .on_complete(move || {
                        completes.update(|c| *c = c.saturating_add(1));
                    }),
            )
    }
}

#[test]
fn core_low_fps_frames_over_100ms_preserve_full_active_elapsed_time_and_exclude_paused_time() {
    let run_cadence = |frame_count: usize, step_ms: u64| {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _guard = clock.enter();

        let mut core = Core::new(ApproxTextEngine, size(px(300.0), px(300.0)));
        core.mount_root(&Root::new::<LowFpsTimelineApp>(|| ()));
        let initial_batch = core.commit().expect("initial commit");
        core.run_component_tasks();
        let _ = core.commit();

        let status_text_id = initial_batch
            .items
            .iter()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if text.visible_text().starts_with("t=") => Some(*id),
                _ => None,
            })
            .expect("status text id");

        let mut last_status = String::new();
        for _ in 0..frame_count {
            assert!(core.wants_frame(), "must want frame before 1000ms completion");
            clock.advance_to(clock.now() + Duration::from_millis(step_ms));
            core.run_frame(clock.now());
            core.run_component_tasks();
            if let Some(batch) = core.commit()
                && let Some(s) = batch.items.iter().rev().find_map(|item| match item {
                    MountItem::Text { id, text, .. } if *id == status_text_id => {
                        Some(text.visible_text().into_owned())
                    },
                    _ => None,
                })
            {
                last_status = s;
            }
        }
        assert_eq!(last_status, "t=1000,done=1");
        assert!(!core.wants_frame(), "must finish cleanly at 1000ms");
    };

    run_cadence(4, 250);
    run_cadence(10, 100);

    // Paused time remains excluded even with 250ms active frames.
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _guard = clock.enter();
    let mut core = Core::new(ApproxTextEngine, size(px(300.0), px(300.0)));
    core.mount_root(&Root::new::<LowFpsTimelineApp>(|| ()));
    let initial_batch = core.commit().expect("initial commit");
    core.run_component_tasks();
    let _ = core.commit();

    let mut text_nodes = std::collections::HashMap::new();
    let mut parents = std::collections::HashMap::new();
    for item in &initial_batch.items {
        match item {
            MountItem::Text { id, text, .. } => {
                text_nodes.insert(*id, text.visible_text().into_owned());
            },
            MountItem::Insert { parent, child, .. } => {
                parents.insert(*child, *parent);
            },
            _ => {},
        }
    }
    let pause_btn = text_nodes
        .iter()
        .find(|(_, t)| t.as_str() == "Pause")
        .and_then(|(id, _)| parents.get(id).copied())
        .expect("Pause button");
    let resume_btn = text_nodes
        .iter()
        .find(|(_, t)| t.as_str() == "Resume")
        .and_then(|(id, _)| parents.get(id).copied())
        .expect("Resume button");
    let status_text_id = text_nodes
        .iter()
        .find(|(_, t)| t.starts_with("t="))
        .map(|(id, _)| *id)
        .expect("status text");

    clock.advance_to(clock.now() + Duration::from_millis(250));
    core.run_frame(clock.now());
    core.run_component_tasks();
    let _ = core.commit();

    assert!(core.component_event(pause_btn, nsh_core::EventKind::Press, &nsh_core::EventPayload::None));
    core.run_component_tasks();
    let _ = core.commit();
    assert!(!core.wants_frame());

    // Advance 5 seconds while paused, then resume and deliver one 250ms frame -> t=500, done=0.
    clock.advance_to(clock.now() + Duration::from_secs(5));
    assert!(core.component_event(resume_btn, nsh_core::EventKind::Press, &nsh_core::EventPayload::None));
    core.run_component_tasks();
    let _ = core.commit();

    clock.advance_to(clock.now() + Duration::from_millis(250));
    core.run_frame(clock.now());
    core.run_component_tasks();
    let batch = core.commit().expect("commit after resume frame");
    let status = batch
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if *id == status_text_id => {
                Some(text.visible_text().into_owned())
            },
            _ => None,
        })
        .expect("status after resume");
    assert_eq!(status, "t=500,done=0");
    assert!(core.wants_frame());
}

// R5-4: Negative speed clamps to 0.0 on init, dynamic prop update, and `api.set_speed()`, stopping frame requests cleanly.
struct NegativeSpeedClampApp;

impl Component for NegativeSpeedClampApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let anim_ref = component_ref::<VecAnim>();
        let speed_prop = signal(-1.0_f32);
        let last_t = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("t={}", last_t.get())))
            .child(
                view()
                    .on_press(move || speed_prop.set(1.0))
                    .child(text("PropPos")),
            )
            .child(
                view()
                    .on_press(move || speed_prop.set(-2.0))
                    .child(text("PropNeg")),
            )
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.set_speed(-1.0);
                        }
                    })
                    .child(text("ApiNeg")),
            )
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.set_speed(1.0);
                        }
                    })
                    .child(text("ApiPos")),
            )
            .child(
                vec_anim()
                    .component_ref(&anim_ref)
                    .va_bytes(Some(make_sliding_va_bytes(1000, [255, 0, 0, 255], false)))
                    .playing(true)
                    .autoplay(true)
                    .speed(move || speed_prop.get())
                    .loop_playback(false)
                    .render_width(Some(32))
                    .render_height(Some(32))
                    .w(px(32.0))
                    .h(px(32.0))
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev {
                            last_t.set(*time_ms);
                        }
                    }),
            )
    }
}

#[test]
fn core_negative_speed_clamps_to_zero_on_init_prop_and_api_and_resumes_cleanly() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _guard = clock.enter();

    let mut core = Core::new(ApproxTextEngine, size(px(300.0), px(300.0)));
    core.mount_root(&Root::new::<NegativeSpeedClampApp>(|| ()));
    let initial_batch = core.commit().expect("initial commit");
    core.run_component_tasks();
    let _ = core.commit();

    // 1. Initial negative speed clamps to 0.0 -> wants_frame == false.
    assert!(!core.wants_frame(), "initial negative speed must clamp to 0.0");

    let mut text_nodes = std::collections::HashMap::new();
    let mut parents = std::collections::HashMap::new();
    for item in &initial_batch.items {
        match item {
            MountItem::Text { id, text, .. } => {
                text_nodes.insert(*id, text.visible_text().into_owned());
            },
            MountItem::Insert { parent, child, .. } => {
                parents.insert(*child, *parent);
            },
            _ => {},
        }
    }
    let find_btn = |label: &str| {
        text_nodes
            .iter()
            .find(|(_, t)| t.as_str() == label)
            .and_then(|(id, _)| parents.get(id).copied())
            .expect("button id")
    };
    let status_text_id = text_nodes
        .iter()
        .find(|(_, t)| t.starts_with("t="))
        .map(|(id, _)| *id)
        .expect("status text");

    let press = |core: &mut Core<ApproxTextEngine>, label: &str| {
        assert!(core.component_event(
            find_btn(label),
            nsh_core::EventKind::Press,
            &nsh_core::EventPayload::None
        ));
        core.run_component_tasks();
        let _ = core.commit();
    };

    // 2. Dynamic positive speed starts playing, deliver 16ms -> t=16.
    press(&mut core, "PropPos");
    assert!(core.wants_frame());
    clock.advance_to(clock.now() + Duration::from_millis(16));
    core.run_frame(clock.now());
    core.run_component_tasks();
    let _ = core.commit();

    // 3. Dynamic negative speed clamps to 0.0 -> wants_frame == false; 5s gap not counted on resume.
    press(&mut core, "PropNeg");
    assert!(!core.wants_frame(), "dynamic negative speed must clamp to 0.0");
    clock.advance_to(clock.now() + Duration::from_secs(5));
    press(&mut core, "PropPos");
    assert!(core.wants_frame());
    clock.advance_to(clock.now() + Duration::from_millis(16));
    core.run_frame(clock.now());
    core.run_component_tasks();
    let batch1 = core.commit().expect("commit after prop resume");
    let t1 = batch1
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if *id == status_text_id => {
                Some(text.visible_text().into_owned())
            },
            _ => None,
        })
        .expect("t after prop resume");
    assert_eq!(t1, "t=32");

    // 4. API `set_speed(-1.0)` clamps to 0.0 -> wants_frame == false; 5s gap not counted on resume.
    press(&mut core, "ApiNeg");
    assert!(!core.wants_frame(), "api.set_speed(-1.0) must clamp to 0.0");
    clock.advance_to(clock.now() + Duration::from_secs(5));
    press(&mut core, "ApiPos");
    assert!(core.wants_frame());
    clock.advance_to(clock.now() + Duration::from_millis(16));
    core.run_frame(clock.now());
    core.run_component_tasks();
    let batch2 = core.commit().expect("commit after api resume");
    let t2 = batch2
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if *id == status_text_id => {
                Some(text.visible_text().into_owned())
            },
            _ => None,
        })
        .expect("t after api resume");
    assert_eq!(t2, "t=48");
}

// R5-5: Non-simple Rig `VecAnimFit::Fill` (with per-node tint) preserves both halves on 256x2, 2x256, and tiled oversized virtual surfaces.
#[cfg(feature = "compiler")]
#[test]
fn rigged_non_simple_tinted_fill_fit_extreme_256x2_and_2x256_preserves_both_halves() {
    let rig_json = r##"{
      "nodes": [{ "name": "strip", "layer": "strip" }],
      "params": []
    }"##;

    let make_tinted_rig = |svg: &str, vw: f32, vh: f32| {
        let mut rig_asset = vecanim_compiler::compile_vector_rig(
            &[("strip", svg)],
            [0.0, 0.0, vw, vh],
            rig_json,
            vecanim_compiler::rig::RigCompileOptions::default(),
        )
        .expect("compile vector rig");
        if let IrPayload::Rigged(ref mut rig) = rig_asset.payload {
            for node in &mut rig.nodes {
                if matches!(node.kind, vecanim_ir::IrRigNodeKind::VectorRef { .. }) {
                    node.tint = [1.0, 0.5, 1.0];
                }
            }
            assert!(
                !vecanim_rig::is_pure_simple_vector_rig(rig),
                "tinted VectorRef must exercise non-simple FillStretch path"
            );
        }
        decode_va_bytes(&rig_asset.encode()).expect("VA01 roundtrip non-simple rig")
    };

    // 1. Wide 256x2 tinted rig -> 64x64 Fill (single proportional intermediate 8192x64).
    let wide_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 2" width="256" height="2"><rect x="0" y="0" width="256" height="1" fill="#ff0000"/><rect x="0" y="1" width="256" height="1" fill="#0000ff"/></svg>"##;
    let wide_rig = make_tinted_rig(wide_svg, 256.0, 2.0);
    let mut wide_state = VecAnimPlaybackState::for_asset(&wide_rig);
    let RenderedVecFrame::Rgba {
        width,
        height,
        pixels: wide_px,
    } = render_compiled_frame_fitted(&wide_rig, 64, 64, 0, 0.0, None, VecAnimFit::Fill, &mut wide_state)
        .expect("Fill non-simple 256x2 rig")
    else {
        panic!("expected RGBA");
    };
    assert_eq!((width, height), (64, 64));
    assert_eq!(&wide_px[(16 * 64 + 32) * 4..][..4], &[255, 0, 0, 255]);
    assert_eq!(&wide_px[(48 * 64 + 32) * 4..][..4], &[0, 0, 255, 255]);

    // 2. Tall 2x256 tinted rig -> 64x64 Fill.
    let tall_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 2 256" width="2" height="256"><rect x="0" y="0" width="1" height="256" fill="#ff0000"/><rect x="1" y="0" width="1" height="256" fill="#0000ff"/></svg>"##;
    let tall_rig = make_tinted_rig(tall_svg, 2.0, 256.0);
    let mut tall_state = VecAnimPlaybackState::for_asset(&tall_rig);
    let RenderedVecFrame::Rgba { pixels: tall_px, .. } =
        render_compiled_frame_fitted(&tall_rig, 64, 64, 0, 0.0, None, VecAnimFit::Fill, &mut tall_state)
            .expect("Fill non-simple 2x256 rig")
    else {
        panic!("expected RGBA");
    };
    assert_eq!(&tall_px[(32 * 64 + 16) * 4..][..4], &[255, 0, 0, 255]);
    assert_eq!(&tall_px[(32 * 64 + 48) * 4..][..4], &[0, 0, 255, 255]);

    // 3. Extreme tiled case: 16384x2 tinted rig -> 64x64 Fill (virtual 524288x64 = 33.5M px > 16.7M budget -> tiled path!).
    let huge_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16384 2" width="16384" height="2"><rect x="0" y="0" width="16384" height="1" fill="#ff0000"/><rect x="0" y="1" width="16384" height="1" fill="#0000ff"/></svg>"##;
    let huge_rig = make_tinted_rig(huge_svg, 16384.0, 2.0);
    let mut huge_state = VecAnimPlaybackState::for_asset(&huge_rig);
    let RenderedVecFrame::Rgba { pixels: huge_px, .. } =
        render_compiled_frame_fitted(&huge_rig, 64, 64, 0, 0.0, None, VecAnimFit::Fill, &mut huge_state)
            .expect("Tiled Fill non-simple 16384x2 rig")
    else {
        panic!("expected RGBA");
    };
    assert_eq!(&huge_px[(16 * 64 + 32) * 4..][..4], &[255, 0, 0, 255]);
    assert_eq!(&huge_px[(48 * 64 + 32) * 4..][..4], &[0, 0, 255, 255]);
}

// R5-6: Invalid Rig viewBox (zero, negative, NaN/Inf) returns `InvalidInput` without advancing simulation state.
#[cfg(feature = "compiler")]
#[test]
fn rigged_invalid_view_box_fails_without_advancing_simulation_for_contain_and_non_simple_fill() {
    let base_rig = decode_va_bytes(&make_breath_rig_va_bytes()).expect("decode Breath rig");
    let mut non_simple_rig = base_rig.clone();
    if let IrPayload::Rigged(ref mut rig) = non_simple_rig.payload {
        for node in &mut rig.nodes {
            if matches!(node.kind, vecanim_ir::IrRigNodeKind::VectorRef { .. }) {
                node.tint = [1.0, 0.5, 1.0];
            }
        }
    }

    for (label, template, fit) in [
        ("Contain", &base_rig, VecAnimFit::Contain),
        ("NonSimpleFill", &non_simple_rig, VecAnimFit::Fill),
    ] {
        for bad_vb in [
            [0.0, 0.0, 0.0, 100.0],
            [0.0, 0.0, 100.0, -10.0],
            [0.0, 0.0, f32::NAN, 100.0],
            [f32::INFINITY, 0.0, 100.0, 100.0],
        ] {
            let mut bad = template.clone();
            bad.view_box = bad_vb;
            let decoded_bad = decode_va_bytes(&bad.encode()).expect("VA01 roundtrip bad viewBox");
            let mut state = VecAnimPlaybackState::for_asset(&decoded_bad);
            let before_wave = state.rig_runtime.as_ref().unwrap().controllers.breath_wave;

            let err = render_compiled_frame_fitted(&decoded_bad, 64, 64, 0, 0.5, None, fit, &mut state)
                .expect_err("invalid rig viewBox must return InvalidInput");
            assert!(
                matches!(err, VecAnimError::InvalidInput(_)),
                "{label} {bad_vb:?}: expected InvalidInput, got {err:?}"
            );
            let after_wave = state.rig_runtime.as_ref().unwrap().controllers.breath_wave;
            assert_eq!(
                after_wave, before_wave,
                "{label} {bad_vb:?}: failed render must not advance rig simulation state"
            );

            // Retry with valid viewBox and dt=0 -> byte-identical to brand-new playback state.
            let RenderedVecFrame::Rgba { pixels: retry_px, .. } =
                render_compiled_frame_fitted(template, 64, 64, 0, 0.0, None, fit, &mut state)
                    .expect("valid retry after failed viewBox")
            else {
                panic!("expected RGBA");
            };
            let mut fresh = VecAnimPlaybackState::for_asset(template);
            let RenderedVecFrame::Rgba { pixels: fresh_px, .. } =
                render_compiled_frame_fitted(template, 64, 64, 0, 0.0, None, fit, &mut fresh)
                    .expect("fresh valid render")
            else {
                panic!("expected RGBA");
            };
            assert_eq!(retry_px, fresh_px, "{label} {bad_vb:?}: retry must match fresh state");
        }
    }
}

// R5-7: `VecAnimCompiler::render_frame_rgba` wraps cyclic offset overflow at `u32::MAX` for Loop and IntroLoop.
#[cfg(feature = "compiler")]
#[test]
fn module_render_frame_rgba_handles_u32_max_cyclic_offset_for_loop_and_intro_loop() {
    // 1. Delayed Loop SVG (offset=300ms, period=1000ms): u32::MAX % 1000 == 295 (NOT saturated 995!).
    let va_300 = VecAnimCompiler::compile_svg(DELAYED_LOOP_SVG_300MS.to_owned()).expect("compile 300ms SVG");
    let px_max = VecAnimCompiler::render_frame_rgba(va_300.clone(), 100, 100, Some(u32::MAX))
        .expect("render 300ms @u32::MAX");
    let px_295 =
        VecAnimCompiler::render_frame_rgba(va_300.clone(), 100, 100, Some(295)).expect("render 300ms @295");
    let px_995 = VecAnimCompiler::render_frame_rgba(va_300, 100, 100, Some(995)).expect("render 300ms @995");
    assert_eq!(px_max, px_295, "u32::MAX must map to cyclic phase 295ms");
    assert_ne!(px_max, px_995, "u32::MAX must not saturate to phase 995ms");

    // 2. Zero-offset Loop SVG control.
    let va_zero = VecAnimCompiler::compile_svg(ANIMATED_SVG.to_owned()).expect("compile zero-offset SVG");
    let z_max = VecAnimCompiler::render_frame_rgba(va_zero.clone(), 100, 100, Some(u32::MAX))
        .expect("zero-offset @u32::MAX");
    let z_295 = VecAnimCompiler::render_frame_rgba(va_zero, 100, 100, Some(295)).expect("zero-offset @295");
    assert_eq!(z_max, z_295);

    // 3. IntroLoop Vector VA01 (intro=200ms, loop=400ms, steady_offset=1000ms):
    //    steady logical = (u32::MAX - 200) % 400 = 295 -> logical 495ms (physical 1295ms).
    let mut flags = AssetFlags::default();
    flags.insert(AssetFlags::ANIMATED);
    flags.insert(AssetFlags::LOOPS);
    let shape = IrShape {
        geom: IrGeom::Rect {
            x: 0.0,
            y: 40.0,
            w: 20.0,
            h: 20.0,
            rx: 0.0,
            ry: 0.0,
        },
        fill: IrPaint::Solid(IrColor::rgba(255, 0, 0, 255)),
        fill_opacity: 1.0,
        fill_rule_evenodd: false,
        stroke: IrPaint::None,
        stroke_opacity: 1.0,
        stroke_width: 0.0,
        stroke_linecap: IrLineCap::Butt,
        stroke_linejoin: IrLineJoin::Miter,
        stroke_miterlimit: 4.0,
        stroke_dasharray: Vec::new(),
        stroke_dashoffset: 0.0,
        paint_order_stroke_first: false,
        transform: IDENTITY_TRANSFORM,
        opacity: 1.0,
        visible: true,
        clip_id: None,
        mask_id: None,
    };
    let track = IrTrack {
        target_node: 0,
        channel: IrChannel::RectX,
        timing: IrTrackTiming {
            begin_ms: 1000,
            dur_ms: 400,
            cycle_period_ms: Some(400),
            active_dur_ms: None,
            fill_forwards: false,
            fill_backwards: true,
            open_start_closed_end: false,
            direction: IrDirection::Normal,
        },
        keyframes: vec![
            IrKeyframe {
                time_ms: 0,
                easing: IrSegEasing::Linear,
                value: IrTrackValue::Scalar(0.0),
            },
            IrKeyframe {
                time_ms: 400,
                easing: IrSegEasing::Linear,
                value: IrTrackValue::Scalar(80.0),
            },
        ],
    };
    let intro_loop_va = CompiledAsset {
        flags,
        view_box: [0.0, 0.0, 100.0, 100.0],
        width: Some(100.0),
        height: Some(100.0),
        anim: Some(IrAnimHeader {
            spec: AnimationSpec::new(
                PlaybackMode::IntroLoop {
                    intro_ms: 200.0,
                    loop_ms: 400.0,
                    intro_frames: 2,
                },
                6,
            ),
            loop_steady_offset_ms: 1000,
            rest_anchor: RestAnchor::Start,
            bleed_fraction: 0.0,
        }),
        payload: IrPayload::Vector(IrScene {
            gradients: Vec::new(),
            clip_paths: Vec::new(),
            masks: Vec::new(),
            nodes: vec![IrNode::Shape(shape)],
            root_children: 0..1,
            static_pose_time_ms: Some(0),
            static_overrides: Vec::new(),
            tracks: vec![track],
        }),
    }
    .encode();

    let il_max = VecAnimCompiler::render_frame_rgba(intro_loop_va.clone(), 100, 100, Some(u32::MAX))
        .expect("IntroLoop @u32::MAX");
    let il_495 = VecAnimCompiler::render_frame_rgba(intro_loop_va.clone(), 100, 100, Some(495))
        .expect("IntroLoop @495");
    let il_200 =
        VecAnimCompiler::render_frame_rgba(intro_loop_va, 100, 100, Some(200)).expect("IntroLoop @200");
    assert_eq!(il_max, il_495, "IntroLoop u32::MAX must map to steady phase 495ms");
    assert_ne!(il_max, il_200);
}

// R5-8: Namespaced SVG root `<s:svg xmlns:s="http://www.w3.org/2000/svg">` updates only root and never modifies nested `<svg>`.
#[test]
fn baked_frames_namespaced_root_svg_updates_only_root_and_ignores_non_svg_root() {
    let nested_fragment = r##"<svg width="100" height="100" viewBox="0 0 200 100"
       preserveAspectRatio="none">
    <circle cx="100" cy="50" r="40"/>
  </svg>"##;
    let namespaced_svg = format!(
        r##"<s:svg xmlns:s="http://www.w3.org/2000/svg"
       xmlns="http://www.w3.org/2000/svg"
       viewBox="0 0 100 100"
       preserveAspectRatio="xMidYMid meet">
  {nested_fragment}
</s:svg>"##
    );

    let baked = CompiledAsset {
        flags: AssetFlags::default(),
        view_box: [0.0, 0.0, 100.0, 100.0],
        width: Some(100.0),
        height: Some(100.0),
        anim: None,
        payload: IrPayload::BakedFrames {
            static_svg: namespaced_svg,
            anim_frames: Vec::new(),
        },
    };
    let decoded = decode_va_bytes(&baked.encode()).expect("VA01 roundtrip namespaced BakedFrames");

    for (fit, expected_par) in [
        (VecAnimFit::Contain, "xMidYMid meet"),
        (VecAnimFit::Cover, "xMidYMid slice"),
        (VecAnimFit::Fill, "none"),
    ] {
        let mut state = VecAnimPlaybackState::for_asset(&decoded);
        let RenderedVecFrame::SvgMarkup(out) =
            render_compiled_frame_fitted(&decoded, 100, 100, 0, 0.0, None, fit, &mut state)
                .expect("render namespaced BakedFrames")
        else {
            panic!("expected SvgMarkup");
        };
        let root_end = out.find('>').expect("root closing >");
        let root_tag = &out[..=root_end];
        let body = &out[root_end + 1..];
        assert!(root_tag.starts_with("<s:svg"), "root tag must remain <s:svg: {root_tag}");
        assert!(
            root_tag.contains(&format!(r#"preserveAspectRatio="{expected_par}""#)),
            "root preserveAspectRatio must be {expected_par}: {root_tag}"
        );
        assert!(
            body.contains(nested_fragment),
            "nested <svg> must stay byte-for-byte intact: {body}"
        );

        #[cfg(feature = "compiler")]
        compile_svg_asset(&out)
            .unwrap_or_else(|e| panic!("output for {fit:?} must compile as valid SVG: {e}\n{out}"));
    }

    // Namespaced root WITHOUT preserveAspectRatio inserts cleanly right after `<s:svg`.
    let missing_attr_svg = r##"<s:svg xmlns:s="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><svg preserveAspectRatio="none" width="10" height="10"><rect width="10" height="10"/></svg></s:svg>"##;
    let decoded_missing = decode_va_bytes(
        &CompiledAsset {
            flags: AssetFlags::default(),
            view_box: [0.0, 0.0, 100.0, 100.0],
            width: Some(100.0),
            height: Some(100.0),
            anim: None,
            payload: IrPayload::BakedFrames {
                static_svg: missing_attr_svg.to_owned(),
                anim_frames: Vec::new(),
            },
        }
        .encode(),
    )
    .expect("VA01 roundtrip missing-attr namespaced SVG");
    let mut state = VecAnimPlaybackState::for_asset(&decoded_missing);
    let RenderedVecFrame::SvgMarkup(out_missing) =
        render_compiled_frame_fitted(&decoded_missing, 100, 100, 0, 0.0, None, VecAnimFit::Cover, &mut state)
            .expect("render missing-attr namespaced SVG")
    else {
        panic!("expected SvgMarkup");
    };
    assert!(out_missing.starts_with(r#"<s:svg preserveAspectRatio="xMidYMid slice" "#));
    assert!(out_missing.contains(r#"<svg preserveAspectRatio="none""#));
    #[cfg(feature = "compiler")]
    compile_svg_asset(&out_missing).expect("inserted attribute on <s:svg> must produce valid SVG");

    // Non-SVG root must NEVER descend into nested `<svg>`.
    let non_svg_root = r##"<wrapper><svg preserveAspectRatio="none" viewBox="0 0 10 10"/></wrapper>"##;
    let decoded_non_svg = decode_va_bytes(
        &CompiledAsset {
            flags: AssetFlags::default(),
            view_box: [0.0, 0.0, 10.0, 10.0],
            width: Some(10.0),
            height: Some(10.0),
            anim: None,
            payload: IrPayload::BakedFrames {
                static_svg: non_svg_root.to_owned(),
                anim_frames: Vec::new(),
            },
        }
        .encode(),
    )
    .expect("VA01 roundtrip non-SVG root");
    let mut state2 = VecAnimPlaybackState::for_asset(&decoded_non_svg);
    let RenderedVecFrame::SvgMarkup(out_non_svg) =
        render_compiled_frame_fitted(&decoded_non_svg, 10, 10, 0, 0.0, None, VecAnimFit::Cover, &mut state2)
            .expect("render non-SVG root")
    else {
        panic!("expected SvgMarkup");
    };
    assert_eq!(out_non_svg, non_svg_root);
}

// ============================================================================
// Regression tests for Round 6 findings (all 6 items, zero mocks)
// ============================================================================

// R6-1: Calling `api.set_rig_param()` from an unbatched `spawn` async task must not panic on `RefCell` borrow.
#[cfg(feature = "compiler")]
fn make_shiftx_rig_va_bytes() -> Vec<u8> {
    let rig_json = r##"{
      "nodes": [{ "name": "box", "layer": "box" }],
      "params": [{
        "name": "shiftX",
        "is_2d": false,
        "min": [0.0, 0.0],
        "max": [40.0, 0.0],
        "default": [0.0, 0.0],
        "axis_x": [0.0, 1.0],
        "bindings": [{ "node": "box", "target": "transform.t.x", "scalars": [0.0, 40.0] }]
      }]
    }"##;
    let box_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="100" height="100"><rect x="10" y="30" width="24" height="24" fill="#ef4444"/></svg>"##;
    vecanim_compiler::compile_vector_rig(
        &[("box", box_svg)],
        [0.0, 0.0, 100.0, 100.0],
        rig_json,
        vecanim_compiler::rig::RigCompileOptions::default(),
    )
    .expect("compile shiftX rig")
    .encode()
}

#[cfg(feature = "compiler")]
struct AsyncRigParamApp;

#[cfg(feature = "compiler")]
impl Component for AsyncRigParamApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let anim_ref = component_ref::<VecAnim>();
        let stage = signal("mounted".to_owned());
        let errors = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("stage={},err={}", stage.get(), errors.get())))
            .child(
                view()
                    .on_press(move || {
                        nsh_core::element::spawn(async move {
                            let _ = nsh_core::element::next_frame().await;
                            if let Some(api) = anim_ref.api::<VecAnimApi>() {
                                api.set_rig_param("shiftX".to_owned(), 40.0);
                                stage.set("async_shifted".to_owned());
                            }
                        });
                    })
                    .child(text("TriggerAsyncShift")),
            )
            .child(
                vec_anim()
                    .component_ref(&anim_ref)
                    .va_bytes(Some(make_shiftx_rig_va_bytes()))
                    .playing(false)
                    .autoplay(false)
                    .render_width(Some(100))
                    .render_height(Some(100))
                    .w(px(100.0))
                    .h(px(100.0))
                    .on_error(move |_: &VecAnimEvent| {
                        errors.update(|e| *e = e.saturating_add(1));
                    }),
            )
    }
}

#[cfg(feature = "compiler")]
#[test]
fn headless_async_spawn_set_rig_param_does_not_reenter_refcell_and_moves_puppet() {
    let mut cfg = EngineConfig::new(nsh_testing::windowed_root::<AsyncRigParamApp>());
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let mut app = nsh_testing::Headless::start(cfg).expect("start async rig param app");
    let latest_rgba = capture_latest_rgba(&mut app);

    app.wait_for("stage=mounted,err=0").expect("initial mount");
    let before = latest_rgba.lock().unwrap().clone().expect("initial rig frame");
    assert_eq!((before.0, before.1), (100, 100));
    assert_eq!(
        &before.2[(42 * 100 + 20) * 4..][..4],
        &[239, 68, 68, 255],
        "initial rect must cover x=20"
    );
    assert_eq!(before.2[(42 * 100 + 60) * 4 + 3], 0, "x=60 must start transparent");

    // Spawn an unbatched async task that awaits next_frame() and calls `set_rig_param`.
    app.press("TriggerAsyncShift").expect("spawn async shift task");
    app.wait(Duration::from_millis(32))
        .expect("advance frame for spawned async task");
    app.wait_for("stage=async_shifted,err=0")
        .expect("async set_rig_param must succeed without RefCell borrow panic");

    let after = latest_rgba.lock().unwrap().clone().expect("shifted rig frame");
    assert_eq!(
        after.2[(42 * 100 + 20) * 4 + 3],
        0,
        "after shiftX=40, old position x=20 must be transparent"
    );
    assert_eq!(
        &after.2[(42 * 100 + 60) * 4..][..4],
        &[239, 68, 68, 255],
        "after shiftX=40, rect must shift right by 40 user units to cover x=60"
    );
}

// R6-2: Same-batch `pause(); play();` and `set_speed(0.0); set_speed(1.0);` continue advancing cleanly to completion.
struct SameBatchPauseZeroSpeedResumeApp;

impl Component for SameBatchPauseZeroSpeedResumeApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let anim_ref = component_ref::<VecAnim>();
        let frames = signal(0u32);
        let last_t = signal(0u32);
        let completes = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || {
                format!("f={},t={},done={}", frames.get(), last_t.get(), completes.get())
            }))
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.pause();
                            api.play();
                        }
                    })
                    .child(text("PauseThenPlay")),
            )
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.set_speed(0.0);
                            api.set_speed(1.0);
                        }
                    })
                    .child(text("ZeroSpeedThenOne")),
            )
            .child(
                vec_anim()
                    .component_ref(&anim_ref)
                    .va_bytes(Some(make_sliding_va_bytes(1000, [255, 0, 0, 255], false)))
                    .playing(true)
                    .autoplay(true)
                    .loop_playback(false)
                    .render_width(Some(32))
                    .render_height(Some(32))
                    .w(px(32.0))
                    .h(px(32.0))
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev {
                            frames.update(|c| *c = c.saturating_add(1));
                            last_t.set(*time_ms);
                        }
                    })
                    .on_complete(move || {
                        completes.update(|c| *c = c.saturating_add(1));
                    }),
            )
    }
}

#[test]
fn core_same_batch_pause_play_and_zero_speed_restore_continue_advancing_to_completion() {
    for button_label in ["PauseThenPlay", "ZeroSpeedThenOne"] {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _guard = clock.enter();

        let mut core = Core::new(ApproxTextEngine, size(px(300.0), px(300.0)));
        core.mount_root(&Root::new::<SameBatchPauseZeroSpeedResumeApp>(|| ()));
        let initial_batch = core.commit().expect("initial commit");
        core.run_component_tasks();
        let _ = core.commit();

        let mut text_nodes = std::collections::HashMap::new();
        let mut parents = std::collections::HashMap::new();
        for item in &initial_batch.items {
            match item {
                MountItem::Text { id, text, .. } => {
                    text_nodes.insert(*id, text.visible_text().into_owned());
                },
                MountItem::Insert { parent, child, .. } => {
                    parents.insert(*child, *parent);
                },
                _ => {},
            }
        }
        let btn = text_nodes
            .iter()
            .find(|(_, t)| t.as_str() == button_label)
            .and_then(|(id, _)| parents.get(id).copied())
            .expect("combo button id");
        let status_text_id = text_nodes
            .iter()
            .find(|(_, t)| t.starts_with("f="))
            .map(|(id, _)| *id)
            .expect("status text id");

        let read_status = |batch: &nsh_core::MountBatch| {
            batch
                .items
                .iter()
                .rev()
                .find_map(|item| match item {
                    MountItem::Text { id, text, .. } if *id == status_text_id => {
                        Some(text.visible_text().into_owned())
                    },
                    _ => None,
                })
                .expect("updated status text")
        };

        // Frame 1 at 16ms.
        clock.advance_to(clock.now() + Duration::from_millis(16));
        core.run_frame(clock.now());
        core.run_component_tasks();
        let b1 = core.commit().expect("frame 1");
        assert_eq!(read_status(&b1), "f=1,t=16,done=0");

        // Trigger same-batch pause+play or zero-speed+restore.
        assert!(core.component_event(btn, nsh_core::EventKind::Press, &nsh_core::EventPayload::None));
        core.run_component_tasks();
        let _ = core.commit();
        assert!(core.wants_frame(), "{button_label}: must still want frames");

        // Next two 16ms frames must advance continuously to 32ms and 48ms (no permanent stall).
        clock.advance_to(clock.now() + Duration::from_millis(16));
        core.run_frame(clock.now());
        core.run_component_tasks();
        let b2 = core.commit().expect("frame 2");
        assert_eq!(read_status(&b2), "f=2,t=32,done=0");

        clock.advance_to(clock.now() + Duration::from_millis(16));
        core.run_frame(clock.now());
        core.run_component_tasks();
        let b3 = core.commit().expect("frame 3");
        assert_eq!(read_status(&b3), "f=3,t=48,done=0");

        // Advance remaining 952ms -> completes once and stops requesting frames.
        clock.advance_to(clock.now() + Duration::from_millis(952));
        core.run_frame(clock.now());
        core.run_component_tasks();
        let b4 = core.commit().expect("completion frame");
        assert_eq!(read_status(&b4), "f=4,t=1000,done=1");
        assert!(!core.wants_frame(), "{button_label}: must stop wanting frames after completion");
    }
}

// R6-3: Dynamic `direction` change (and simultaneous `direction` + `speed` change) settles elapsed time at old direction.
struct DynamicDirectionSettleApp;

impl Component for DynamicDirectionSettleApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let dir_prop = signal(1i32);
        let speed_prop = signal(1.0_f32);
        let last_t = signal(0u32);
        let completes = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("t={},done={}", last_t.get(), completes.get())))
            .child(
                view()
                    .on_press(move || dir_prop.set(-1))
                    .child(text("SetReverse")),
            )
            .child(view().on_press(move || dir_prop.set(1)).child(text("SetForward")))
            .child(
                view()
                    .on_press(move || {
                        dir_prop.set(-1);
                        speed_prop.set(2.0);
                    })
                    .child(text("SetReverseAnd2x")),
            )
            .child(
                vec_anim()
                    .va_bytes(Some(make_sliding_va_bytes(1000, [255, 0, 0, 255], false)))
                    .playing(true)
                    .autoplay(true)
                    .direction(move || dir_prop.get())
                    .speed(move || speed_prop.get())
                    .loop_playback(false)
                    .render_width(Some(32))
                    .render_height(Some(32))
                    .w(px(32.0))
                    .h(px(32.0))
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev {
                            last_t.set(*time_ms);
                        }
                    })
                    .on_complete(move || {
                        completes.update(|c| *c = c.saturating_add(1));
                    }),
            )
    }
}

struct ReverseStartDirectionSettleApp;

impl Component for ReverseStartDirectionSettleApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let dir_prop = signal(-1i32);
        let last_t = signal(1000u32);
        let completes = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("t={},done={}", last_t.get(), completes.get())))
            .child(view().on_press(move || dir_prop.set(1)).child(text("SetForward")))
            .child(
                vec_anim()
                    .va_bytes(Some(make_sliding_va_bytes(1000, [255, 0, 0, 255], false)))
                    .playing(true)
                    .autoplay(true)
                    .direction(move || dir_prop.get())
                    .loop_playback(false)
                    .render_width(Some(32))
                    .render_height(Some(32))
                    .w(px(32.0))
                    .h(px(32.0))
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev {
                            last_t.set(*time_ms);
                        }
                    })
                    .on_complete(move || {
                        completes.update(|c| *c = c.saturating_add(1));
                    }),
            )
    }
}

#[test]
fn core_dynamic_direction_change_settles_elapsed_time_at_old_direction() {
    // Case 1: Forward -> Reverse after 16ms frame + 80ms gap -> next 16ms frame lands at 16 + 80 - 16 = 80ms.
    {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _guard = clock.enter();
        let mut core = Core::new(ApproxTextEngine, size(px(300.0), px(300.0)));
        core.mount_root(&Root::new::<DynamicDirectionSettleApp>(|| ()));
        let initial_batch = core.commit().expect("initial commit");
        core.run_component_tasks();
        let _ = core.commit();

        let mut text_nodes = std::collections::HashMap::new();
        let mut parents = std::collections::HashMap::new();
        for item in &initial_batch.items {
            match item {
                MountItem::Text { id, text, .. } => {
                    text_nodes.insert(*id, text.visible_text().into_owned());
                },
                MountItem::Insert { parent, child, .. } => {
                    parents.insert(*child, *parent);
                },
                _ => {},
            }
        }
        let rev_btn = text_nodes
            .iter()
            .find(|(_, t)| t.as_str() == "SetReverse")
            .and_then(|(id, _)| parents.get(id).copied())
            .expect("SetReverse button");
        let status_id = text_nodes
            .iter()
            .find(|(_, t)| t.starts_with("t="))
            .map(|(id, _)| *id)
            .expect("status text");

        clock.advance_to(clock.now() + Duration::from_millis(16));
        core.run_frame(clock.now());
        core.run_component_tasks();
        let _ = core.commit();

        clock.advance_to(clock.now() + Duration::from_millis(80));
        assert!(core.component_event(rev_btn, nsh_core::EventKind::Press, &nsh_core::EventPayload::None));
        core.run_component_tasks();
        let _ = core.commit();

        clock.advance_to(clock.now() + Duration::from_millis(16));
        core.run_frame(clock.now());
        core.run_component_tasks();
        let b1 = core.commit().expect("commit at t=80");
        let s1 = b1
            .items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if *id == status_id => {
                    Some(text.visible_text().into_owned())
                },
                _ => None,
            })
            .expect("status at t=80");
        assert_eq!(s1, "t=80,done=0");
        assert!(core.wants_frame());

        // Remaining 80ms reverse -> reaches 0 and emits Complete once.
        clock.advance_to(clock.now() + Duration::from_millis(80));
        core.run_frame(clock.now());
        core.run_component_tasks();
        let b2 = core.commit().expect("commit at t=0");
        let s2 = b2
            .items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if *id == status_id => {
                    Some(text.visible_text().into_owned())
                },
                _ => None,
            })
            .expect("status at t=0");
        assert_eq!(s2, "t=0,done=1");
        assert!(!core.wants_frame());
    }

    // Case 2: Simultaneous direction=-1 + speed=2.0 in same batch -> settles once at old (dir=1, speed=1.0): 16 + 80 - 32 = 64ms.
    {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _guard = clock.enter();
        let mut core = Core::new(ApproxTextEngine, size(px(300.0), px(300.0)));
        core.mount_root(&Root::new::<DynamicDirectionSettleApp>(|| ()));
        let initial_batch = core.commit().expect("initial commit");
        core.run_component_tasks();
        let _ = core.commit();

        let mut text_nodes = std::collections::HashMap::new();
        let mut parents = std::collections::HashMap::new();
        for item in &initial_batch.items {
            match item {
                MountItem::Text { id, text, .. } => {
                    text_nodes.insert(*id, text.visible_text().into_owned());
                },
                MountItem::Insert { parent, child, .. } => {
                    parents.insert(*child, *parent);
                },
                _ => {},
            }
        }
        let combo_btn = text_nodes
            .iter()
            .find(|(_, t)| t.as_str() == "SetReverseAnd2x")
            .and_then(|(id, _)| parents.get(id).copied())
            .expect("SetReverseAnd2x button");
        let status_id = text_nodes
            .iter()
            .find(|(_, t)| t.starts_with("t="))
            .map(|(id, _)| *id)
            .expect("status text");

        clock.advance_to(clock.now() + Duration::from_millis(16));
        core.run_frame(clock.now());
        core.run_component_tasks();
        let _ = core.commit();

        clock.advance_to(clock.now() + Duration::from_millis(80));
        assert!(core.component_event(combo_btn, nsh_core::EventKind::Press, &nsh_core::EventPayload::None));
        core.run_component_tasks();
        let _ = core.commit();

        clock.advance_to(clock.now() + Duration::from_millis(16));
        core.run_frame(clock.now());
        core.run_component_tasks();
        let b = core.commit().expect("commit at t=64");
        let s = b
            .items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if *id == status_id => {
                    Some(text.visible_text().into_owned())
                },
                _ => None,
            })
            .expect("status at t=64");
        assert_eq!(s, "t=64,done=0");
    }

    // Case 3: Reverse -> Forward control (1000 - 16 - 80 + 16 = 920ms).
    {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _guard = clock.enter();
        let mut core = Core::new(ApproxTextEngine, size(px(300.0), px(300.0)));
        core.mount_root(&Root::new::<ReverseStartDirectionSettleApp>(|| ()));
        let initial_batch = core.commit().expect("initial commit");
        core.run_component_tasks();
        let _ = core.commit();

        let mut text_nodes = std::collections::HashMap::new();
        let mut parents = std::collections::HashMap::new();
        for item in &initial_batch.items {
            match item {
                MountItem::Text { id, text, .. } => {
                    text_nodes.insert(*id, text.visible_text().into_owned());
                },
                MountItem::Insert { parent, child, .. } => {
                    parents.insert(*child, *parent);
                },
                _ => {},
            }
        }
        let fwd_btn = text_nodes
            .iter()
            .find(|(_, t)| t.as_str() == "SetForward")
            .and_then(|(id, _)| parents.get(id).copied())
            .expect("SetForward button");
        let status_id = text_nodes
            .iter()
            .find(|(_, t)| t.starts_with("t="))
            .map(|(id, _)| *id)
            .expect("status text");

        clock.advance_to(clock.now() + Duration::from_millis(16));
        core.run_frame(clock.now());
        core.run_component_tasks();
        let _ = core.commit();

        clock.advance_to(clock.now() + Duration::from_millis(80));
        assert!(core.component_event(fwd_btn, nsh_core::EventKind::Press, &nsh_core::EventPayload::None));
        core.run_component_tasks();
        let _ = core.commit();

        clock.advance_to(clock.now() + Duration::from_millis(16));
        core.run_frame(clock.now());
        core.run_component_tasks();
        let b = core.commit().expect("commit at t=920");
        let s = b
            .items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if *id == status_id => {
                    Some(text.visible_text().into_owned())
                },
                _ => None,
            })
            .expect("status at t=920");
        assert_eq!(s, "t=920,done=0");
    }
}

// R6-4: Controlled `progress` prop cannot be overwritten by imperative seeks; clearing `progress` restores seeks & playback.
struct ControlledProgressPriorityApp;

impl Component for ControlledProgressPriorityApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let anim_ref = component_ref::<VecAnim>();
        let progress_prop = signal(Some(0.5_f32));
        let stage = signal("controlled".to_owned());

        view()
            .size_full()
            .flex_col()
            .child(text(move || stage.get()))
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.seek_ms(0);
                        }
                        stage.set("after_seek_ms".to_owned());
                    })
                    .child(text("SeekMs0")),
            )
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.seek(0.0);
                        }
                        stage.set("after_seek".to_owned());
                    })
                    .child(text("Seek0")),
            )
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.stop();
                        }
                        stage.set("after_stop".to_owned());
                    })
                    .child(text("Stop")),
            )
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.go_to_and_stop(0.0);
                        }
                        stage.set("after_goto_stop".to_owned());
                    })
                    .child(text("GoToStop0")),
            )
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.go_to_and_play(0.0);
                        }
                        stage.set("after_goto_play".to_owned());
                    })
                    .child(text("GoToPlay0")),
            )
            .child(
                view()
                    .on_press(move || {
                        progress_prop.set(None);
                        stage.set("uncontrolled".to_owned());
                    })
                    .child(text("ClearProgress")),
            )
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.play();
                        }
                        stage.set("playing".to_owned());
                    })
                    .child(text("ResumePlay")),
            )
            .child(
                vec_anim()
                    .component_ref(&anim_ref)
                    .va_bytes(Some(make_sliding_va_bytes(1000, [255, 0, 0, 255], false)))
                    .progress(move || progress_prop.get())
                    .playing(false)
                    .autoplay(false)
                    .loop_playback(false)
                    .render_width(Some(100))
                    .render_height(Some(100))
                    .w(px(100.0))
                    .h(px(100.0)),
            )
    }
}

#[test]
fn headless_controlled_progress_cannot_be_overwritten_by_imperative_seeks_and_resumes_when_cleared() {
    let mut cfg = EngineConfig::new(nsh_testing::windowed_root::<ControlledProgressPriorityApp>());
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let mut app = nsh_testing::Headless::start(cfg).expect("start controlled progress app");
    let latest_rgba = capture_latest_rgba(&mut app);

    let assert_at_center = |label: &str| {
        let frame = latest_rgba.lock().unwrap().clone().expect("RGBA frame");
        assert_eq!((frame.0, frame.1), (100, 100));
        assert_eq!(
            &frame.2[(50 * 100 + 50) * 4..][..4],
            &[255, 0, 0, 255],
            "{label}: controlled progress=0.5 must keep center pixel red"
        );
        assert_eq!(
            frame.2[(50 * 100 + 15) * 4 + 3],
            0,
            "{label}: controlled progress=0.5 must keep start position x=15 transparent"
        );
    };

    app.wait_for("controlled").expect("initial mount");
    assert_at_center("initial");

    for (btn, stage) in [
        ("SeekMs0", "after_seek_ms"),
        ("Seek0", "after_seek"),
        ("Stop", "after_stop"),
        ("GoToPlay0", "after_goto_play"),
        ("GoToStop0", "after_goto_stop"),
    ] {
        app.press(btn).expect("press imperative command while controlled");
        app.wait_for(stage).expect("command settled");
        app.wait(Duration::from_millis(50))
            .expect("tick while controlled");
        assert_at_center(btn);
    }

    // Clear controlled progress -> imperative seek_ms(0) and playback now take effect!
    app.press("ClearProgress").expect("clear progress prop");
    app.wait_for("uncontrolled").expect("uncontrolled mode");
    app.press("SeekMs0").expect("seek to 0ms after clearing progress");
    app.wait_for("after_seek_ms").expect("seek_ms(0) settled");
    let at_start = latest_rgba.lock().unwrap().clone().expect("frame at t=0");
    assert_eq!(
        &at_start.2[(50 * 100 + 15) * 4..][..4],
        &[255, 0, 0, 255],
        "after clearing progress, seek_ms(0) must move rect to start x=15"
    );
    assert_eq!(at_start.2[(50 * 100 + 50) * 4 + 3], 0);

    // Normal playback resumes from t=0 and advances all the way to the end (x=66..90).
    app.press("ResumePlay").expect("resume play");
    app.wait_for("playing").expect("playing settled");
    app.wait(Duration::from_millis(1000))
        .expect("advance to end of 1000ms playback");
    let at_end = latest_rgba.lock().unwrap().clone().expect("frame after playback");
    assert_eq!(
        &at_end.2[(50 * 100 + 75) * 4..][..4],
        &[255, 0, 0, 255],
        "after clearing progress and playing, rect must advance to end x=66..90"
    );
    assert_eq!(at_end.2[(50 * 100 + 15) * 4 + 3], 0);
}

// R6-5: Prefixed SVG root BakedFrames emitted by `<VecAnim>` pass NSH `decode_data_uri` + `nsh_core::svg::sniff()` + rasterization.
struct PrefixedWithDefaultNsApp;
impl Component for PrefixedWithDefaultNsApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let svg = r##"<s:svg xmlns:s="http://www.w3.org/2000/svg"
       xmlns="http://www.w3.org/2000/svg"
       viewBox="0 0 100 100"
       preserveAspectRatio="xMidYMid meet">
  <svg width="100" height="100" viewBox="0 0 200 100" preserveAspectRatio="none">
    <circle cx="100" cy="50" r="40" fill="#ff0000"/>
  </svg>
</s:svg>"##;
        let va = CompiledAsset {
            flags: AssetFlags::default(),
            view_box: [0.0, 0.0, 100.0, 100.0],
            width: Some(100.0),
            height: Some(100.0),
            anim: None,
            payload: IrPayload::BakedFrames {
                static_svg: svg.to_owned(),
                anim_frames: Vec::new(),
            },
        }
        .encode();
        vec_anim()
            .va_bytes(Some(va))
            .fit(VecAnimFit::Cover)
            .playing(false)
            .autoplay(false)
            .w(px(100.0))
            .h(px(100.0))
    }
}

struct PrefixedOnlyNsApp;
impl Component for PrefixedOnlyNsApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let svg = r##"<s:svg xmlns:s="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><s:rect x="10" y="10" width="80" height="80" fill="#00ff00"/></s:svg>"##;
        let va = CompiledAsset {
            flags: AssetFlags::default(),
            view_box: [0.0, 0.0, 100.0, 100.0],
            width: Some(100.0),
            height: Some(100.0),
            anim: None,
            payload: IrPayload::BakedFrames {
                static_svg: svg.to_owned(),
                anim_frames: Vec::new(),
            },
        }
        .encode();
        vec_anim()
            .va_bytes(Some(va))
            .playing(false)
            .autoplay(false)
            .w(px(100.0))
            .h(px(100.0))
    }
}

struct PlainRootBakedApp;
impl Component for PlainRootBakedApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><rect x="10" y="10" width="80" height="80" fill="#0000ff"/></svg>"##;
        let va = CompiledAsset {
            flags: AssetFlags::default(),
            view_box: [0.0, 0.0, 100.0, 100.0],
            width: Some(100.0),
            height: Some(100.0),
            anim: None,
            payload: IrPayload::BakedFrames {
                static_svg: svg.to_owned(),
                anim_frames: Vec::new(),
            },
        }
        .encode();
        vec_anim()
            .va_bytes(Some(va))
            .playing(false)
            .autoplay(false)
            .w(px(100.0))
            .h(px(100.0))
    }
}

#[test]
fn headless_namespaced_root_svg_baked_frames_pass_nsh_data_uri_decode_sniff_and_raster() {
    let extract_svg_bytes = |mount: Root| -> Vec<u8> {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _guard = clock.enter();
        let mut core = Core::new(ApproxTextEngine, size(px(100.0), px(100.0)));
        core.mount_root(&mount);
        let batch = core.commit().expect("initial commit");
        let (uri, bytes) = batch
            .items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Image {
                    source: Some(source), ..
                } if source.uri.starts_with("data:image/svg+xml") => {
                    let bytes = if let Some(data) = &source.data {
                        data.bytes().to_vec()
                    } else {
                        let (mime, decoded) =
                            nsh_core::image::decode_data_uri(&source.uri).expect("NSH decode_data_uri");
                        assert_eq!(mime, "image/svg+xml");
                        decoded
                    };
                    Some((source.uri.to_string(), bytes))
                },
                _ => None,
            })
            .expect("mounted SVG image source");
        assert!(
            uri.starts_with("data:image/svg+xml"),
            "mounted SVG must use SVG data URI scheme, got {uri}"
        );
        assert!(
            nsh_core::svg::sniff(&bytes),
            "NSH svg::sniff must accept mounted SVG bytes: {}",
            String::from_utf8_lossy(&bytes)
        );
        bytes
    };

    // Case 1: `<s:svg xmlns:s="..." xmlns="...">` with nested `<svg preserveAspectRatio="none">`.
    let bytes1 = extract_svg_bytes(Root::new::<PrefixedWithDefaultNsApp>(|| ()));
    let text1 = std::str::from_utf8(&bytes1).expect("UTF-8 SVG 1");
    assert!(text1.contains(r#"preserveAspectRatio="xMidYMid slice""#));
    assert!(text1.contains(r#"preserveAspectRatio="none""#));

    // Case 2: `<s:svg xmlns:s="...">` with prefixed `<s:rect>` and no default `xmlns`.
    let bytes2 = extract_svg_bytes(Root::new::<PrefixedOnlyNsApp>(|| ()));
    let text2 = std::str::from_utf8(&bytes2).expect("UTF-8 SVG 2");
    assert!(text2.contains(r#"xmlns="http://www.w3.org/2000/svg""#));
    assert!(text2.contains(r#"xmlns:s="http://www.w3.org/2000/svg""#));

    // Case 3: Plain `<svg>` control.
    let bytes3 = extract_svg_bytes(Root::new::<PlainRootBakedApp>(|| ()));
    let text3 = std::str::from_utf8(&bytes3).expect("UTF-8 SVG 3");

    #[cfg(feature = "compiler")]
    {
        // Case 1 contains nested `<svg>` -> compiles cleanly as valid XML/SVG (BakedFrames).
        compile_svg_asset(text1)
            .unwrap_or_else(|e| panic!("prefixed_nested normalized SVG must compile: {e}\n{text1}"));

        // Cases 2 and 3 lower directly to Vector and rasterize to opaque expected pixels.
        for (label, svg_text, expected_rgb) in [
            ("prefixed_only", text2, [0, 255, 0, 255]),
            ("plain_svg", text3, [0, 0, 255, 255]),
        ] {
            let compiled = compile_svg_asset(svg_text)
                .unwrap_or_else(|e| panic!("{label}: normalized SVG must compile: {e}\n{svg_text}"));
            let px = render_compiled_frame_rgba(&compiled, 100, 100, 0, None).expect("rasterize SVG");
            assert!(
                px.as_chunks::<4>().0.contains(&expected_rgb),
                "{label}: rasterized SVG must contain opaque expected pixels {expected_rgb:?}"
            );
        }
    }
    #[cfg(not(feature = "compiler"))]
    {
        let _ = text3;
    }
}

// R6-6: `NO_DERIVATIVES` BakedFrames assets skip `apply_svg_preserve_aspect` and preserve exact original SVG bytes.
#[cfg(feature = "compiler")]
#[test]
fn no_derivatives_baked_frames_preserves_original_svg_bytes_across_all_fits() {
    let svg_with_par = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 50" preserveAspectRatio="none"><rect width="100" height="50" fill="#16a34a"/></svg>"##;
    let svg_without_par = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 50"><rect width="100" height="50" fill="#2563eb"/></svg>"##;

    let nd_opts = vecanim_compiler::CompileOptions {
        no_derivatives: true,
        prefer_vector: true,
    };

    for (label, raw_svg) in [("with_par", svg_with_par), ("without_par", svg_without_par)] {
        let compiled = vecanim_compiler::compile_svg(raw_svg, nd_opts).expect("compile NO_DERIVATIVES SVG");
        let decoded = decode_va_bytes(&compiled.encode()).expect("VA01 roundtrip NO_DERIVATIVES");
        assert!(decoded.is_no_derivatives(), "{label}: must preserve NO_DERIVATIVES flag");

        for fit in [VecAnimFit::Contain, VecAnimFit::Cover, VecAnimFit::Fill] {
            let mut state = VecAnimPlaybackState::for_asset(&decoded);
            let RenderedVecFrame::SvgMarkup(out) =
                render_compiled_frame_fitted(&decoded, 100, 100, 0, 0.0, None, fit, &mut state)
                    .expect("render NO_DERIVATIVES BakedFrames")
            else {
                panic!("{label}: expected SvgMarkup");
            };
            assert_eq!(
                out, raw_svg,
                "{label} ({fit:?}): NO_DERIVATIVES SVG must be preserved byte-for-byte without preserveAspectRatio rewrite"
            );
        }
    }

    // Control: regular BakedFrames (without NO_DERIVATIVES) still adapts preserveAspectRatio per fit.
    let regular_opts = vecanim_compiler::CompileOptions {
        no_derivatives: false,
        prefer_vector: false,
    };
    let regular = decode_va_bytes(
        &vecanim_compiler::compile_svg(svg_with_par, regular_opts)
            .expect("compile regular BakedFrames")
            .encode(),
    )
    .expect("VA01 roundtrip regular BakedFrames");
    assert!(!regular.is_no_derivatives());
    let mut state = VecAnimPlaybackState::for_asset(&regular);
    let RenderedVecFrame::SvgMarkup(out_contain) =
        render_compiled_frame_fitted(&regular, 100, 100, 0, 0.0, None, VecAnimFit::Contain, &mut state)
            .expect("render regular Contain")
    else {
        panic!("expected SvgMarkup");
    };
    assert!(out_contain.contains(r#"preserveAspectRatio="xMidYMid meet""#));
}

// ============================================================================
// Regression tests for Round 7 findings (all 6 in-repo fixes, zero mocks)
// ============================================================================

// R7-1 (Report #3): Out-of-order late display frame timestamp (`now < prev`) is discarded without rewinding `last_tick`.
struct LateFrameClockApp;

impl Component for LateFrameClockApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let anim_ref = component_ref::<VecAnim>();
        let last_t = signal(0u32);
        let completes = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("t={},done={}", last_t.get(), completes.get())))
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.set_speed(2.0);
                        }
                    })
                    .child(text("SetSpeed2")),
            )
            .child(
                vec_anim()
                    .component_ref(&anim_ref)
                    .va_bytes(Some(make_sliding_va_bytes(1000, [255, 0, 0, 255], false)))
                    .playing(true)
                    .autoplay(true)
                    .speed(1.0)
                    .loop_playback(false)
                    .render_width(Some(32))
                    .render_height(Some(32))
                    .w(px(32.0))
                    .h(px(32.0))
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev {
                            last_t.set(*time_ms);
                        }
                    })
                    .on_complete(move || {
                        completes.update(|c| *c = c.saturating_add(1));
                    }),
            )
    }
}

#[test]
fn core_late_out_of_order_frame_timestamp_does_not_rewind_clock() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _guard = clock.enter();
    let t0 = clock.now();

    let mut core = Core::new(ApproxTextEngine, size(px(300.0), px(300.0)));
    core.mount_root(&Root::new::<LateFrameClockApp>(|| ()));
    let initial_batch = core.commit().expect("initial commit");
    core.run_component_tasks();
    let _ = core.commit();

    let mut text_nodes = std::collections::HashMap::new();
    let mut parents = std::collections::HashMap::new();
    for item in &initial_batch.items {
        match item {
            MountItem::Text { id, text, .. } => {
                text_nodes.insert(*id, text.visible_text().into_owned());
            },
            MountItem::Insert { parent, child, .. } => {
                parents.insert(*child, *parent);
            },
            _ => {},
        }
    }
    let speed_btn = text_nodes
        .iter()
        .find(|(_, t)| t.as_str() == "SetSpeed2")
        .and_then(|(id, _)| parents.get(id).copied())
        .expect("SetSpeed2 button");
    let status_id = text_nodes
        .iter()
        .find(|(_, t)| t.starts_with("t="))
        .map(|(id, _)| *id)
        .expect("status text");

    // Frame 1 at 16ms -> time_ms=16, last_tick=16ms.
    clock.advance_to(t0 + Duration::from_millis(16));
    core.run_frame(t0 + Duration::from_millis(16));
    core.run_component_tasks();
    let _ = core.commit();

    // Advance clock to 100ms and change speed to 2.0 -> settles to 100ms, last_tick=100ms.
    clock.advance_to(t0 + Duration::from_millis(100));
    assert!(core.component_event(speed_btn, nsh_core::EventKind::Press, &nsh_core::EventPayload::None));
    core.run_component_tasks();
    let _ = core.commit();

    // Late queued display frame arrives with earlier timestamp 90ms (< 100ms) -> must be ignored without rewinding last_tick!
    core.run_frame(t0 + Duration::from_millis(90));
    core.run_component_tasks();
    let _ = core.commit();

    // Next frame arrives at 116ms -> 100 + (116 - 100) * 2 = 132ms (NOT 152ms!).
    clock.advance_to(t0 + Duration::from_millis(116));
    core.run_frame(t0 + Duration::from_millis(116));
    core.run_component_tasks();
    let batch = core.commit().expect("commit at 116ms");
    let status = batch
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if *id == status_id => Some(text.visible_text().into_owned()),
            _ => None,
        })
        .expect("status text");
    assert_eq!(status, "t=132,done=0");
}

// R7-2 (Report #4): Same-batch source swap + `playing=true` starts playback regardless of write order, while source-only stays paused.
struct SameBatchSourceAndPlayingApp;

impl Component for SameBatchSourceAndPlayingApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let va_a = make_sliding_va_bytes(1000, [255, 0, 0, 255], false);
        let va_b = make_sliding_va_bytes(800, [0, 0, 255, 255], false);
        let va_b2 = va_b.clone();
        let va_b3 = va_b.clone();
        let va_prop = signal(Some(va_a));
        let playing_prop = signal(false);
        let ready = signal(0u32);
        let last_t = signal(0u32);

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("ready={},t={}", ready.get(), last_t.get())))
            .child(
                view()
                    .on_press(move || {
                        playing_prop.set(true);
                        va_prop.set(Some(va_b.clone()));
                    })
                    .child(text("PlayingThenSource")),
            )
            .child(
                view()
                    .on_press(move || {
                        va_prop.set(Some(va_b2.clone()));
                        playing_prop.set(true);
                    })
                    .child(text("SourceThenPlaying")),
            )
            .child(
                view()
                    .on_press(move || {
                        va_prop.set(Some(va_b3.clone()));
                    })
                    .child(text("SourceOnly")),
            )
            .child(
                vec_anim()
                    .va_bytes(move || va_prop.get())
                    .playing(move || playing_prop.get())
                    .autoplay(false)
                    .loop_playback(false)
                    .render_width(Some(32))
                    .render_height(Some(32))
                    .w(px(32.0))
                    .h(px(32.0))
                    .on_ready(move |_: &VecAnimEvent| {
                        ready.update(|c| *c = c.saturating_add(1));
                    })
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev {
                            last_t.set(*time_ms);
                        }
                    }),
            )
    }
}

#[test]
fn core_same_batch_source_swap_and_playing_enable_is_order_independent() {
    for (button_label, should_play) in [
        ("PlayingThenSource", true),
        ("SourceThenPlaying", true),
        ("SourceOnly", false),
    ] {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _guard = clock.enter();

        let mut core = Core::new(ApproxTextEngine, size(px(300.0), px(300.0)));
        core.mount_root(&Root::new::<SameBatchSourceAndPlayingApp>(|| ()));
        let initial_batch = core.commit().expect("initial commit");
        core.run_component_tasks();
        let _ = core.commit();
        assert!(!core.wants_frame(), "{button_label}: initial autoplay=false must be paused");

        let mut text_nodes = std::collections::HashMap::new();
        let mut parents = std::collections::HashMap::new();
        for item in &initial_batch.items {
            match item {
                MountItem::Text { id, text, .. } => {
                    text_nodes.insert(*id, text.visible_text().into_owned());
                },
                MountItem::Insert { parent, child, .. } => {
                    parents.insert(*child, *parent);
                },
                _ => {},
            }
        }
        let btn = text_nodes
            .iter()
            .find(|(_, t)| t.as_str() == button_label)
            .and_then(|(id, _)| parents.get(id).copied())
            .expect("action button");
        let status_id = text_nodes
            .iter()
            .find(|(_, t)| t.starts_with("ready="))
            .map(|(id, _)| *id)
            .expect("status text");

        assert!(core.component_event(btn, nsh_core::EventKind::Press, &nsh_core::EventPayload::None));
        core.run_component_tasks();
        let b1 = core.commit().expect("commit after swap");
        let s1 = b1
            .items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if *id == status_id => {
                    Some(text.visible_text().into_owned())
                },
                _ => None,
            })
            .expect("status after swap");
        assert_eq!(s1, "ready=2,t=0");
        assert_eq!(core.wants_frame(), should_play, "{button_label}: wants_frame mismatch");

        if should_play {
            clock.advance_to(clock.now() + Duration::from_millis(16));
            core.run_frame(clock.now());
            core.run_component_tasks();
            let b2 = core.commit().expect("commit after 16ms frame");
            let s2 = b2
                .items
                .iter()
                .rev()
                .find_map(|item| match item {
                    MountItem::Text { id, text, .. } if *id == status_id => {
                        Some(text.visible_text().into_owned())
                    },
                    _ => None,
                })
                .expect("status after 16ms");
            assert_eq!(s2, "ready=2,t=16");
        }
    }
}

// R7-3 (Report #5): Speed/direction settlement reaching end emits terminal `Frame(100)` before `Complete`.
struct SettlementTerminalFrameApp;

impl Component for SettlementTerminalFrameApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let anim_ref = component_ref::<VecAnim>();
        let dir_prop = signal(1i32);
        let events = signal(String::new());

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("ev={}", events.get())))
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.set_speed(2.0);
                        }
                    })
                    .child(text("SetSpeed2")),
            )
            .child(
                view()
                    .on_press(move || dir_prop.set(-1))
                    .child(text("SetReverse")),
            )
            .child(
                vec_anim()
                    .component_ref(&anim_ref)
                    .va_bytes(Some(make_sliding_va_bytes(100, [255, 0, 0, 255], false)))
                    .playing(true)
                    .autoplay(true)
                    .direction(move || dir_prop.get())
                    .loop_playback(false)
                    .render_width(Some(32))
                    .render_height(Some(32))
                    .w(px(32.0))
                    .h(px(32.0))
                    .on_frame(move |ev: &VecAnimEvent| {
                        if let VecAnimEvent::Frame { time_ms, .. } = ev {
                            events.update(|log| {
                                if !log.is_empty() {
                                    log.push(',');
                                }
                                log.push_str(&format!("F:{time_ms}"));
                            });
                        }
                    })
                    .on_complete(move || {
                        events.update(|log| {
                            if !log.is_empty() {
                                log.push(',');
                            }
                            log.push('C');
                        });
                    }),
            )
    }
}

#[test]
fn core_speed_or_direction_settlement_reaching_end_emits_terminal_frame_before_complete() {
    for button_label in ["SetSpeed2", "SetReverse"] {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _guard = clock.enter();

        let mut core = Core::new(ApproxTextEngine, size(px(300.0), px(300.0)));
        core.mount_root(&Root::new::<SettlementTerminalFrameApp>(|| ()));
        let initial_batch = core.commit().expect("initial commit");
        core.run_component_tasks();
        let _ = core.commit();

        let mut text_nodes = std::collections::HashMap::new();
        let mut parents = std::collections::HashMap::new();
        for item in &initial_batch.items {
            match item {
                MountItem::Text { id, text, .. } => {
                    text_nodes.insert(*id, text.visible_text().into_owned());
                },
                MountItem::Insert { parent, child, .. } => {
                    parents.insert(*child, *parent);
                },
                _ => {},
            }
        }
        let btn = text_nodes
            .iter()
            .find(|(_, t)| t.as_str() == button_label)
            .and_then(|(id, _)| parents.get(id).copied())
            .expect("setter button");
        let log_id = text_nodes
            .iter()
            .find(|(_, t)| t.starts_with("ev="))
            .map(|(id, _)| *id)
            .expect("event log text");

        // Deliver frame at 80ms -> ev=F:80.
        clock.advance_to(clock.now() + Duration::from_millis(80));
        core.run_frame(clock.now());
        core.run_component_tasks();
        let _ = core.commit();

        // Advance clock to 110ms (past 100ms duration) WITHOUT a display frame, then change speed/direction.
        clock.advance_to(clock.now() + Duration::from_millis(30));
        assert!(core.component_event(btn, nsh_core::EventKind::Press, &nsh_core::EventPayload::None));
        core.run_component_tasks();
        let batch = core.commit().expect("commit after terminal settlement");
        let log = batch
            .items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if *id == log_id => Some(text.visible_text().into_owned()),
                _ => None,
            })
            .expect("event log");
        assert_eq!(
            log, "ev=F:80,F:100,C",
            "{button_label}: terminal settlement must emit Frame(100) before Complete, once each"
        );
        assert!(!core.wants_frame());
    }
}

// R7-4 (Report #6): Rewritable `BakedFrames` sets root `width`/`height` to target viewport so `Cover` does not double-crop.
struct BakedCoverViewportApp;

impl Component for BakedCoverViewportApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100" viewBox="0 0 100 100"><rect x="0" y="0" width="100" height="12" fill="#ff0000"/><rect x="0" y="88" width="100" height="12" fill="#0000ff"/></svg>"##;
        let va = CompiledAsset {
            flags: AssetFlags::default(),
            view_box: [0.0, 0.0, 100.0, 100.0],
            width: Some(200.0),
            height: Some(100.0),
            anim: None,
            payload: IrPayload::BakedFrames {
                static_svg: svg.to_owned(),
                anim_frames: Vec::new(),
            },
        }
        .encode();
        vec_anim()
            .va_bytes(Some(va))
            .fit(VecAnimFit::Cover)
            .playing(false)
            .autoplay(false)
            .render_width(Some(100))
            .render_height(Some(100))
            .w(px(100.0))
            .h(px(100.0))
    }
}

#[test]
fn baked_frames_cover_updates_root_viewport_dimensions_preventing_double_crop() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _guard = clock.enter();
    let mut core = Core::new(ApproxTextEngine, size(px(100.0), px(100.0)));
    core.mount_root(&Root::new::<BakedCoverViewportApp>(|| ()));
    let batch = core.commit().expect("initial commit");
    let svg_bytes = batch
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Image {
                source: Some(source), ..
            } => source.data.as_ref().map(|d| d.bytes().to_vec()),
            _ => None,
        })
        .expect("mounted BakedFrames SVG bytes");
    assert!(nsh_core::svg::sniff(&svg_bytes));
    let svg_text = std::str::from_utf8(&svg_bytes).expect("UTF-8 SVG");
    let root_end = svg_text.find('>').expect("root >");
    let root_tag = &svg_text[..=root_end];
    assert!(
        root_tag.contains(r#"width="100""#),
        "root width must match target 100: {root_tag}"
    );
    assert!(
        root_tag.contains(r#"height="100""#),
        "root height must match target 100: {root_tag}"
    );
    assert!(
        root_tag.contains(r#"preserveAspectRatio="xMidYMid slice""#),
        "root preserveAspectRatio must be slice: {root_tag}"
    );

    let raster = nsh_core::svg::rasterize(&svg_bytes, 100).expect("rasterize adapted SVG via nsh_core::svg");
    assert_eq!(raster.width, 100);
    assert_eq!(raster.height, 100);
    assert_eq!(
        &raster.pixels[(6 * 100 + 50) * 4..][..4],
        &[255, 0, 0, 255],
        "top red marker must stay visible without double-cropping"
    );
    assert_eq!(
        &raster.pixels[(94 * 100 + 50) * 4..][..4],
        &[0, 0, 255, 255],
        "bottom blue marker must stay visible without double-cropping"
    );
}

// R7-5 (Report #7): Prefixed SVG root with a foreign default `xmlns="urn:metadata"` passes NSH sniff and preserves namespaces.
struct PrefixedForeignDefaultNsApp;

impl Component for PrefixedForeignDefaultNsApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let svg = r##"<s:svg xmlns:s="http://www.w3.org/2000/svg" xmlns="urn:metadata" viewBox="0 0 100 100"><metadata><title>doc</title></metadata><s:g><custom/><s:rect x="10" y="10" width="80" height="80" fill="#00ff00"/></s:g></s:svg>"##;
        let va = CompiledAsset {
            flags: AssetFlags::default(),
            view_box: [0.0, 0.0, 100.0, 100.0],
            width: Some(100.0),
            height: Some(100.0),
            anim: None,
            payload: IrPayload::BakedFrames {
                static_svg: svg.to_owned(),
                anim_frames: Vec::new(),
            },
        }
        .encode();
        vec_anim()
            .va_bytes(Some(va))
            .playing(false)
            .autoplay(false)
            .render_width(Some(100))
            .render_height(Some(100))
            .w(px(100.0))
            .h(px(100.0))
    }
}

#[test]
fn headless_prefixed_svg_with_foreign_default_xmlns_passes_nsh_sniff_and_preserves_namespaces() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _guard = clock.enter();
    let mut core = Core::new(ApproxTextEngine, size(px(100.0), px(100.0)));
    core.mount_root(&Root::new::<PrefixedForeignDefaultNsApp>(|| ()));
    let batch = core.commit().expect("initial commit");
    let svg_bytes = batch
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Image {
                source: Some(source), ..
            } => source.data.as_ref().map(|d| d.bytes().to_vec()),
            _ => None,
        })
        .expect("mounted SVG bytes");

    assert!(
        nsh_core::svg::sniff(&svg_bytes),
        "prefixed SVG with foreign default xmlns must pass NSH svg::sniff: {}",
        String::from_utf8_lossy(&svg_bytes)
    );
    let svg_text = std::str::from_utf8(&svg_bytes).expect("UTF-8 SVG");
    let root_end = svg_text.find('>').expect("root >");
    let root_tag = &svg_text[..=root_end];
    assert!(root_tag.starts_with("<svg "), "root tag must be normalized <svg: {root_tag}");
    assert!(root_tag.contains(r#"xmlns="http://www.w3.org/2000/svg""#));
    assert!(root_tag.contains(r#"xmlns:s="http://www.w3.org/2000/svg""#));
    assert!(
        svg_text.contains(r#"<metadata xmlns="urn:metadata"><title>doc</title></metadata>"#),
        "unprefixed child must retain original foreign default namespace: {svg_text}"
    );
    assert!(
        svg_text.contains(r#"<custom xmlns="urn:metadata"/>"#),
        "unprefixed descendant inside prefixed <s:g> must retain foreign default namespace: {svg_text}"
    );

    let raster =
        nsh_core::svg::rasterize(&svg_bytes, 100).expect("rasterize normalized SVG via nsh_core::svg");
    assert_eq!(
        &raster.pixels[(50 * 100 + 50) * 4..][..4],
        &[0, 255, 0, 255],
        "<s:rect> green fill must rasterize cleanly via nsh_core::svg"
    );

    #[cfg(feature = "compiler")]
    {
        let compiled = compile_svg_asset(svg_text).expect("normalized SVG must compile");
        let px = render_compiled_frame_rgba(&compiled, 100, 100, 0, None).expect("rasterize normalized SVG");
        assert_eq!(
            &px[(50 * 100 + 50) * 4..][..4],
            &[0, 255, 0, 255],
            "<s:rect> green fill must rasterize cleanly"
        );
    }
}

// R7-6 (Report #8): Non-simple Rig `Fill` on `3x2` into `2x1` and `1x2` outputs 100% opaque pixels without letterbox bleed.
#[cfg(feature = "compiler")]
#[test]
fn rigged_non_simple_fill_3x2_into_2x1_and_1x2_has_full_opaque_alpha_without_letterbox_bleed() {
    let rig_json = r##"{
      "nodes": [{ "name": "solid", "layer": "solid" }],
      "params": []
    }"##;

    for (vw, vh, targets) in [
        (3.0_f32, 2.0_f32, &[(2u32, 1u32), (1u32, 2u32)][..]),
        (3.17_f32, 2.0_f32, &[(2u32, 1u32), (1u32, 2u32)][..]),
    ] {
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {vw} {vh}" width="{vw}" height="{vh}"><rect x="0" y="0" width="{vw}" height="{vh}" fill="#ff0000"/></svg>"##
        );
        let mut rig_asset = vecanim_compiler::compile_vector_rig(
            &[("solid", svg.as_str())],
            [0.0, 0.0, vw, vh],
            rig_json,
            vecanim_compiler::rig::RigCompileOptions::default(),
        )
        .expect("compile solid rig");
        if let IrPayload::Rigged(ref mut rig) = rig_asset.payload {
            for node in &mut rig.nodes {
                if matches!(node.kind, vecanim_ir::IrRigNodeKind::VectorRef { .. }) {
                    node.tint = [1.0, 0.5, 1.0];
                }
            }
            assert!(!vecanim_rig::is_pure_simple_vector_rig(rig));
        }
        let decoded = decode_va_bytes(&rig_asset.encode()).expect("VA01 roundtrip non-simple rig");

        for &(tw, th) in targets {
            let mut state = VecAnimPlaybackState::for_asset(&decoded);
            let RenderedVecFrame::Rgba {
                width,
                height,
                pixels,
            } = render_compiled_frame_fitted(&decoded, tw, th, 0, 0.0, None, VecAnimFit::Fill, &mut state)
                .expect("Fill non-simple rig")
            else {
                panic!("expected RGBA");
            };
            assert_eq!((width, height), (tw, th));
            for (idx, px) in pixels.as_chunks::<4>().0.iter().enumerate() {
                assert_eq!(
                    *px,
                    [255, 0, 0, 255],
                    "{vw}x{vh} Fill into {tw}x{th} pixel {idx} must be 100% opaque red (no letterbox bleed)"
                );
            }
        }
    }
}

// R8-1 (High): Single-pixel axis non-simple Rig `Fill` (e.g. `49 x 268435456` and transpose into `1x1`) does not panic.
#[cfg(feature = "compiler")]
#[test]
fn rigged_non_simple_fill_single_pixel_axis_49x268435456_and_transpose_do_not_panic() {
    let rig_json = r##"{
      "nodes": [{ "name": "solid", "layer": "solid" }],
      "params": []
    }"##;

    for (vw, vh) in [
        (49.0_f32, 268_435_456.0_f32),
        (268_435_456.0_f32, 49.0_f32),
        (49.0_f32, 100_000_000.0_f32),
        (100_000_000.0_f32, 49.0_f32),
    ] {
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {vw} {vh}" width="{vw}" height="{vh}"><rect x="0" y="0" width="{vw}" height="{vh}" fill="#ff0000"/></svg>"##
        );
        let mut rig_asset = vecanim_compiler::compile_vector_rig(
            &[("solid", svg.as_str())],
            [0.0, 0.0, vw, vh],
            rig_json,
            vecanim_compiler::rig::RigCompileOptions::default(),
        )
        .expect("compile extreme non-simple rig");
        if let IrPayload::Rigged(ref mut rig) = rig_asset.payload {
            for node in &mut rig.nodes {
                if matches!(node.kind, vecanim_ir::IrRigNodeKind::VectorRef { .. }) {
                    node.tint = [1.0, 0.5, 1.0];
                }
            }
            assert!(!vecanim_rig::is_pure_simple_vector_rig(rig));
        }
        let decoded = decode_va_bytes(&rig_asset.encode()).expect("VA01 roundtrip non-simple rig");
        let mut state = VecAnimPlaybackState::for_asset(&decoded);
        let RenderedVecFrame::Rgba {
            width,
            height,
            pixels,
        } = render_compiled_frame_fitted(&decoded, 1, 1, 0, 0.0, None, VecAnimFit::Fill, &mut state)
            .expect("1x1 Fill on extreme single-pixel-axis rig must succeed")
        else {
            panic!("expected RGBA frame");
        };
        assert_eq!((width, height), (1, 1));
        assert_eq!(
            pixels.len(),
            4,
            "viewBox {vw}x{vh} Fill into 1x1 must return exactly 4 RGBA bytes"
        );
    }
}

// R8-2 (Medium): `BakedFrames` without `viewBox` preserves original root viewport dimensions when scaled down so markers are not clipped.
struct BakedNoViewBoxViewportApp;

impl Component for BakedNoViewBoxViewportApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="1in" height="1in"><rect x="70" y="20" width="20" height="56" fill="#ff0000"/></svg>"##;
        let va = CompiledAsset {
            flags: AssetFlags::default(),
            view_box: [0.0, 0.0, 96.0, 96.0],
            width: Some(96.0),
            height: Some(96.0),
            anim: None,
            payload: IrPayload::BakedFrames {
                static_svg: svg.to_owned(),
                anim_frames: Vec::new(),
            },
        }
        .encode();
        vec_anim()
            .va_bytes(Some(va))
            .fit(VecAnimFit::Contain)
            .playing(false)
            .autoplay(false)
            .render_width(Some(48))
            .render_height(Some(48))
            .w(px(48.0))
            .h(px(48.0))
    }
}

#[test]
fn baked_frames_without_view_box_preserves_viewport_and_marker_when_scaled_down() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _guard = clock.enter();
    let mut core = Core::new(ApproxTextEngine, size(px(48.0), px(48.0)));
    core.mount_root(&Root::new::<BakedNoViewBoxViewportApp>(|| ()));
    let batch = core.commit().expect("initial commit");
    let svg_bytes = batch
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Image {
                source: Some(source), ..
            } => source.data.as_ref().map(|d| d.bytes().to_vec()),
            _ => None,
        })
        .expect("mounted BakedFrames SVG bytes");

    assert!(nsh_core::svg::sniff(&svg_bytes));
    let svg_text = std::str::from_utf8(&svg_bytes).expect("UTF-8 SVG");
    let root_end = svg_text.find('>').expect("root >");
    let root_tag = &svg_text[..=root_end];
    assert!(
        root_tag.contains(r#"width="1in""#) && root_tag.contains(r#"height="1in""#),
        "root width/height must be preserved when viewBox is absent: {root_tag}"
    );

    let raster = nsh_core::svg::rasterize(&svg_bytes, 48).expect("rasterize scaled-down SVG");
    assert_eq!((raster.width, raster.height), (48, 48));
    // Original marker x=70..90, y=20..76 on 1in (96px) maps to x=35..45, y=10..38 on 48x48.
    assert_eq!(
        &raster.pixels[(24 * 48 + 40) * 4..][..4],
        &[255, 0, 0, 255],
        "marker at original x=70..90 must remain visible after scaling down without viewBox"
    );
}

// R8-3 (Medium): Updating an inactive lower-priority source (`src` while `vaBytes` is active) does not reload, emit `Ready`, or lose seek position.
std::thread_local! {
    static R8_INACTIVE_SRC_STATE: std::cell::RefCell<Option<(String, String, Vec<u8>)>> =
        const { std::cell::RefCell::new(None) };
    static R8_CHAR_REF_SVG_STATE: std::cell::RefCell<String> =
        const { std::cell::RefCell::new(String::new()) };
}

struct InactiveSourcePriorityApp;

impl Component for InactiveSourcePriorityApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let (src_a, src_b, va_active) = R8_INACTIVE_SRC_STATE
            .with(|slot| slot.borrow().clone())
            .expect("R8_INACTIVE_SRC_STATE initialized");
        let va_prop = signal(Some(va_active));
        let src_prop = signal(Some(src_a));
        let ready_count = signal(0u32);
        let anim_ref = component_ref::<VecAnim>();

        view()
            .size_full()
            .flex_col()
            .child(text(move || format!("ready={}", ready_count.get())))
            .child(
                view()
                    .on_press(move || {
                        if let Some(api) = anim_ref.api::<VecAnimApi>() {
                            api.go_to_and_stop(500.0);
                        }
                    })
                    .child(text("Seek500")),
            )
            .child(
                view()
                    .on_press(move || {
                        src_prop.set(Some(src_b.clone()));
                    })
                    .child(text("ChangeSrc")),
            )
            .child(
                view()
                    .on_press(move || {
                        va_prop.set(None);
                    })
                    .child(text("ClearVa")),
            )
            .child(
                vec_anim()
                    .component_ref(&anim_ref)
                    .va_bytes(move || va_prop.get())
                    .src(move || src_prop.get())
                    .playing(true)
                    .autoplay(true)
                    .render_width(Some(40))
                    .render_height(Some(10))
                    .w(px(40.0))
                    .h(px(10.0))
                    .on_ready(move |_: &VecAnimEvent| {
                        ready_count.update(|n| *n += 1);
                    }),
            )
    }
}

#[test]
fn core_updating_inactive_lower_priority_src_does_not_reload_active_va_bytes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path_a = dir.path().join("a.va");
    let path_b = dir.path().join("b.va");
    let va_active = make_sliding_va_bytes(1000, [255, 0, 0, 255], false);
    let va_file_a = make_sliding_va_bytes(1000, [0, 255, 0, 255], false);
    let va_file_b = make_sliding_va_bytes(1000, [0, 0, 255, 255], false);
    std::fs::write(&path_a, &va_file_a).expect("write a.va");
    std::fs::write(&path_b, &va_file_b).expect("write b.va");

    R8_INACTIVE_SRC_STATE.with(|slot| {
        *slot.borrow_mut() = Some((
            path_a.to_string_lossy().into_owned(),
            path_b.to_string_lossy().into_owned(),
            va_active,
        ));
    });

    let mut caps = Capabilities::default();
    caps.fs.read.push(dir.path().to_string_lossy().into_owned());

    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _guard = clock.enter();
    let mut core = Core::new(ApproxTextEngine, size(px(300.0), px(200.0)));
    core.set_access(Arc::new(Access {
        declared: caps,
        granted: None,
    }));
    core.mount_root(&Root::new::<InactiveSourcePriorityApp>(|| ()));
    let initial = core.commit().expect("initial commit");
    core.run_component_tasks();
    let _ = core.commit();

    let mut text_nodes = std::collections::HashMap::new();
    let mut parents = std::collections::HashMap::new();
    for item in &initial.items {
        match item {
            MountItem::Text { id, text, .. } => {
                text_nodes.insert(*id, text.visible_text().into_owned());
            },
            MountItem::Insert { parent, child, .. } => {
                parents.insert(*child, *parent);
            },
            _ => {},
        }
    }
    let find_button = |label: &str| {
        text_nodes
            .iter()
            .find(|(_, t)| t.as_str() == label)
            .and_then(|(id, _)| parents.get(id).copied())
            .expect("button view")
    };
    let status_id = text_nodes
        .iter()
        .find(|(_, t)| t.starts_with("ready="))
        .map(|(id, _)| *id)
        .expect("status text");
    let find_status = |items: &[MountItem]| -> Option<String> {
        items.iter().rev().find_map(|item| match item {
            MountItem::Text { id, text, .. } if *id == status_id => Some(text.visible_text().into_owned()),
            _ => None,
        })
    };
    let find_pixels = |items: &[MountItem]| -> Option<Vec<u8>> {
        items.iter().rev().find_map(|item| match item {
            MountItem::Image {
                source: Some(source), ..
            } => source
                .data
                .as_ref()
                .and_then(|d| d.rgba().map(|(_, _, p)| p.to_vec())),
            _ => None,
        })
    };

    assert_eq!(find_status(&initial.items).as_deref(), Some("ready=1"));
    let seek_btn = find_button("Seek500");
    let change_src_btn = find_button("ChangeSrc");
    let clear_va_btn = find_button("ClearVa");

    assert!(core.component_event(seek_btn, nsh_core::EventKind::Press, &nsh_core::EventPayload::None));
    core.run_component_tasks();
    let after_seek = core.commit().expect("commit after Seek500");
    let px_at_500 = find_pixels(&after_seek.items).expect("pixels at 500ms");
    assert!(!core.wants_frame(), "paused after go_to_and_stop(500)");

    // Update only the inactive `src` prop while `vaBytes` remains active.
    assert!(core.component_event(change_src_btn, nsh_core::EventKind::Press, &nsh_core::EventPayload::None));
    core.run_component_tasks();
    if let Some(after_src) = core.commit() {
        assert!(
            find_status(&after_src.items).is_none()
                || find_status(&after_src.items).as_deref() == Some("ready=1"),
            "inactive src change must not increment ready count: {:?}",
            find_status(&after_src.items)
        );
        if let Some(px_after_src) = find_pixels(&after_src.items) {
            assert_eq!(px_after_src, px_at_500, "inactive src change must not alter displayed pixels");
        }
    }
    assert!(
        !core.wants_frame(),
        "inactive src change must not restart playback via autoplay"
    );

    // Now clear `vaBytes`: `src` (pointing to b.va) becomes active and emits Ready once.
    assert!(core.component_event(clear_va_btn, nsh_core::EventKind::Press, &nsh_core::EventPayload::None));
    core.run_component_tasks();
    let after_clear = core.commit().expect("commit after ClearVa");
    assert_eq!(find_status(&after_clear.items).as_deref(), Some("ready=2"));
    let px_from_src_b = find_pixels(&after_clear.items).expect("pixels from b.va");
    assert_ne!(
        px_from_src_b, px_at_500,
        "clearing vaBytes must load b.va and render blue animation"
    );
    assert!(
        px_from_src_b.as_chunks::<4>().0.contains(&[0, 0, 255, 255]),
        "loaded b.va must contain blue pixels"
    );
}

// R8-4 (Medium): `VecAnimCompiler::render_frame_rgba` rejects dimensions exceeding `vecanim`'s single-axis raster limit (`4_194_303`) with `EINVAL` and renders near-edge markers within the limit.
#[test]
fn module_render_frame_rgba_rejects_dimensions_over_raster_axis_limit_and_renders_within_limit() {
    let make_edge_marker_va = |w: f32, h: f32, x0: f32, x1: f32| -> Vec<u8> {
        let shape = IrShape {
            geom: IrGeom::Path(vec![
                vecanim_ir::IrPathCmd::MoveTo(x0, 0.0),
                vecanim_ir::IrPathCmd::LineTo(x1, 0.0),
                vecanim_ir::IrPathCmd::LineTo(x1, h),
                vecanim_ir::IrPathCmd::LineTo(x0, h),
                vecanim_ir::IrPathCmd::Close,
            ]),
            fill: IrPaint::Solid(IrColor::rgba(255, 0, 0, 255)),
            fill_opacity: 1.0,
            fill_rule_evenodd: false,
            stroke: IrPaint::None,
            stroke_opacity: 1.0,
            stroke_width: 0.0,
            stroke_linecap: IrLineCap::Butt,
            stroke_linejoin: IrLineJoin::Miter,
            stroke_miterlimit: 4.0,
            stroke_dasharray: Vec::new(),
            stroke_dashoffset: 0.0,
            paint_order_stroke_first: false,
            transform: IDENTITY_TRANSFORM,
            opacity: 1.0,
            visible: true,
            clip_id: None,
            mask_id: None,
        };
        CompiledAsset {
            flags: AssetFlags::default(),
            view_box: [0.0, 0.0, w, h],
            width: Some(w),
            height: Some(h),
            anim: None,
            payload: IrPayload::Vector(IrScene {
                gradients: Vec::new(),
                clip_paths: Vec::new(),
                masks: Vec::new(),
                nodes: vec![IrNode::Shape(shape)],
                root_children: 0..1,
                static_pose_time_ms: Some(0),
                static_overrides: Vec::new(),
                tracks: Vec::new(),
            }),
        }
        .encode()
    };

    let over_w = 4_194_312u32;
    let over_va = make_edge_marker_va(over_w as f32, 2.0, 4_194_305.0, 4_194_310.0);
    let err_w = VecAnimCompiler::render_frame_rgba(over_va.clone(), over_w, 2, Some(0))
        .expect_err("width > 4_194_303 must be rejected with EINVAL instead of silently truncating");
    assert_eq!(err_w.code(), Some("EINVAL"), "unexpected code: {err_w:?}");
    let err_h = VecAnimCompiler::render_frame_rgba(over_va, 2, over_w, Some(0))
        .expect_err("height > 4_194_303 must be rejected with EINVAL");
    assert_eq!(err_h.code(), Some("EINVAL"), "unexpected code: {err_h:?}");

    let max_w = 4_194_303u32;
    let within_va = make_edge_marker_va(max_w as f32, 2.0, 4_194_296.0, 4_194_302.0);
    let pixels = VecAnimCompiler::render_frame_rgba(within_va, max_w, 2, Some(0))
        .expect("dimensions at exact raster axis limit 4_194_303x2 must succeed");
    assert_eq!(pixels.len(), (max_w as usize) * 2 * 4);
    let sample_idx = 4_194_299usize * 4;
    assert_eq!(
        &pixels[sample_idx..sample_idx + 4],
        &[255, 0, 0, 255],
        "near-edge marker inside 4_194_303x2 must render opaque red"
    );
}

// R8-5 (Medium): Prefixed SVG root with XML character references in `xmlns:prefix` passes `nsh_core::svg::sniff` and rasterizes identically to plain `xmlns:prefix`, while rejecting non-SVG namespaces.
struct PrefixedCharRefSvgApp;

impl Component for PrefixedCharRefSvgApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let svg = R8_CHAR_REF_SVG_STATE.with(|slot| slot.borrow().clone());
        let va = CompiledAsset {
            flags: AssetFlags::default(),
            view_box: [0.0, 0.0, 64.0, 64.0],
            width: Some(64.0),
            height: Some(64.0),
            anim: None,
            payload: IrPayload::BakedFrames {
                static_svg: svg,
                anim_frames: Vec::new(),
            },
        }
        .encode();
        vec_anim()
            .va_bytes(Some(va))
            .playing(false)
            .autoplay(false)
            .render_width(Some(64))
            .render_height(Some(64))
            .w(px(64.0))
            .h(px(64.0))
    }
}

#[test]
fn core_prefixed_svg_with_xml_char_ref_xmlns_passes_sniff_and_matches_plain_raster() {
    let mount_and_extract = |svg: &str| -> Vec<u8> {
        R8_CHAR_REF_SVG_STATE.with(|slot| *slot.borrow_mut() = svg.to_owned());
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _guard = clock.enter();
        let mut core = Core::new(ApproxTextEngine, size(px(64.0), px(64.0)));
        core.mount_root(&Root::new::<PrefixedCharRefSvgApp>(|| ()));
        let batch = core.commit().expect("commit prefixed SVG");
        batch
            .items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Image {
                    source: Some(source), ..
                } => source.data.as_ref().map(|d| d.bytes().to_vec()),
                _ => None,
            })
            .expect("mounted image bytes")
    };

    let plain_svg = r##"<s:svg xmlns:s="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><s:rect x="8" y="8" width="48" height="48" fill="#16a34a"/></s:svg>"##;
    let dec_ref_svg = r##"<s:svg xmlns:s="http://www.w3.org/2000/sv&#103;" viewBox="0 0 64 64"><s:rect x="8" y="8" width="48" height="48" fill="#16a34a"/></s:svg>"##;
    let hex_ref_svg = r##"<s:svg xmlns:s="http://www.w3.org/2000/sv&#x67;" viewBox="0 0 64 64"><s:rect x="8" y="8" width="48" height="48" fill="#16a34a"/></s:svg>"##;
    let wrong_ns_svg = r##"<s:svg xmlns:s="http://www.w3.org/2000/sv&#104;" viewBox="0 0 64 64"><s:rect x="8" y="8" width="48" height="48" fill="#16a34a"/></s:svg>"##;

    let plain_bytes = mount_and_extract(plain_svg);
    let dec_bytes = mount_and_extract(dec_ref_svg);
    let hex_bytes = mount_and_extract(hex_ref_svg);
    let wrong_bytes = mount_and_extract(wrong_ns_svg);

    assert!(nsh_core::svg::sniff(&plain_bytes));
    assert!(
        nsh_core::svg::sniff(&dec_bytes),
        "decimal char ref xmlns:s must pass NSH svg::sniff: {}",
        String::from_utf8_lossy(&dec_bytes)
    );
    assert!(
        nsh_core::svg::sniff(&hex_bytes),
        "hex char ref xmlns:s must pass NSH svg::sniff: {}",
        String::from_utf8_lossy(&hex_bytes)
    );
    assert!(
        !nsh_core::svg::sniff(&wrong_bytes),
        "non-SVG namespace must remain rejected by NSH svg::sniff: {}",
        String::from_utf8_lossy(&wrong_bytes)
    );

    let r_plain = nsh_core::svg::rasterize(&plain_bytes, 64).expect("rasterize plain");
    let r_dec = nsh_core::svg::rasterize(&dec_bytes, 64).expect("rasterize dec char ref");
    let r_hex = nsh_core::svg::rasterize(&hex_bytes, 64).expect("rasterize hex char ref");
    assert_eq!(r_plain.pixels, r_dec.pixels);
    assert_eq!(r_plain.pixels, r_hex.pixels);
    assert_eq!(&r_dec.pixels[(32 * 64 + 32) * 4..][..4], &[0x16, 0xa3, 0x4a, 255]);
}

// R9-1 (High): `compute_rig_content_subrect` and bilinear sampling preserve edge columns/rows on 1-ULP rounding (`49x49` -> `4x4`/`64x64`) and extreme `49x400_000_000` -> `2x1`.
#[test]
fn rigged_non_simple_fill_49x49_and_49x400m_preserve_edge_columns_without_ulp_clipping() {
    let make_split_tinted_vector_rig = |vw: f32, vh: f32, split_x: f32| -> CompiledAsset {
        let make_rect = |x: f32, w: f32, r: u8, b: u8| IrShape {
            geom: IrGeom::Rect {
                x,
                y: 0.0,
                w,
                h: vh,
                rx: 0.0,
                ry: 0.0,
            },
            fill: IrPaint::Solid(IrColor::rgba(r, 0, b, 255)),
            fill_opacity: 1.0,
            fill_rule_evenodd: false,
            stroke: IrPaint::None,
            stroke_opacity: 1.0,
            stroke_width: 0.0,
            stroke_linecap: IrLineCap::Butt,
            stroke_linejoin: IrLineJoin::Miter,
            stroke_miterlimit: 4.0,
            stroke_dasharray: Vec::new(),
            stroke_dashoffset: 0.0,
            paint_order_stroke_first: false,
            transform: IDENTITY_TRANSFORM,
            opacity: 1.0,
            visible: true,
            clip_id: None,
            mask_id: None,
        };
        let scene = IrScene {
            gradients: Vec::new(),
            clip_paths: Vec::new(),
            masks: Vec::new(),
            nodes: vec![
                IrNode::Shape(make_rect(0.0, split_x, 255, 0)),
                IrNode::Shape(make_rect(split_x, vw - split_x, 0, 255)),
            ],
            root_children: 0..2,
            static_pose_time_ms: Some(0),
            static_overrides: Vec::new(),
            tracks: Vec::new(),
        };
        let make_node = |id: u32, name: &str, scene_node: u32| vecanim_ir::IrRigNode {
            id,
            name: name.to_owned(),
            parent: None,
            translation: [0.0, 0.0],
            rotation: 0.0,
            scale: [1.0, 1.0],
            z_sort: 0.0,
            opacity: 1.0,
            visible: true,
            blend_mode: vecanim_ir::IrBlendMode::Normal,
            // Non-identity tint forces the non-simple Rig `FillStretch` path without altering pure red/blue channels.
            tint: [1.0, 0.5, 1.0],
            screen_tint: [0.0, 0.0, 0.0],
            masks: Vec::new(),
            kind: vecanim_ir::IrRigNodeKind::VectorRef { scene_node },
        };
        let rig = vecanim_ir::IrRigScene {
            name: "split_rig".to_owned(),
            vector_scene: Some(scene),
            textures: Vec::new(),
            nodes: vec![make_node(0, "left", 0), make_node(1, "right", 1)],
            params: Vec::new(),
            physics: Vec::new(),
        };
        assert!(!vecanim_rig::is_pure_simple_vector_rig(&rig));
        let raw = CompiledAsset {
            flags: AssetFlags::default(),
            view_box: [0.0, 0.0, vw, vh],
            width: Some(vw),
            height: Some(vh),
            anim: None,
            payload: IrPayload::Rigged(Box::new(rig)),
        }
        .encode();
        decode_va_bytes(&raw).expect("VA01 roundtrip split non-simple rig")
    };

    // Case 1: 49x49 (left 1/4 red, right 3/4 blue) rendered into 4x4 and 64x64.
    let rig_49 = make_split_tinted_vector_rig(49.0, 49.0, 49.0 * 0.25);
    for (tw, th) in [(4u32, 4u32), (64u32, 64u32)] {
        let mut fill_state = VecAnimPlaybackState::for_asset(&rig_49);
        let RenderedVecFrame::Rgba { pixels: fill_px, .. } =
            render_compiled_frame_fitted(&rig_49, tw, th, 0, 0.0, None, VecAnimFit::Fill, &mut fill_state)
                .expect("Fill 49x49 non-simple rig")
        else {
            panic!("expected RGBA");
        };
        let mut contain_state = VecAnimPlaybackState::for_asset(&rig_49);
        let RenderedVecFrame::Rgba {
            pixels: contain_px, ..
        } = render_compiled_frame_fitted(
            &rig_49,
            tw,
            th,
            0,
            0.0,
            None,
            VecAnimFit::Contain,
            &mut contain_state,
        )
        .expect("Contain 49x49 non-simple rig")
        else {
            panic!("expected RGBA");
        };
        assert_eq!(
            fill_px, contain_px,
            "49x49 Fill into {tw}x{th} must match Contain byte-for-byte without dropping column 0"
        );
        for y in 0..th as usize {
            let left_idx = (y * tw as usize) * 4;
            assert_eq!(
                &fill_px[left_idx..left_idx + 4],
                &[255, 0, 0, 255],
                "{tw}x{th} row {y} col 0 must be opaque red"
            );
            let right_idx = (y * tw as usize + (tw as usize - 1)) * 4;
            assert_eq!(
                &fill_px[right_idx..right_idx + 4],
                &[0, 0, 255, 255],
                "{tw}x{th} row {y} last col must be opaque blue"
            );
        }
    }

    // Case 2: 49 x 400_000_000 (left half red, right half blue) rendered into 2x1.
    let rig_tall = make_split_tinted_vector_rig(49.0, 400_000_000.0, 24.5);
    let mut tall_state = VecAnimPlaybackState::for_asset(&rig_tall);
    let RenderedVecFrame::Rgba {
        width,
        height,
        pixels: tall_px,
    } = render_compiled_frame_fitted(&rig_tall, 2, 1, 0, 0.0, None, VecAnimFit::Fill, &mut tall_state)
        .expect("Fill 49x400_000_000 into 2x1")
    else {
        panic!("expected RGBA");
    };
    assert_eq!((width, height), (2, 1));
    assert_eq!(&tall_px[0..4], &[255, 0, 0, 255], "left pixel of 2x1 must be red");
    assert_eq!(&tall_px[4..8], &[0, 0, 255, 255], "right pixel of 2x1 must be blue");
}

// R9-2 (Medium): Route B Mesh Rig virtual canvas limit enforces `vecanim-mesh`'s `6_250_000` subpixel bound before stepping simulation state.
#[test]
fn rigged_mesh_virtual_dim_limit_6250000_rejects_oversized_without_stepping_and_renders_within_limit() {
    let make_red_mesh_rig = |vw: f32, vh: f32| -> CompiledAsset {
        let texture = vecanim_ir::IrRigTexture {
            width: 1,
            height: 1,
            format: vecanim_ir::IrTextureFormat::Rgba8888,
            palette: Vec::new(),
            data: vec![255, 0, 0, 255],
        };
        let mesh = vecanim_ir::IrRigMesh {
            texture_id: 0,
            origin: [0.0, 0.0],
            verts: vec![[0.0, 0.0], [vw, 0.0], [vw, vh], [0.0, vh]],
            uvs: vec![[0.5, 0.5]; 4],
            indices: vec![0, 1, 2, 0, 2, 3],
        };
        let node = vecanim_ir::IrRigNode {
            id: 0,
            name: "quad".to_owned(),
            parent: None,
            translation: [0.0, 0.0],
            rotation: 0.0,
            scale: [1.0, 1.0],
            z_sort: 0.0,
            opacity: 1.0,
            visible: true,
            blend_mode: vecanim_ir::IrBlendMode::Normal,
            tint: [1.0, 1.0, 1.0],
            screen_tint: [0.0, 0.0, 0.0],
            masks: Vec::new(),
            kind: vecanim_ir::IrRigNodeKind::Mesh(mesh),
        };
        let rig = vecanim_ir::IrRigScene {
            name: "mesh_limit_rig".to_owned(),
            vector_scene: None,
            textures: vec![texture],
            nodes: vec![node],
            params: Vec::new(),
            physics: Vec::new(),
        };
        let raw = CompiledAsset {
            flags: AssetFlags::default(),
            view_box: [0.0, 0.0, vw, vh],
            width: Some(vw),
            height: Some(vh),
            anim: None,
            payload: IrPayload::Rigged(Box::new(rig)),
        }
        .encode();
        decode_va_bytes(&raw).expect("VA01 roundtrip mesh rig")
    };

    // Over limit: [0, 0, 1, 2_000_000] into 4x4 => virtual height = 8_000_000 > 6_250_000.
    let over_rig = make_red_mesh_rig(1.0, 2_000_000.0);
    for fit in [VecAnimFit::Cover, VecAnimFit::Fill] {
        let mut state = VecAnimPlaybackState::for_asset(&over_rig);
        let wave_before = state
            .rig_runtime
            .as_ref()
            .expect("rig runtime")
            .controllers
            .breath_wave;
        let err = render_compiled_frame_fitted(&over_rig, 4, 4, 0, 0.5, None, fit, &mut state)
            .expect_err("Mesh Rig virtual dim 8_000_000 > 6_250_000 must fail with InvalidInput");
        assert!(
            matches!(err, VecAnimError::InvalidInput(_)),
            "{fit:?}: expected InvalidInput, got {err:?}"
        );
        let wave_after = state
            .rig_runtime
            .as_ref()
            .expect("rig runtime")
            .controllers
            .breath_wave;
        assert_eq!(
            wave_after, wave_before,
            "{fit:?}: failed Mesh Rig virtual dim check must not advance simulation state"
        );
    }

    // Within limit: [0, 0, 1, 1_500_000] into 4x4 => virtual height = 6_000_000 <= 6_250_000.
    let ok_rig = make_red_mesh_rig(1.0, 1_500_000.0);
    for fit in [VecAnimFit::Cover, VecAnimFit::Fill] {
        let mut state = VecAnimPlaybackState::for_asset(&ok_rig);
        let RenderedVecFrame::Rgba {
            width,
            height,
            pixels,
        } = render_compiled_frame_fitted(&ok_rig, 4, 4, 0, 0.0, None, fit, &mut state)
            .expect("Mesh Rig virtual dim 6_000_000 <= 6_250_000 must succeed")
        else {
            panic!("expected RGBA");
        };
        assert_eq!((width, height), (4, 4));
        for (idx, px) in pixels.as_chunks::<4>().0.iter().enumerate() {
            assert_eq!(
                *px,
                [255, 0, 0, 255],
                "{fit:?}: pixel {idx} inside 6_000_000 virtual limit must render opaque red"
            );
        }
    }
}

// R10-1 (High): Nested `asset:/animations/nested/loading.va` loads via per-segment `PathBuf::push` across `AssetBase::Directory` and `AssetBase::Directories`, while nested escaping symlinks are rejected with `AccessDenied`.
#[test]
fn sync_nested_asset_uri_loads_via_directory_and_directories_and_rejects_nested_symlink_escape() {
    let dir = tempfile::tempdir().expect("tempdir");
    let primary_dir = dir.path().join("primary");
    let fallback_dir = dir.path().join("fallback");
    let nested_dir = fallback_dir.join("animations").join("nested");
    std::fs::create_dir_all(&primary_dir).expect("create primary");
    std::fs::create_dir_all(&nested_dir).expect("create nested");

    let va_bytes = make_sliding_va_bytes(800, [0, 128, 255, 255], true);
    let nested_va_path = nested_dir.join("loading.va");
    std::fs::write(&nested_va_path, &va_bytes).expect("write nested loading.va");

    // 1. Direct `AssetBase::Directory` via `load_asset_from_src` and `VecAnimCompiler::load_file`.
    let single_sys = System::new(Arc::new(Access::all()), None, TrustedPaths::default(), Quotas::default())
        .with_asset_base(Some(nsh_core::image::AssetBase::Directory(fallback_dir.clone())));
    let loaded_direct = load_asset_from_src("asset:/animations/nested/loading.va", true, &single_sys)
        .expect("load nested asset via Directory");
    assert_eq!(inspect_compiled_asset(&loaded_direct).duration_ms, 800);
    let loaded_mod = VecAnimCompiler::load_file(
        "asset:/animations/nested/loading.va".to_owned(),
        Some(true),
        single_sys.clone(),
    )
    .expect("VecAnimCompiler::load_file nested asset via Directory");
    assert!(CompiledAsset::is_va01(&loaded_mod));

    // 2. Multi-directory `AssetBase::Directories` (missing in primary, present in fallback).
    let multi_sys = System::new(Arc::new(Access::all()), None, TrustedPaths::default(), Quotas::default())
        .with_asset_base(Some(nsh_core::image::AssetBase::Directories(vec![
            primary_dir,
            fallback_dir.clone(),
        ])));
    let loaded_fallback = load_asset_from_src("asset:/animations/nested/loading.va", true, &multi_sys)
        .expect("load nested asset via Directories fallback");
    assert_eq!(inspect_compiled_asset(&loaded_fallback).duration_ms, 800);
    let loaded_mod_fallback =
        VecAnimCompiler::load_file("asset:/animations/nested/loading.va".to_owned(), Some(true), multi_sys)
            .expect("VecAnimCompiler::load_file nested asset via Directories fallback");
    assert!(CompiledAsset::is_va01(&loaded_mod_fallback));

    // 3. Escaping symlink inside nested subdirectory is still rejected with `AccessDenied`.
    #[cfg(unix)]
    {
        let secret_va = dir.path().join("outside.va");
        std::fs::write(&secret_va, &va_bytes).expect("write outside.va");
        std::os::unix::fs::symlink(&secret_va, nested_dir.join("escape.va"))
            .expect("create nested escape symlink");
        let err = load_asset_from_src("asset:/animations/nested/escape.va", true, &single_sys)
            .expect_err("nested escaping symlink must be denied");
        assert!(
            matches!(err, VecAnimError::AccessDenied { .. }),
            "expected AccessDenied for nested escaping symlink, got {err:?}"
        );
    }
}

// R10-2 (Medium): `<s:svg>` omitting default `xmlns` propagates `xmlns=""` onto unprefixed descendants, while explicit SVG default `xmlns` does not inject `xmlns=""`.
#[test]
fn core_prefixed_svg_without_default_xmlns_propagates_empty_xmlns_to_unprefixed_descendants() {
    let mount_and_extract = |svg: &str| -> Vec<u8> {
        R8_CHAR_REF_SVG_STATE.with(|slot| *slot.borrow_mut() = svg.to_owned());
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _guard = clock.enter();
        let mut core = Core::new(ApproxTextEngine, size(px(100.0), px(100.0)));
        core.mount_root(&Root::new::<PrefixedCharRefSvgApp>(|| ()));
        let batch = core.commit().expect("commit prefixed SVG");
        batch
            .items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Image {
                    source: Some(source), ..
                } => source.data.as_ref().map(|d| d.bytes().to_vec()),
                _ => None,
            })
            .expect("mounted image bytes")
    };

    // Omitted default xmlns -> unprefixed descendants must get `xmlns=""`.
    let omitted_default_svg = r##"<s:svg xmlns:s="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><metadata><custom/></metadata><s:g><note/><s:rect x="10" y="10" width="80" height="80" fill="#00ff00"/></s:g></s:svg>"##;
    let bytes = mount_and_extract(omitted_default_svg);
    assert!(
        nsh_core::svg::sniff(&bytes),
        "normalized prefixed SVG must pass NSH svg::sniff: {}",
        String::from_utf8_lossy(&bytes)
    );
    let text = std::str::from_utf8(&bytes).expect("UTF-8 SVG");
    assert!(
        text.contains(r#"<metadata xmlns=""><custom/></metadata>"#),
        "unprefixed <metadata> must preserve empty default namespace: {text}"
    );
    assert!(
        text.contains(r#"<note xmlns=""/>"#),
        "unprefixed <note/> inside prefixed <s:g> must preserve empty default namespace: {text}"
    );
    let raster = nsh_core::svg::rasterize(&bytes, 100).expect("rasterize normalized SVG");
    assert_eq!(&raster.pixels[(50 * 100 + 50) * 4..][..4], &[0, 255, 0, 255]);

    // Control: explicit SVG default xmlns must NOT inject `xmlns=""`.
    let explicit_svg_default = r##"<s:svg xmlns:s="http://www.w3.org/2000/svg" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><rect x="10" y="10" width="80" height="80" fill="#00ff00"/></s:svg>"##;
    let ctrl_bytes = mount_and_extract(explicit_svg_default);
    assert!(nsh_core::svg::sniff(&ctrl_bytes));
    let ctrl_text = std::str::from_utf8(&ctrl_bytes).expect("UTF-8 SVG");
    assert!(
        !ctrl_text.contains(r#"xmlns="""#),
        "explicit SVG default xmlns must not inject empty xmlns: {ctrl_text}"
    );
    let ctrl_raster = nsh_core::svg::rasterize(&ctrl_bytes, 100).expect("rasterize control SVG");
    assert_eq!(&ctrl_raster.pixels[(50 * 100 + 50) * 4..][..4], &[0, 255, 0, 255]);
}

// R10-3 (Medium): `<!DOCTYPE svg [<!-- don't [ break --> <?pi it's ] ?>]>` before `<s:svg>` and `<svg>` parses root cleanly for both `Cover` adaptation and NSH `svg::sniff` / `rasterize`.
std::thread_local! {
    static R10_DOCTYPE_SVG_STATE: std::cell::RefCell<String> =
        const { std::cell::RefCell::new(String::new()) };
}

struct DoctypeCoverSvgApp;

impl Component for DoctypeCoverSvgApp {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let svg = R10_DOCTYPE_SVG_STATE.with(|slot| slot.borrow().clone());
        let va = CompiledAsset {
            flags: AssetFlags::default(),
            view_box: [0.0, 0.0, 100.0, 100.0],
            width: Some(200.0),
            height: Some(100.0),
            anim: None,
            payload: IrPayload::BakedFrames {
                static_svg: svg,
                anim_frames: Vec::new(),
            },
        }
        .encode();
        vec_anim()
            .va_bytes(Some(va))
            .fit(VecAnimFit::Cover)
            .playing(false)
            .autoplay(false)
            .render_width(Some(100))
            .render_height(Some(100))
            .w(px(100.0))
            .h(px(100.0))
    }
}

#[test]
fn core_doctype_internal_subset_with_quoted_comment_and_pi_parses_prefixed_and_plain_svg_root() {
    let mount_and_extract = |svg: &str| -> Vec<u8> {
        R10_DOCTYPE_SVG_STATE.with(|slot| *slot.borrow_mut() = svg.to_owned());
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _guard = clock.enter();
        let mut core = Core::new(ApproxTextEngine, size(px(100.0), px(100.0)));
        core.mount_root(&Root::new::<DoctypeCoverSvgApp>(|| ()));
        let batch = core.commit().expect("commit DOCTYPE SVG");
        batch
            .items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Image {
                    source: Some(source), ..
                } => source.data.as_ref().map(|d| d.bytes().to_vec()),
                _ => None,
            })
            .expect("mounted image bytes")
    };

    let doctype = r##"<!DOCTYPE svg [<!-- don't [ break 中文 --> <?pi it's ] ?>]>"##;
    let prefixed_svg = format!(
        r##"{doctype}<s:svg xmlns:s="http://www.w3.org/2000/svg" width="200" height="100" viewBox="0 0 100 100"><s:rect x="0" y="0" width="100" height="100" fill="#ef4444"/></s:svg>"##
    );
    let plain_svg = format!(
        r##"{doctype}<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100" viewBox="0 0 100 100"><rect x="0" y="0" width="100" height="100" fill="#3b82f6"/></svg>"##
    );

    for (label, svg, expected_rgba) in [
        ("prefixed <s:svg>", prefixed_svg, [0xef, 0x44, 0x44, 255]),
        ("plain <svg>", plain_svg, [0x3b, 0x82, 0xf6, 255]),
    ] {
        let bytes = mount_and_extract(&svg);
        let text = std::str::from_utf8(&bytes).expect("UTF-8 SVG");
        assert!(nsh_core::svg::sniff(&bytes), "{label}: must pass NSH svg::sniff: {text}");
        assert!(
            text.contains(r#"preserveAspectRatio="xMidYMid slice""#),
            "{label}: Cover preserveAspectRatio must be written to root tag: {text}"
        );
        let raster = nsh_core::svg::rasterize(&bytes, 100).expect("rasterize DOCTYPE SVG");
        assert_eq!((raster.width, raster.height), (100, 100));
        assert_eq!(
            &raster.pixels[(50 * 100 + 50) * 4..][..4],
            &expected_rgba,
            "{label}: center pixel must match expected fill"
        );
    }
}
