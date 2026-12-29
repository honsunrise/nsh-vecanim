//! Headless NSH E2E tests verifying every example application under `examples/`.
//!
//! Links `nsh-vecanim` with its default features (`nsh` + `compiler`) directly alongside
//! `nsh-testing` (`bundle` feature / `nsh-js`) to prove zero QuickJS symbol conflicts when
//! compiling and playing Lottie JSON, animated SVG, and VA01 assets from TSX.

use std::path::{Path, PathBuf};

use nsh_testing::{TestRun, TestStatus, compiler, run_file};

fn example_src_dir(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("examples")
        .join(name)
}

fn copy_example_sources(example_name: &str, dest_dir: &Path) {
    let src_dir = example_src_dir(example_name);
    std::fs::create_dir_all(dest_dir).expect("create staged example dir");
    for filename in ["nsh.json", "tsconfig.json", "App.tsx", "App.test.tsx"] {
        let src = src_dir.join(filename);
        let dst = dest_dir.join(filename);
        std::fs::copy(&src, &dst)
            .unwrap_or_else(|err| panic!("copy '{}' -> '{}': {err}", src.display(), dst.display()));
    }
}

fn run_staged_example(staged_dir: &Path, work_dir: PathBuf) {
    let ui_sets = vec![nsh_vecanim::registry()];
    let run = TestRun {
        ui_sets: ui_sets.clone(),
        compile: compiler(ui_sets),
        work_dir,
        filters: Vec::new(),
        only_tests: None,
        bail: None,
        retry: 0,
        trace: None,
        host: None,
        target: None,
        page_host: None,
    };
    let results = run_file(&run, &staged_dir.join("App.test.tsx"), &mut |_| {})
        .unwrap_or_else(|err| panic!("run example test in '{}': {err:?}", staged_dir.display()));
    assert!(!results.is_empty(), "expected at least one test in '{}'", staged_dir.display());
    let failures: Vec<_> = results
        .iter()
        .filter(|r| r.status != TestStatus::Passed || r.failure.is_some())
        .collect();
    assert!(
        failures.is_empty(),
        "example '{}' test(s) failed:\n{failures:#?}",
        staged_dir.display()
    );
}

#[test]
fn example_vecanim_showcase_runs_headless_end_to_end() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let app_dir = tmp.path().join("vecanim-showcase");
    let work_dir = tmp.path().join("work");
    copy_example_sources("vecanim-showcase", &app_dir);

    run_staged_example(&app_dir, work_dir);
}
